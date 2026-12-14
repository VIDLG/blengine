import type { BlengEventsOptions } from '../types/BlengOperation'
import { isBlengError } from '../operation'
import { pullEvents } from '../shared-js'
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
  const { timeoutMs = DEFAULT_EVENTS_POLL_TIMEOUT_MS } = options
  const pollTimeoutMs = resolveTimeoutMs(timeoutMs)
  return pullEvents(
    () => nextEvent(pollTimeoutMs),
    (event) => event.kind === 'ended',
    detach,
    isBlengError,
  )
}
