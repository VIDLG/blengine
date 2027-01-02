/// <reference lib="esnext.disposable" preserve="true" />
import type { BlengEnd } from './BlengEnd'
import type { BlengEventsOptions } from './BlengOperation'

/**
 * One presence transition for one associated peer.
 *
 * Presence is an association fact, not a link: `present` never means connected. `key` is the
 * owner-scoped inventory key, comparable with `peripheral.key` for the same peer; `localName` is
 * the platform's association label when it has one. Transitions are edge-triggered while the
 * observation is open, so a late observer does not receive a replayed current state.
 */
export interface BlengCompanionPresenceTransitionEvent {
  kind: 'presence'
  present: boolean
  key: string
  localName?: string
}

export interface BlengCompanionPresenceEndedEvent {
  kind: 'ended'
  /** Reports `ownerClosed` or `detached`. */
  ended: BlengEnd
}

export type BlengCompanionPresenceEvent =
  | BlengCompanionPresenceTransitionEvent
  | BlengCompanionPresenceEndedEvent

/**
 * Live presence transitions for an associated peer.
 *
 * This is observation only. It cannot associate, connect or change the adapter, and whether anyone
 * pulls has no effect on the association or the platform's presence subscription. Presence needs an
 * association created with `notifyOnDeviceNearby`; without it the platform reports nothing.
 */
export interface BlengCompanionPresence {
  /** At most one pending pull; rejects with `BlengOperationError` on timeout/fault. */
  nextEvent(timeoutMs?: number): Promise<BlengCompanionPresenceEvent>
  /**
   * Exposes this presence observation cursor as an `AsyncIterable` for `for await` loops.
   *
   * Idle timeouts (`bleng.timeout`) are retried transparently. Exiting the loop early calls
   * `detach()` only.
   */
  events(options?: BlengEventsOptions): AsyncIterable<BlengCompanionPresenceEvent>
  /** Ends observation only. Never changes the companion association or platform presence state. */
  detach(): void
  [Symbol.dispose](): void
}
