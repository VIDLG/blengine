import type { BlengEventsOptions } from '../types/BlengOperation'
import { BlengOperationError, isBlengTimeout } from '../operation'
import { resolveTimeoutMs } from './errors'

const DEFAULT_EVENTS_POLL_TIMEOUT_MS = 30_000

/**
 * Exposes a bounded pull cursor as an `AsyncIterable` for `for await` loops.
 *
 * Idle timeouts (`bleng.timeout`) are retried transparently while the lane remains open. Exiting
 * the loop early (`break`, `return`, or an error inside the loop body) calls `detach()` only — it
 * never stops a native scan or disables a remote subscription.
 */
export function pullLaneEvents<TEvent extends { readonly kind: string }>(
  nextEvent: (timeoutMs?: number) => Promise<TEvent>,
  detach: () => void,
  options: BlengEventsOptions = {},
): AsyncIterable<TEvent> {
  // Validate eagerly so an invalid timeout throws at `events()` call time, matching `nextEvent()`.
  const pollTimeoutMs = resolveTimeoutMs(options.timeoutMs ?? DEFAULT_EVENTS_POLL_TIMEOUT_MS)
  return {
    async *[Symbol.asyncIterator](): AsyncIterator<TEvent> {
      let ended = false
      try {
        while (true) {
          let event: TEvent
          try {
            event = await nextEvent(pollTimeoutMs)
          } catch (error) {
            if (isBlengTimeout(error)) {
              continue
            }
            if (error instanceof BlengOperationError && error.code === 'delivery.detached') {
              ended = true
              return
            }
            throw error
          }
          if (event.kind === 'ended') {
            ended = true
            yield event
            return
          }
          yield event
        }
      } finally {
        if (!ended) {
          detach()
        }
      }
    },
  }
}
