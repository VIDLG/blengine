import type {
  BlengCompanionPresence,
  BlengCompanionPresenceEvent,
} from '../types/BlengCompanionPresence'
import type { BlengEventsOptions } from '../types/BlengOperation'
import { ForeignCompanionPresenceObservation_Tags } from '../generated/bleng_ffi'
import type {
  CentralCompanionPresenceObservationLike,
  ForeignCompanionPresenceObservation,
} from '../generated/bleng_ffi'
import { BlengOperationError } from '../operation'
import type { LaneOwner } from './adapter'
import {
  adapterBridgeFailure,
  centralClosedFailure,
  resolveTimeoutMs,
  toFfiFailure,
  toStreamEnd,
} from './errors'
import { pullLaneEvents } from './events'

/**
 * Companion presence lane over the generated `CentralCompanionPresenceObservation` proxy.
 */

export function beginCompanionPresence(owner: LaneOwner): BlengCompanionPresence {
  if (!owner.isAvailable()) {
    throw new BlengOperationError(centralClosedFailure())
  }

  try {
    const presence = owner.central.beginObserveCompanionPresence()
    return new CentralCompanionPresenceFacade(presence)
  } catch (error) {
    throw new BlengOperationError(toFfiFailure(error, 'Native adapter bridge failed.'))
  }
}

class CentralCompanionPresenceFacade implements BlengCompanionPresence {
  constructor(private readonly presence: CentralCompanionPresenceObservationLike) {}

  async nextEvent(timeoutMs?: number): Promise<BlengCompanionPresenceEvent> {
    const budget = resolveTimeoutMs(timeoutMs)
    try {
      return toCompanionPresenceEvent(await this.presence.nextObservation(budget))
    } catch (error) {
      if (error instanceof BlengOperationError) {
        throw error
      }
      throw new BlengOperationError(toFfiFailure(error, 'Native adapter bridge failed.'))
    }
  }

  events(options?: BlengEventsOptions): AsyncIterable<BlengCompanionPresenceEvent> {
    return pullLaneEvents(
      (timeoutMs) => this.nextEvent(timeoutMs),
      () => this.detach(),
      options,
    )
  }

  detach(): void {
    try {
      this.presence.detach()
    } catch {
      // Detach is observation-only; nothing native to tear down.
    }
  }
}

function toCompanionPresenceEvent(
  value: ForeignCompanionPresenceObservation,
): BlengCompanionPresenceEvent {
  switch (value.tag) {
    case ForeignCompanionPresenceObservation_Tags.Presence: {
      const presence = value.inner.presence
      return {
        kind: 'presence',
        present: presence.present,
        key: presence.key,
        localName: presence.localName,
      }
    }
    case ForeignCompanionPresenceObservation_Tags.Ended:
      return { kind: 'ended', ended: toStreamEnd(value.inner.reason) }
    default:
      throw new BlengOperationError(adapterBridgeFailure())
  }
}
