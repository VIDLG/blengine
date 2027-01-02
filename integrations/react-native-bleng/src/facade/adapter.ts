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
import { attachSymbolDispose } from '../shared-js'
import {
  adapterBridgeFailure,
  centralClosedFailure,
  toFfiFailure,
  toStreamEnd,
} from './errors'
import { SinglePullCursor } from './events'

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
  private readonly cursor: SinglePullCursor<ForeignAdapterObservation, BlengAdapterEvent>

  constructor(observation: CentralAdapterObservationLike) {
    this.cursor = new SinglePullCursor<ForeignAdapterObservation, BlengAdapterEvent>({
      busyMessage: 'another adapter observation pull is pending',
      bridgeMessage: 'Native adapter bridge failed.',
      detachedEvent: () => ({ kind: 'ended', ended: { reason: 'detached' } }),
      pullRaw: (budget) => observation.nextObservation(budget),
      decode: toAdapterEvent,
      detachNative: () => observation.detach(),
    })
  }

  nextEvent(timeoutMs?: number): Promise<BlengAdapterEvent> {
    return this.cursor.nextEvent(timeoutMs)
  }

  events(options?: BlengEventsOptions): AsyncIterable<BlengAdapterEvent> {
    return this.cursor.events(options)
  }

  detach(): void {
    this.cursor.detach()
  }
}

interface CentralAdapterObservationFacade {
  [Symbol.dispose](): void
}
attachSymbolDispose(CentralAdapterObservationFacade.prototype, 'sync', 'detach')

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
