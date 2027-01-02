import type { BlengErrorCode, BlengFailureInfo, BlengPlatformDetails } from './types/BlengFailure'
import type { BlengOperation } from './types/BlengOperation'
import { failureReason } from './reason'
import { validateOptionalDuration } from './shared-js'

/**
 * Default bounded wait budget (10 seconds) used when `timeoutMs` is omitted on `wait()`,
 * `waitUntilStarted()`, `waitUntilEnabled()`, `nextEvent()`, `nextState()`, `awaitEnd()`,
 * `awaitInvalidated()`, or `run()`.
 */
export const DEFAULT_OPERATION_TIMEOUT_MS = 10_000


/**
 * The subset of the standard `AbortSignal` this package binds to.
 *
 * A DOM/RN `AbortSignal` (from `new AbortController().signal`) is structurally assignable, so
 * callers pass it unchanged; this package does not depend on DOM lib types just to name it.
 */
export interface AbortSignalLike {
  readonly aborted: boolean
  addEventListener(type: 'abort', listener: () => void, options?: { once?: boolean }): void
  removeEventListener(type: 'abort', listener: () => void): void
}

/** Options accepted by {@link run}. */
export interface BlengRunOptions {
  /** Bounded wait budget in milliseconds (defaults to {@link DEFAULT_OPERATION_TIMEOUT_MS}). */
  timeoutMs?: number | undefined
  /**
   * Optional cancellation signal. Aborting submits `operation.cancel()` once; it is a request, not
   * local rollback, so `run()` still settles from the native outcome.
   */
  signal?: AbortSignalLike | undefined
}

/**
 * A native BLEngine failure raised as an exception so `await` and `try`/`catch` form one path.
 *
 * `code` is the only field safe for control flow; `message` and `reason` are for display/logs.
 */
export class BlengOperationError extends Error {
  readonly failure: BlengFailureInfo

  constructor(failure: BlengFailureInfo) {
    super(failure.message)
    this.name = 'BlengOperationError'
    this.failure = failure
  }

  /** The only field safe for control flow. */
  get code(): BlengErrorCode {
    return this.failure.code
  }

  /** Stable English sentence for display/logs; never use it for control flow. */
  get reason(): string {
    return failureReason(this.failure)
  }

  get domain(): BlengFailureInfo['domain'] {
    return this.failure.domain
  }

  get platform(): BlengPlatformDetails | undefined {
    return this.failure.platform
  }

  /** True when this error is a caller wait deadline (`bleng.timeout`). */
  get isTimeout(): boolean {
    return this.failure.code === 'bleng.timeout'
  }
}

/** True when `value` is a {@link BlengOperationError} raised by this package. */
export function isBlengError(value: unknown): value is BlengOperationError {
  return value instanceof BlengOperationError
}

/**
 * True when `value` is a {@link BlengOperationError} reporting a caller wait deadline
 * (`bleng.timeout`).
 *
 * For `nextEvent`, `nextState`, `awaitEnd`, and `awaitInvalidated`, a timeout only ends the
 * current wait. You can wait again on the same handle.
 */
export function isBlengTimeout(value: unknown): boolean {
  return value instanceof BlengOperationError && value.isTimeout
}

/**
 * Waits for one submitted {@link BlengOperation} to settle, forwarding an optional
 * {@link AbortSignalLike} to `operation.cancel()`.
 *
 * This is a thin convenience over `operation.wait(timeoutMs)` and `operation.cancel()`:
 *
 * - dropping the returned promise never cancels native work;
 * - aborting `signal` submits `operation.cancel()` once, which is a cancellation request rather
 *   than local rollback — the promise still settles with whatever native reports;
 * - any failure rejects with {@link BlengOperationError}.
 *
 * ```ts
 * const connection = await run(peripheral.beginConnect(), { timeoutMs: 10_000, signal })
 * ```
 */
export async function run<T>(
  operation: BlengOperation<T>,
  options: BlengRunOptions = {},
): Promise<T> {
  const { timeoutMs, signal } = options
  validateOptionalDuration(timeoutMs, 'timeout', BlengOperationError)
  const onAbort = (): void => {
    // The cancel receipt is deliberately not the wait result; a rejected cancel is not surfaced here.
    void operation.cancel().catch(() => {})
  }
  if (signal !== undefined) {
    if (signal.aborted) {
      onAbort()
    } else {
      signal.addEventListener('abort', onAbort, { once: true })
    }
  }
  try {
    return await operation.wait(timeoutMs)
  } finally {
    signal?.removeEventListener('abort', onAbort)
  }
}
