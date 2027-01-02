import type { BlengCancelOutcome } from './BlengFailure'

/**
 * Options for a pull-lane `events()` async iterable.
 *
 * `timeoutMs` controls the internal per-pull idle poll budget (default 30 000 ms). Idle timeouts
 * (`bleng.timeout`) are retried transparently while the lane remains open.
 */
export interface BlengEventsOptions {
  /** Per-pull idle poll budget in milliseconds (defaults to 30 000 ms). */
  timeoutMs?: number | undefined
}

/**
 * One bounded, single-shot BLE operation returned by `begin*()`.
 *
 * Submitting a `begin*()` method creates a native reservation immediately; `wait()` consumes its
 * single terminal result (`T`) or rejects with `BlengOperationError`, and `cancel()` submits an
 * explicit cancellation request. Dropping the returned object or its `wait()` promise never
 * cancels native work, and a `cancel()` receipt records that a request was submitted rather than
 * local rollback.
 */
export interface BlengOperation<T> {
  /**
   * Waits up to `timeoutMs` (default 10 000 ms) for the single terminal result `T`, or rejects with
   * `BlengOperationError`.
   *
   * A caller timeout (`bleng.timeout`) ends only this wait; native work continues until it settles
   * or is explicitly cancelled.
   */
  wait(timeoutMs?: number): Promise<T>
  /**
   * Submits an explicit cancellation request for this operation.
   *
   * Resolves with the typed {@link BlengCancelOutcome} receipt (`requested`, `alreadyTerminal`,
   * `notInFlight`, `notCancellable`, or `ownerUnavailable`), or rejects with `BlengOperationError`
   * on a real transport/bridge fault.
   */
  cancel(): Promise<BlengCancelOutcome>
}
