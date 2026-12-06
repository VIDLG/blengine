import type {
  BlengCharacteristicProperties,
  BlengGattCharacteristic,
  BlengGattDescriptor,
  BlengGattSession,
  BlengServiceKind,
} from '@blengine/react-native-bleng'
import {
  GATT_ADDRESSABLE_LIMIT,
  GATT_DESCRIPTOR_LIMIT,
  gattCharacteristicText,
  gattPropertyFlags,
  resolveDeclaredGattTarget,
  retainGattCharacteristicsRoundRobin,
  type GattTargetStatus,
} from '@blengine/scene-contract'

export {
  GATT_ADDRESSABLE_LIMIT,
  GATT_DESCRIPTOR_LIMIT,
  gattCharacteristicText,
  gattPropertyFlags,
  type GattTargetStatus,
}

/**
 * UI projection of one discovered topology.
 *
 * Every `key` below is derived from the position in the discovery snapshot, not from a native
 * handle. Only a bounded number of characteristic capabilities are retained, because a capability
 * keeps native state alive; `omitted` states how many the screen cannot address.
 */
export interface GattCharacteristicEntry {
  key: string
  uuid: string
  properties: BlengCharacteristicProperties
  descriptors: string[]
  /**
   * Descriptor capabilities, bounded. A descriptor is the only way to read or write an
   * attribute the characteristic's value API does not address — notably the CCCD, whose value
   * is the peer's own answer about whether a subscription is enabled.
   */
  descriptorCapabilities: BlengGattDescriptor[]
  capability: BlengGattCharacteristic
}

export interface GattServiceEntry {
  key: string
  uuid: string
  kind: BlengServiceKind
  characteristicCount: number
  characteristics: GattCharacteristicEntry[]
}

export interface GattProjection {
  services: GattServiceEntry[]
  characteristics: number
  omitted: number
  /**
   * Flat, bounded list the screen may address; a subset of what discovery returned, in discovery
   * order.
   */
  addressable: GattCharacteristicEntry[]
}

export function projectGatt(
  session: BlengGattSession,
  limit: number = GATT_ADDRESSABLE_LIMIT,
): GattProjection {
  const discovered = session.services().map(service => ({
    service,
    characteristics: service.characteristics(),
  }))
  const { retained, characteristics, omitted, addressable } =
    retainGattCharacteristicsRoundRobin(
      discovered,
      limit,
      (serviceIndex, index, capability) => {
        const descriptors = capability.descriptors().slice(0, GATT_DESCRIPTOR_LIMIT)
        return {
          key: `${serviceIndex}.${index}`,
          uuid: capability.uuid(),
          properties: capability.properties(),
          descriptorCapabilities: descriptors,
          descriptors: descriptors.map(descriptor => descriptor.uuid()),
          capability,
        }
      },
    )
  return {
    services: discovered.map((entry, serviceIndex) => ({
      key: String(serviceIndex),
      uuid: entry.service.uuid(),
      kind: entry.service.kind(),
      characteristicCount: entry.characteristics.length,
      characteristics: retained[serviceIndex]!,
    })),
    characteristics,
    omitted,
    addressable,
  }
}

export function resolveGattTarget(
  gatt: GattProjection | undefined,
  declared: string,
): { status: GattTargetStatus; entry?: GattCharacteristicEntry; matches: number } {
  return resolveDeclaredGattTarget(gatt?.addressable, declared)
}
