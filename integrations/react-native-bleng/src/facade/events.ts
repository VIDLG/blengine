import type { BlengEventsOptions } from '../types/BlengOperation'
import { BlengOperationError, isBlengError } from '../operation'
import { pullEvents } from '../shared-js'
import { resolveTimeoutMs, toFfiFailure } from './errors'

const DEFAULT_EVENTS_POLL_TIMEOUT_MS = 30_000

/**
 * Shared single-consumer batched pull cursor for scan and notification lanes.
 *
 * Draining bursts in one FFI crossing prevents a briefly busy JS thread from overflowing the Rust
 * lane, while preserving terminal events across concurrent owner close and guarding against
 * overlapping pulls or post-detach delivery.
 */
export interface BatchedPullCursorConfig<TRawBatch, TEvent extends { readonly kind: string }> {
  readonly detachedMessage: string
  readonly busyMessage: string
  readonly bridgeMessage: string
  readonly isOwnerAvailable: () => boolean
  readonly ownerClosedEvent: () => TEvent
  readonly pullRawBatch: (timeoutMs: number) => Promise<TRawBatch>
  readonly decodeBatch: (batch: TRawBatch) => TEvent[]
  readonly detachNative: () => void
}

export class BatchedPullCursor<TRawBatch, TEvent extends { readonly kind: string }> {
  private buffered: TEvent[] = []
  private detached = false
  private pulling = false

  constructor(private readonly config: BatchedPullCursorConfig<TRawBatch, TEvent>) {}

  async nextEvent(timeoutMs?: number): Promise<TEvent> {
    const budget = resolveTimeoutMs(timeoutMs)
    if (this.detached) {
      throw this.detachedError()
    }
    // Check `pulling` first so a concurrent caller cannot mutate `buffered` while a pull is active.
    if (this.pulling) {
      throw new BlengOperationError({
        domain: 'delivery',
        code: 'delivery.pull_busy',
        message: this.config.busyMessage,
      })
    }
    if (!this.config.isOwnerAvailable()) {
      const terminal = this.buffered.find((item) => item.kind === 'ended')
      this.buffered = []
      return terminal ?? this.config.ownerClosedEvent()
    }
    const ready = this.buffered.shift()
    if (ready !== undefined) {
      return ready
    }
    this.pulling = true
    try {
      const batch = await this.config.pullRawBatch(budget)
      if (this.detached) {
        this.buffered = []
        throw this.detachedError()
      }
      const items = this.config.decodeBatch(batch)
      // Preserve an explicit native terminal (e.g. failed/overflowed) even if close() finished
      // concurrently; drop stale non-terminal items once the owner is closed.
      if (!this.config.isOwnerAvailable()) {
        const terminal = items.find((item) => item.kind === 'ended')
        this.buffered = []
        return terminal ?? this.config.ownerClosedEvent()
      }
      this.buffered = items
      return this.buffered.shift() as TEvent
    } catch (error) {
      if (error instanceof BlengOperationError) {
        throw error
      }
      throw new BlengOperationError(toFfiFailure(error, this.config.bridgeMessage))
    } finally {
      this.pulling = false
    }
  }

  events(options?: BlengEventsOptions): AsyncIterable<TEvent> {
    return pullLaneEvents(
      (timeoutMs) => this.nextEvent(timeoutMs),
      () => this.detach(),
      options,
    )
  }

  detach(): void {
    this.detached = true
    this.buffered = []
    try {
      this.config.detachNative()
    } catch {
      // Detach is observation-only; there is no native teardown to report.
    }
  }

  private detachedError(): BlengOperationError {
    return new BlengOperationError({
      domain: 'delivery',
      code: 'delivery.detached',
      message: this.config.detachedMessage,
    })
  }
}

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
