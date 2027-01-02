import { BlengOperationError, isBlengTimeout } from './operation'
import { validateOptionalDuration } from './shared-js'

/**
 * Multicast one native lane without a second native pull.
 *
 * A lane is single-pending-pull by contract. Two screens that both need scan advertisements (or
 * notification values) should share this helper instead of racing two `nextEvent` calls. It keeps
 * one pull loop, fans events out synchronously, and keeps draining even when there are no
 * subscribers so the native bounded queue cannot be filled by a temporarily unmounted view.
 *
 * This is a derived convenience layer. It never invents an end or a failure, never cancels native
 * work, and never changes a timeout into a link-state claim.
 */

export interface ShareableLane<TEvent> {
  nextEvent(timeoutMs?: number): Promise<TEvent>
  detach?(): void | Promise<void>
}

export interface ShareLaneOptions {
  /** Idle pull budget in milliseconds (defaults to 30 000 ms). */
  timeoutMs?: number | undefined
  /** Invoked once if the pull loop terminates due to a non-timeout error. */
  onError?: ((error: unknown) => void) | undefined
}

export interface SharedLane<TEvent> {
  /** Add one listener. Returns an unsubscribe function; unsubscribing never stops the lane. */
  subscribe(listener: (event: TEvent) => void): () => void
  /** Close this local fan-out and detach the underlying observation cursor when supported. */
  close(): void
}

function isEndedEvent(event: unknown): boolean {
  return (
    event !== null
    && typeof event === 'object'
    && (event as { kind?: unknown }).kind === 'ended'
  )
}

/**
 * Share a lane's events with several consumers.
 *
 * `bleng.timeout` is the caller's idle bound, not a terminal, so it is retried silently. An
 * `{ kind: 'ended', ended }` event is terminal: it is delivered once, then replayed to late
 * subscribers because a stream's end is a retained fact. Any non-timeout error stops the loop and
 * is forwarded to `options.onError`.
 */
export function shareLane<TEvent>(
  lane: ShareableLane<TEvent>,
  options: ShareLaneOptions = {},
): SharedLane<TEvent> {
  const listeners = new Set<(event: TEvent) => void>()
  const timeoutMs =
    validateOptionalDuration(options.timeoutMs, 'timeoutMs', BlengOperationError) ?? 30_000
  let stopped = false
  let closed = false
  let terminal: TEvent | null = null

  const emit = (event: TEvent): void => {
    for (const listener of [...listeners]) {
      if (closed) {
        break
      }
      try {
        listener(event)
      } catch {
        // Isolate subscriber errors so other listeners and the drain loop continue cleanly.
      }
    }
  }

  void (async () => {
    while (!stopped) {
      let event: TEvent
      try {
        event = await lane.nextEvent(timeoutMs)
      } catch (error) {
        if (stopped) {
          return
        }
        if (isBlengTimeout(error)) {
          continue
        }
        // A non-timeout error stops the drain loop instead of manufacturing a synthetic event.
        stopped = true
        listeners.clear()
        try {
          options.onError?.(error)
        } catch {
          // Isolate error-handler exceptions.
        }
        return
      }
      if (stopped) {
        return
      }
      const isTerminal = isEndedEvent(event)
      if (isTerminal) {
        terminal = event
        stopped = true
      }
      emit(event)
      if (isTerminal) {
        listeners.clear()
        return
      }
    }
  })()

  return {
    subscribe(listener) {
      if (terminal !== null) {
        try {
          listener(terminal)
        } catch {
          // Isolate late-subscriber exceptions.
        }
        return () => {}
      }
      if (stopped) {
        return () => {}
      }
      listeners.add(listener)
      return () => {
        listeners.delete(listener)
      }
    },
    close() {
      stopped = true
      closed = true
      terminal = null
      listeners.clear()
      try {
        void Promise.resolve(lane.detach?.()).catch(() => undefined)
      } catch {
        // Detach is best-effort observation cleanup.
      }
    },
  }
}
