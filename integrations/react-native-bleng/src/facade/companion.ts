import type {
  BlengCompanionPresence,
  BlengCompanionPresenceNext,
  BlengCompanionPresenceSubmission,
} from '../../specs/BlengCompanionPresence'
import { ForeignCompanionPresenceObservation_Tags } from '../generated/bleng_ffi'
import type {
  CentralCompanionPresenceObservationLike,
  ForeignCompanionPresenceObservation,
} from '../generated/bleng_ffi'
import type { LaneOwner } from './adapter'
import {
  adapterBridgeFailure,
  laneUnavailable,
  toFfiFailure,
  toStreamEnd,
} from './errors'
import { FacadeObject } from './facadeObject'

/**
 * Companion presence lane over the generated `CentralCompanionPresenceObservation` proxy.
 */

export function beginCompanionPresence(owner: LaneOwner): BlengCompanionPresenceSubmission {
  if (!owner.isAvailable()) {
    return { failure: laneUnavailable() }
  }

  try {
    const presence = owner.central.beginObserveCompanionPresence()
    return { companionPresence: new CentralCompanionPresenceFacade(presence) }
  } catch (error) {
    return { failure: toFfiFailure(error, 'Native adapter bridge failed.') }
  }
}

class CentralCompanionPresenceFacade extends FacadeObject implements BlengCompanionPresence {
  readonly name = 'CentralCompanionPresence'

  constructor(private readonly presence: CentralCompanionPresenceObservationLike) {
    super()
  }

  async nextEvent(timeoutMs: number): Promise<BlengCompanionPresenceNext> {
    try {
      return toCompanionPresenceNext(await this.presence.nextObservation(timeoutMs))
    } catch (error) {
      return { failure: toFfiFailure(error, 'Native adapter bridge failed.') }
    }
  }

  detach(): void {
    try {
      this.presence.detach()
    } catch {
      // Detach is observation-only; nothing native to tear down.
    }
  }

  override dispose(): void {
    this.detach()
  }
}

function toCompanionPresenceNext(
  value: ForeignCompanionPresenceObservation,
): BlengCompanionPresenceNext {
  switch (value.tag) {
    case ForeignCompanionPresenceObservation_Tags.Presence: {
      const presence = value.inner.presence
      return { present: presence.present, key: presence.key, localName: presence.localName }
    }
    case ForeignCompanionPresenceObservation_Tags.Ended:
      return { ended: toStreamEnd(value.inner.reason) }
    default:
      return { failure: adapterBridgeFailure() }
  }
}
