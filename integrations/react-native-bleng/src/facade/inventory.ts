import type {
  BlengDeviceInfo,
  BlengDeviceQueryKind,
} from '../types/BlengCentral'
import type { BlengOperation } from '../types/BlengOperation'
import type { BlengPeripheral } from '../types/BlengScan'
import { DeviceQueryKind } from '../generated/bleng_core'
import type { DeviceRecord } from '../generated/bleng_core'
import { BlengOperationError } from '../operation'
import type { LaneOwner } from './adapter'
import { centralClosedFailure, toFfiFailure } from './errors'
import { wrapOperation } from './operation'
import { wrapPeripheral } from './peripheral'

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
    default:
      throw new BlengOperationError({
        domain: 'input',
        code: 'invalid_device_query_kind',
        message: `invalid device query kind: ${String(kind)}`,
      })
  }
}

export function beginDeviceQuery(
  owner: LaneOwner,
  kind: BlengDeviceQueryKind,
  serviceUuids: string[] = [],
): BlengOperation<BlengDeviceInfo[]> {
  if (!owner.isAvailable()) {
    throw new BlengOperationError(centralClosedFailure())
  }
  const mappedKind = deviceQueryKindOf(kind)
  if (!Array.isArray(serviceUuids)) {
    throw new BlengOperationError({
      domain: 'input',
      code: 'invalid_device_query',
      message: 'serviceUuids must be an array of UUID strings',
    })
  }

  try {
    const query = owner.central.beginQueryDevices(
      mappedKind,
      serviceUuids.map((value) => ({ value })),
    )
    return wrapOperation(query, ADAPTER_BRIDGE_MESSAGE, (devices) =>
      devices.map(toDeviceInfo),
    )
  } catch (error) {
    throw new BlengOperationError(toFfiFailure(error, ADAPTER_BRIDGE_MESSAGE))
  }
}

export function adoptPeripheral(owner: LaneOwner, key: string): BlengPeripheral {
  if (!owner.isAvailable()) {
    throw new BlengOperationError(centralClosedFailure())
  }

  try {
    return wrapPeripheral(
      owner.central.adoptPeripheral(key),
      owner.isObservationOpen ?? owner.isAvailable,
    )
  } catch (error) {
    throw new BlengOperationError(toFfiFailure(error, ADAPTER_BRIDGE_MESSAGE))
  }
}

export function beginAdoptPlatform(
  owner: LaneOwner,
  platformId: string,
): BlengOperation<BlengPeripheral> {
  if (!owner.isAvailable()) {
    throw new BlengOperationError(centralClosedFailure())
  }

  try {
    const adoption = owner.central.beginAdoptPlatform(platformId)
    return wrapOperation(adoption, ADAPTER_BRIDGE_MESSAGE, (peripheral) =>
      wrapPeripheral(peripheral, owner.isObservationOpen ?? owner.isAvailable),
    )
  } catch (error) {
    throw new BlengOperationError(toFfiFailure(error, ADAPTER_BRIDGE_MESSAGE))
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
