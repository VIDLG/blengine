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
import { attachSymbolDispose } from '../shared-js'
import type { LaneOwner } from './adapter'
import {
  adapterBridgeFailure,
  centralClosedFailure,
  toFfiFailure,
  toStreamEnd,
} from './errors'
import { SinglePullCursor } from './events'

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
  private readonly cursor: SinglePullCursor<
    ForeignCompanionPresenceObservation,
    BlengCompanionPresenceEvent
  >

  constructor(presence: CentralCompanionPresenceObservationLike) {
    this.cursor = new SinglePullCursor<
      ForeignCompanionPresenceObservation,
      BlengCompanionPresenceEvent
    >({
      busyMessage: 'another companion presence pull is pending',
      bridgeMessage: 'Native adapter bridge failed.',
      detachedEvent: () => ({ kind: 'ended', ended: { reason: 'detached' } }),
      pullRaw: (budget) => presence.nextObservation(budget),
      decode: toCompanionPresenceEvent,
      detachNative: () => presence.detach(),
    })
  }

  nextEvent(timeoutMs?: number): Promise<BlengCompanionPresenceEvent> {
    return this.cursor.nextEvent(timeoutMs)
  }

  events(options?: BlengEventsOptions): AsyncIterable<BlengCompanionPresenceEvent> {
    return this.cursor.events(options)
  }

  detach(): void {
    this.cursor.detach()
  }
}

interface CentralCompanionPresenceFacade {
  [Symbol.dispose](): void
}
attachSymbolDispose(CentralCompanionPresenceFacade.prototype, 'sync', 'detach')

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
