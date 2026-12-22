/**
 * Callback-style helpers over the package's pull lanes.
 *
 * These are JavaScript sugar, not a second native surface: each helper owns one pull loop, treats
 * `bleng.timeout` as idle, and returns an unsubscribe. A lane still has at most one pending pull,
 * so two consumers of the same stream should share it with `shareLane` instead of racing.
 */

import type { BlengAdapterEvent, BlengAdapterObservation } from './types/BlengAdapterObservation'
import type { BlengCentral } from './types/BlengCentral'
import type { BlengConnection } from './types/BlengConnection'
import type { BlengEnd } from './types/BlengEnd'
import { isBlengTimeout } from './operation'

/** The loop's own idle bound; a timeout is not a terminal and is retried. */
const IDLE_TIMEOUT_MS = 30_000

/** Stops the local loop. It never cancels a native operation. */
export type StopWatching = () => void

/**
 * Delivers every adapter change after the call, as a callback.
 *
 * Seed the UI from `initialize()`; this lane reports changes only. It stops on `ended` or a
 * terminal error (forwarded to `onError`), and the unsubscribe only ends this loop.
 */
export function watchAdapter(
  central: BlengCentral,
  listener: (event: BlengAdapterEvent) => void,
  onError?: (error: unknown) => void,
): StopWatching {
  let lane: BlengAdapterObservation
  try {
    lane = central.beginAdapterObservation()
  } catch (error) {
    try {
      onError?.(error)
    } catch {
      // Isolate callback exceptions.
    }
    return () => {}
  }

  let stopped = false
  void (async () => {
    while (!stopped) {
      let event: BlengAdapterEvent
      try {
        event = await lane.nextEvent(IDLE_TIMEOUT_MS)
      } catch (error) {
        if (stopped) return
        if (isBlengTimeout(error)) continue
        stopped = true
        try {
          onError?.(error)
        } catch {
          // Isolate error-handler exceptions.
        }
        return
      }
      if (stopped) return
      if (event.kind === 'ended') stopped = true
      try {
        listener(event)
      } catch {
        // Isolate subscriber exceptions so the pull loop never triggers an unhandled rejection.
      }
    }
  })()

  return () => {
    if (stopped) return
    stopped = true
    try {
      lane.detach()
    } catch {
      // Detach is best-effort; observation cleanup must not throw to callers.
    }
  }
}

interface EndSubscriber {
  active: boolean
  listener: (ended: BlengEnd) => void
  onError?: (error: unknown) => void
}

interface EndCoordinator {
  subscribers: Set<EndSubscriber>
  settled?: BlengEnd
  running: boolean
}

const endCoordinators = new WeakMap<BlengConnection, EndCoordinator>()

function startEndPump(connection: BlengConnection, coordinator: EndCoordinator): void {
  if (coordinator.running || coordinator.settled !== undefined) {
    return
  }
  coordinator.running = true
  void (async () => {
    try {
      while (coordinator.subscribers.size > 0 && coordinator.settled === undefined) {
        let ended: BlengEnd
        try {
          ended = await connection.awaitEnd(IDLE_TIMEOUT_MS)
        } catch (error) {
          if (isBlengTimeout(error)) {
            continue
          }
          // Transient errors (such as `delivery.pull_busy` from an external pull) must not
          // permanently poison future `watchEnd` subscribers on the same connection.
          const targets = Array.from(coordinator.subscribers)
          coordinator.subscribers.clear()
          for (const sub of targets) {
            if (!sub.active) continue
            sub.active = false
            try {
              sub.onError?.(error)
            } catch {
              // Isolate error-handler exceptions.
            }
          }
          return
        }
        coordinator.settled = ended
        const targets = Array.from(coordinator.subscribers)
        coordinator.subscribers.clear()
        for (const sub of targets) {
          if (!sub.active) continue
          sub.active = false
          try {
            sub.listener(ended)
          } catch {
            // Isolate subscriber exceptions so the watcher never leaks an unhandled rejection.
          }
        }
        return
      }
    } finally {
      coordinator.running = false
      // If a subscriber re-attached while the previous pull was unwinding, resume cleanly.
      if (coordinator.subscribers.size > 0 && coordinator.settled === undefined) {
        startEndPump(connection, coordinator)
      }
    }
  })()
}

/**
 * Delivers one link's retained end as a callback.
 *
 * Shares at most one underlying `connection.awaitEnd()` pull per connection so rapid unmount +
 * remount (e.g., React StrictMode) or multiple observers never collide with `delivery.pull_busy`.
 * The end is retained, so a link that already ended answers immediately.
 */
export function watchEnd(
  connection: BlengConnection,
  listener: (ended: BlengEnd) => void,
  onError?: (error: unknown) => void,
): StopWatching {
  let coordinator = endCoordinators.get(connection)
  if (coordinator === undefined) {
    coordinator = { subscribers: new Set(), running: false }
    endCoordinators.set(connection, coordinator)
  }
  const settled = coordinator.settled
  if (settled !== undefined) {
    let cancelled = false
    queueMicrotask(() => {
      if (cancelled) return
      try {
        listener(settled)
      } catch {
        // Isolate subscriber exceptions.
      }
    })
    return () => {
      cancelled = true
    }
  }
  const subscriber: EndSubscriber =
    onError === undefined ? { active: true, listener } : { active: true, listener, onError }
  coordinator.subscribers.add(subscriber)
  startEndPump(connection, coordinator)
  return () => {
    subscriber.active = false
    coordinator.subscribers.delete(subscriber)
  }
}
