import type {
  BlengAdapterSnapshot,
  BlengAdapterState,
  BlengAuthorizationState,
} from '../../specs/BlengCentral'
import type {
  BlengAdapterNext,
  BlengAdapterObservation,
  BlengAdapterObservationSubmission,
} from '../../specs/BlengAdapterObservation'
import { AdapterState, AuthorizationState } from '../generated/bleng_core'
import { ForeignAdapterObservation_Tags } from '../generated/bleng_ffi'
import type {
  CentralAdapterObservationLike,
  CentralLike,
  ForeignAdapterObservation,
  ForeignOwnerStart,
} from '../generated/bleng_ffi'
import {
  adapterBridgeFailure,
  laneUnavailable,
  toFfiFailure,
  toStreamEnd,
} from './errors'
import { FacadeObject } from './facadeObject'

/**
 * Adapter observation lane over the generated `CentralAdapterObservation` proxy.
 */

export interface LaneOwner {
  readonly central: CentralLike
  /** False once the owner is closing/closed, so no submission can race shutdown. */
  readonly isAvailable: () => boolean
}

export function beginAdapterObservation(owner: LaneOwner): BlengAdapterObservationSubmission {
  if (!owner.isAvailable()) {
    return { failure: laneUnavailable() }
  }

  try {
    const observation = owner.central.beginObserveAdapter()
    return { adapterObservation: new CentralAdapterObservationFacade(observation) }
  } catch (error) {
    return { failure: toFfiFailure(error, 'Native adapter bridge failed.') }
  }
}

class CentralAdapterObservationFacade extends FacadeObject implements BlengAdapterObservation {
  readonly name = 'CentralAdapterObservation'

  constructor(private readonly observation: CentralAdapterObservationLike) {
    super()
  }

  async nextEvent(timeoutMs: number): Promise<BlengAdapterNext> {
    try {
      return toAdapterNext(await this.observation.nextObservation(timeoutMs))
    } catch (error) {
      return { failure: toFfiFailure(error, 'Native adapter bridge failed.') }
    }
  }

  detach(): void {
    try {
      this.observation.detach()
    } catch {
      // Detach is observation-only; nothing native to tear down.
    }
  }

  override dispose(): void {
    this.detach()
  }
}

function toAdapterNext(value: ForeignAdapterObservation): BlengAdapterNext {
  switch (value.tag) {
    case ForeignAdapterObservation_Tags.Snapshot:
      return { snapshot: toAdapterSnapshot(value.inner.snapshot) }
    case ForeignAdapterObservation_Tags.Ended:
      return { ended: toStreamEnd(value.inner.reason) }
    default:
      return { failure: adapterBridgeFailure() }
  }
}

function adapterStateOf(value: AdapterState): BlengAdapterState {
  switch (value) {
    case AdapterState.Unknown:
      return 'unknown'
    case AdapterState.Unavailable:
      return 'unavailable'
    case AdapterState.PoweredOff:
      return 'poweredOff'
    case AdapterState.PoweredOn:
      return 'poweredOn'
    case AdapterState.Resetting:
      return 'resetting'
    default:
      return 'unknown'
  }
}

function authorizationStateOf(value: AuthorizationState): BlengAuthorizationState {
  switch (value) {
    case AuthorizationState.NotRequired:
      return 'notRequired'
    case AuthorizationState.NotDetermined:
      return 'notDetermined'
    case AuthorizationState.Denied:
      return 'denied'
    case AuthorizationState.Restricted:
      return 'restricted'
    case AuthorizationState.Authorized:
      return 'authorized'
    default:
      return 'notRequired'
  }
}

export function toAdapterSnapshot(
  value: ForeignOwnerStart['adapterSnapshot'],
): BlengAdapterSnapshot {
  return {
    state: adapterStateOf(value.state),
    scanAuthorization: authorizationStateOf(value.scanAuthorization),
    connectionAuthorization: authorizationStateOf(value.connectionAuthorization),
    name: value.name,
  }
}
