import type { BlengEventsOptions } from '../types/BlengOperation'
import { BlengOperationError, isBlengError } from '../operation'
import { pullEvents } from '../shared-js'
import { resolveTimeoutMs, toFfiFailure } from './errors'

const DEFAULT_EVENTS_POLL_TIMEOUT_MS = 30_000

export function resolveEventsPollTimeoutMs(options?: BlengEventsOptions): number {
  const { timeoutMs = DEFAULT_EVENTS_POLL_TIMEOUT_MS } = options ?? {}
  return resolveTimeoutMs(timeoutMs)
}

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
  private retainedTerminal: TEvent | undefined
  private detached = false
  private pulling = false
  private activeToken: symbol | undefined

  constructor(private readonly config: BatchedPullCursorConfig<TRawBatch, TEvent>) {}

  nextEvent(timeoutMs?: number): Promise<TEvent> {
    return this.nextEventWithToken(timeoutMs)
  }

  private async nextEventWithToken(timeoutMs?: number, token?: symbol): Promise<TEvent> {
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
      const terminal = this.retainedTerminal ?? this.buffered.find((item) => item.kind === 'ended')
      this.buffered = []
      if (terminal !== undefined) {
        this.retainedTerminal = terminal
        return terminal
      }
      return this.config.ownerClosedEvent()
    }
    const ready = this.buffered.shift()
    if (ready !== undefined) {
      if (ready.kind === 'ended') {
        this.retainedTerminal = ready
      }
      return ready
    }
    const pullToken = token ?? Symbol()
    this.pulling = true
    this.activeToken = pullToken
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
        const terminal = this.retainedTerminal ?? items.find((item) => item.kind === 'ended')
        this.buffered = []
        if (terminal !== undefined) {
          this.retainedTerminal = terminal
          return terminal
        }
        return this.config.ownerClosedEvent()
      }
      this.buffered = items
      const first = this.buffered.shift() as TEvent
      if (first.kind === 'ended') {
        this.retainedTerminal = first
      }
      return first
    } catch (error) {
      if (error instanceof BlengOperationError) {
        throw error
      }
      throw new BlengOperationError(toFfiFailure(error, this.config.bridgeMessage))
    } finally {
      this.pulling = false
      if (this.activeToken === pullToken) {
        this.activeToken = undefined
      }
    }
  }

  events(options?: BlengEventsOptions): AsyncIterable<TEvent> {
    const pollTimeoutMs = resolveEventsPollTimeoutMs(options)
    return {
      [Symbol.asyncIterator]: (): AsyncIterator<TEvent> => {
        const pullToken = Symbol()
        return pullEvents(
          () => this.nextEventWithToken(pollTimeoutMs, pullToken),
          (event) => event.kind === 'ended',
          () => this.detach(),
          isBlengError,
          () => this.activeToken === pullToken,
        )[Symbol.asyncIterator]()
      },
    }
  }

  detach(): void {
    this.detached = true
    this.buffered = []
    this.retainedTerminal = undefined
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
 * Shared single-consumer pull cursor for adapter and companion-presence observation lanes.
 *
 * Mirrors `BatchedPullCursor`'s single-pending-pull and synchronous local `detach()` guard so an
 * already-settled native observation cannot deliver a live event after `detach()` has returned.
 */
export interface SinglePullCursorConfig<TRaw, TEvent extends { readonly kind: string }> {
  readonly busyMessage: string
  readonly bridgeMessage: string
  readonly detachedEvent: () => TEvent
  readonly pullRaw: (timeoutMs: number) => Promise<TRaw>
  readonly decode: (raw: TRaw) => TEvent
  readonly detachNative: () => void
}

export class SinglePullCursor<TRaw, TEvent extends { readonly kind: string }> {
  private detached = false
  private pulling = false
  private activeToken: symbol | undefined

  constructor(private readonly config: SinglePullCursorConfig<TRaw, TEvent>) {}

  nextEvent(timeoutMs?: number): Promise<TEvent> {
    return this.nextEventWithToken(timeoutMs)
  }

  private async nextEventWithToken(timeoutMs?: number, token?: symbol): Promise<TEvent> {
    const budget = resolveTimeoutMs(timeoutMs)
    if (this.detached) {
      return this.config.detachedEvent()
    }
    if (this.pulling) {
      throw new BlengOperationError({
        domain: 'delivery',
        code: 'delivery.pull_busy',
        message: this.config.busyMessage,
      })
    }
    const pullToken = token ?? Symbol()
    this.pulling = true
    this.activeToken = pullToken
    try {
      const raw = await this.config.pullRaw(budget)
      if (this.detached) {
        return this.config.detachedEvent()
      }
      return this.config.decode(raw)
    } catch (error) {
      if (error instanceof BlengOperationError) {
        throw error
      }
      throw new BlengOperationError(toFfiFailure(error, this.config.bridgeMessage))
    } finally {
      this.pulling = false
      if (this.activeToken === pullToken) {
        this.activeToken = undefined
      }
    }
  }

  events(options?: BlengEventsOptions): AsyncIterable<TEvent> {
    const pollTimeoutMs = resolveEventsPollTimeoutMs(options)
    return {
      [Symbol.asyncIterator]: (): AsyncIterator<TEvent> => {
        const pullToken = Symbol()
        return pullLaneEvents(
          (timeoutMs) => this.nextEventWithToken(timeoutMs, pullToken),
          () => this.detach(),
          { timeoutMs: pollTimeoutMs },
          () => this.activeToken === pullToken,
        )[Symbol.asyncIterator]()
      },
    }
  }

  detach(): void {
    this.detached = true
    try {
      this.config.detachNative()
    } catch {
      // Detach is observation-only; nothing native to tear down.
    }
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
  canDetachPending?: () => boolean,
): AsyncIterable<TEvent> {
  const pollTimeoutMs = resolveEventsPollTimeoutMs(options)
  return pullEvents(
    () => nextEvent(pollTimeoutMs),
    (event) => event.kind === 'ended',
    detach,
    isBlengError,
    canDetachPending,
  )
}
