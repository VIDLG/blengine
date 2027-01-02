/// <reference lib="esnext.disposable" preserve="true" />
import type { BlengEnd } from './BlengEnd'
import type { BlengCancelOutcome } from './BlengFailure'
import type { BlengEventsOptions, BlengOperation } from './BlengOperation'

/** What the caller asks for. The platform decides which mode is actually used. */
export type BlengNotificationModeRequest =
  | 'platformDefault'
  | 'requireNotification'
  | 'requireIndication'

export type BlengNotificationMode = 'notification' | 'indication'

/**
 * One subscription's values.
 *
 * This is a stream, not a single-shot receipt: a slow consumer fails closed instead of losing a
 * value, so `nextEvent` (or `events()`) must be pulled to keep the subscription readable.
 */
export interface BlengSubscription {
  /**
   * Consumes the original enable result, resolving with the active notification mode when the
   * platform reports it (`undefined` otherwise), or rejecting with `BlengOperationError`.
   */
  waitUntilEnabled(timeoutMs?: number): Promise<BlengNotificationMode | undefined>
  /** Requests cancellation of the enable operation; does not roll back a completed subscription. */
  cancelEnable(): Promise<BlengCancelOutcome>
  /** At most one pending pull; rejects with `BlengOperationError` on timeout/fault. */
  nextEvent(timeoutMs?: number): Promise<BlengSubscriptionEvent>
  /**
   * Exposes this subscription's observation cursor as an `AsyncIterable` for `for await` loops.
   *
   * Idle timeouts (`bleng.timeout`) are retried transparently. Exiting the loop early calls
   * `detach()` only — call `beginDisable()` to disable notifications on the remote peer.
   */
  events(options?: BlengEventsOptions): AsyncIterable<BlengSubscriptionEvent>
  beginDisable(): BlengOperation<void>
  /** Ends observation only; the native subscription and an explicit disable stay independent. */
  detach(): void
  [Symbol.dispose](): void
}

export interface BlengSubscriptionValueEvent {
  kind: 'value'
  value: Uint8Array
}

export interface BlengSubscriptionEndedEvent {
  kind: 'ended'
  /** Reports `requested`, `connectionClosed`, `ownerClosed`, `overflowed` or `gattInvalidated`. */
  ended: BlengEnd
}

export type BlengSubscriptionEvent = BlengSubscriptionValueEvent | BlengSubscriptionEndedEvent
