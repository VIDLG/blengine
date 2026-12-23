import type {
  BlengAdapterEvent,
  BlengAdapterObservation,
} from '../types/BlengAdapterObservation'
import type {
  BlengAdapterSnapshot,
  BlengAdapterState,
  BlengAuthorizationState,
} from '../types/BlengCentral'
import type { BlengEventsOptions } from '../types/BlengOperation'
import { AdapterState, AuthorizationState } from '../generated/bleng_core'
import { ForeignAdapterObservation_Tags } from '../generated/bleng_ffi'
import type {
  CentralAdapterObservationLike,
  CentralLike,
  ForeignAdapterObservation,
  ForeignOwnerStart,
} from '../generated/bleng_ffi'
import { BlengOperationError } from '../operation'
import {
  adapterBridgeFailure,
  centralClosedFailure,
  resolveTimeoutMs,
  toFfiFailure,
  toStreamEnd,
} from './errors'
import { pullLaneEvents } from './events'

/**
 * Adapter observation lane over the generated `CentralAdapterObservation` proxy.
 */

export interface LaneOwner {
  readonly central: CentralLike
  /** False once the owner is closing/closed, so no submission can race shutdown. */
  readonly isAvailable: () => boolean
  /** False only once owner retirement actually completed (`ownerClosed: true`). */
  readonly isObservationOpen?: () => boolean
}

export function beginAdapterObservation(owner: LaneOwner): BlengAdapterObservation {
  if (!owner.isAvailable()) {
    throw new BlengOperationError(centralClosedFailure())
  }

  try {
    const observation = owner.central.beginObserveAdapter()
    return new CentralAdapterObservationFacade(observation)
  } catch (error) {
    throw new BlengOperationError(toFfiFailure(error, 'Native adapter bridge failed.'))
  }
}

class CentralAdapterObservationFacade implements BlengAdapterObservation {
  constructor(private readonly observation: CentralAdapterObservationLike) {}

  async nextEvent(timeoutMs?: number): Promise<BlengAdapterEvent> {
    const budget = resolveTimeoutMs(timeoutMs)
    try {
      return toAdapterEvent(await this.observation.nextObservation(budget))
    } catch (error) {
      if (error instanceof BlengOperationError) {
        throw error
      }
      throw new BlengOperationError(toFfiFailure(error, 'Native adapter bridge failed.'))
    }
  }

  events(options?: BlengEventsOptions): AsyncIterable<BlengAdapterEvent> {
    return pullLaneEvents(
      (timeoutMs) => this.nextEvent(timeoutMs),
      () => this.detach(),
      options,
    )
  }

  detach(): void {
    try {
      this.observation.detach()
    } catch {
      // Detach is observation-only; nothing native to tear down.
    }
  }
}

function toAdapterEvent(value: ForeignAdapterObservation): BlengAdapterEvent {
  switch (value.tag) {
    case ForeignAdapterObservation_Tags.Snapshot:
      return { kind: 'snapshot', snapshot: toAdapterSnapshot(value.inner.snapshot) }
    case ForeignAdapterObservation_Tags.Ended:
      return { kind: 'ended', ended: toStreamEnd(value.inner.reason) }
    default:
      throw new BlengOperationError(adapterBridgeFailure())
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
