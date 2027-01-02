import type { GattView } from "@blengine/tauri/commands";
import type { CharacteristicProperties } from "@blengine/bleng-core";
import {
  GATT_ADDRESSABLE_LIMIT,
  GATT_DESCRIPTOR_LIMIT,
  gattCharacteristicText,
  gattPropertyFlags,
  resolveDeclaredGattTarget,
  retainGattCharacteristicsRoundRobin,
  type GattTargetStatus,
} from "@blengine/scene-contract";

export {
  GATT_ADDRESSABLE_LIMIT,
  GATT_DESCRIPTOR_LIMIT,
  gattCharacteristicText,
  gattPropertyFlags,
  type GattTargetStatus,
};

export interface TauriDescriptorEntry {
  id: string;
  uuid: string;
}

export interface TauriGattCharacteristicEntry {
  key: string;
  connection: string;
  session: string;
  id: string;
  uuid: string;
  properties: CharacteristicProperties;
  descriptors: string[];
  descriptorEntries: TauriDescriptorEntry[];
}

export interface TauriGattServiceEntry {
  key: string;
  uuid: string;
  primary: boolean;
  characteristicCount: number;
  characteristics: TauriGattCharacteristicEntry[];
}

export interface TauriGattProjection {
  session: string;
  services: TauriGattServiceEntry[];
  characteristics: number;
  omitted: number;
  addressable: TauriGattCharacteristicEntry[];
}

export function projectTauriGatt(
  connection: string,
  view: GattView,
  limit: number = GATT_ADDRESSABLE_LIMIT,
): TauriGattProjection {
  const discovered = view.services.map((service) => ({
    service,
    characteristics: service.characteristics,
  }));
  const { retained, characteristics, omitted, addressable } =
    retainGattCharacteristicsRoundRobin(
      discovered,
      limit,
      (serviceIndex, index, characteristic) => {
        const descriptorEntries = characteristic.descriptors
          .slice(0, GATT_DESCRIPTOR_LIMIT)
          .map((descriptor) => ({ id: descriptor.id, uuid: descriptor.uuid }));
        return {
          key: `${serviceIndex}.${index}`,
          connection,
          session: view.session,
          id: characteristic.id,
          uuid: characteristic.uuid,
          properties: characteristic.properties,
          descriptorEntries,
          descriptors: descriptorEntries.map((descriptor) => descriptor.uuid),
        };
      },
    );
  return {
    session: view.session,
    services: discovered.map((entry, serviceIndex) => ({
      key: String(serviceIndex),
      uuid: entry.service.uuid,
      primary: entry.service.primary,
      characteristicCount: entry.characteristics.length,
      characteristics: retained[serviceIndex]!,
    })),
    characteristics,
    omitted,
    addressable,
  };
}

export function resolveTauriGattTarget(
  gatt: TauriGattProjection | undefined,
  declared: string,
): {
  status: GattTargetStatus;
  entry?: TauriGattCharacteristicEntry | undefined;
  matches: number;
} {
  return resolveDeclaredGattTarget(gatt?.addressable, declared);
}
