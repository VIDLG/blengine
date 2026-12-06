import type {
  BlengDeviceInfo,
  BlengDeviceQuery,
  BlengDeviceQueryKind,
  BlengDeviceQueryResult,
  BlengDeviceQuerySubmission,
  BlengPeripheralAdoptSubmission,
  BlengPlatformAdopt,
  BlengPlatformAdoptResult,
  BlengPlatformAdoptSubmission,
} from '../../specs/BlengCentral'
import type { BlengReceipt } from '../../specs/BlengFailure'
import { DeviceQueryKind } from '../generated/bleng_core'
import type { DeviceRecord } from '../generated/bleng_core'
import type {
  CentralDeviceQueryLike,
  CentralPlatformAdoptionLike,
} from '../generated/bleng_ffi'
import { wrapPeripheral } from './peripheral'
import type { LaneOwner } from './adapter'
import {
  laneUnavailable,
  toCancelReceipt,
  toFfiFailure,
} from './errors'
import { FacadeObject } from './facadeObject'

/**
 * Inventory/adoption lane over the generated `CentralDeviceQuery`, `CentralPeripheral`,
 * and `CentralPlatformAdoption` proxies.
 */

const ADAPTER_BRIDGE_MESSAGE = 'Native adapter bridge failed.'

function deviceQueryKindOf(kind: BlengDeviceQueryKind): DeviceQueryKind {
  switch (kind) {
    case 'connected':
      return DeviceQueryKind.Connected
    case 'bonded':
      return DeviceQueryKind.Bonded
    case 'companion':
      return DeviceQueryKind.Companion
  }
}

export function beginDeviceQuery(
  owner: LaneOwner,
  kind: BlengDeviceQueryKind,
  serviceUuids: string[],
): BlengDeviceQuerySubmission {
  if (!owner.isAvailable()) {
    return { failure: laneUnavailable() }
  }

  try {
    const query = owner.central.beginQueryDevices(
      deviceQueryKindOf(kind),
      serviceUuids.map((value) => ({ value })),
    )
    return { query: new CentralDeviceQueryFacade(query) }
  } catch (error) {
    return { failure: toFfiFailure(error, ADAPTER_BRIDGE_MESSAGE) }
  }
}

export function adoptPeripheral(owner: LaneOwner, key: string): BlengPeripheralAdoptSubmission {
  if (!owner.isAvailable()) {
    return { failure: laneUnavailable() }
  }

  try {
    return { peripheral: wrapPeripheral(owner.central.adoptPeripheral(key), owner.isAvailable) }
  } catch (error) {
    return { failure: toFfiFailure(error, ADAPTER_BRIDGE_MESSAGE) }
  }
}

export function adoptPlatform(owner: LaneOwner, platformId: string): BlengPlatformAdoptSubmission {
  if (!owner.isAvailable()) {
    return { failure: laneUnavailable() }
  }

  try {
    const adoption = owner.central.beginAdoptPlatform(platformId)
    return { adoption: new CentralPlatformAdoptFacade(adoption, owner.isAvailable) }
  } catch (error) {
    return { failure: toFfiFailure(error, ADAPTER_BRIDGE_MESSAGE) }
  }
}

class CentralDeviceQueryFacade extends FacadeObject implements BlengDeviceQuery {
  readonly name = 'CentralDeviceQuery'

  constructor(private readonly query: CentralDeviceQueryLike) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengDeviceQueryResult> {
    try {
      const devices = await this.query.wait(timeoutMs)
      return { devices: devices.map(toDeviceInfo) }
    } catch (error) {
      return { failure: toFfiFailure(error, ADAPTER_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.query.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, ADAPTER_BRIDGE_MESSAGE) }
    }
  }
}

class CentralPlatformAdoptFacade extends FacadeObject implements BlengPlatformAdopt {
  readonly name = 'CentralPlatformAdopt'

  constructor(
    private readonly adoption: CentralPlatformAdoptionLike,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengPlatformAdoptResult> {
    try {
      const peripheral = await this.adoption.wait(timeoutMs)
      return { peripheral: wrapPeripheral(peripheral, this.isOwnerAvailable) }
    } catch (error) {
      return { failure: toFfiFailure(error, ADAPTER_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.adoption.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, ADAPTER_BRIDGE_MESSAGE) }
    }
  }
}

function toDeviceInfo(value: DeviceRecord): BlengDeviceInfo {
  return {
    key: value.key,
    platformId: value.platformId,
    localName: value.localName,
    connected: value.connected,
    bonded: value.bonded,
  }
}
