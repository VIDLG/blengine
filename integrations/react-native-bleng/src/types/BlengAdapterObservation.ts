/// <reference lib="esnext.disposable" preserve="true" />
import type { BlengAdapterSnapshot } from './BlengCentral'
import type { BlengEnd } from './BlengEnd'
import type { BlengEventsOptions } from './BlengOperation'

export interface BlengAdapterSnapshotEvent {
  kind: 'snapshot'
  snapshot: BlengAdapterSnapshot
}

export interface BlengAdapterEndedEvent {
  kind: 'ended'
  /** Reports `ownerClosed` or `detached`. */
  ended: BlengEnd
}

export type BlengAdapterEvent = BlengAdapterSnapshotEvent | BlengAdapterEndedEvent

/**
 * The adapter's own reported state, as a stream.
 *
 * This is the only surface that reports a radio change *after* `initialize()`: the snapshot here is
 * what the platform said, never what the App assumed. It is an observation and nothing else — the
 * engine's recovery, the adapter and every operation stay independent of whether anyone is pulling.
 */
export interface BlengAdapterObservation {
  /** At most one pending pull; rejects with `BlengOperationError` on timeout/fault. */
  nextEvent(timeoutMs?: number): Promise<BlengAdapterEvent>
  /**
   * Exposes this observation cursor as an `AsyncIterable` for `for await` loops.
   *
   * Idle timeouts (`bleng.timeout`) are retried transparently. Exiting the loop early calls
   * `detach()` only.
   */
  events(options?: BlengEventsOptions): AsyncIterable<BlengAdapterEvent>
  /** Ends observation only. Never alters adapter state or other observers. */
  detach(): void
  [Symbol.dispose](): void
}
