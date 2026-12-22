import type { BlengOperation } from './BlengOperation'
import type { BlengNotificationModeRequest, BlengSubscription } from './BlengSubscription'

export type BlengWriteType = 'withResponse' | 'withoutResponse'

/** Platform-reported properties, exactly as Rust returned them. */
export interface BlengCharacteristicProperties {
  readable: boolean
  writableWithResponse: boolean
  writableWithoutResponse: boolean
  notifiable: boolean
  indicatable: boolean
}

/**
 * An addressable descriptor. It belongs to exactly one discovered characteristic, so a later
 * discovery yields new descriptor capabilities instead of re-pointing the old ones.
 *
 * Descriptor writes always expect an ATT response; there is no write type.
 */
export interface BlengGattDescriptor {
  readonly uuid: string
  beginRead(): BlengOperation<Uint8Array>
  beginWrite(value: Uint8Array): BlengOperation<void>
}

/**
 * One discovered topology. Every attribute below belongs to exactly this session: a later
 * discovery yields a new session instead of re-pointing the old capabilities.
 */
export interface BlengGattSession {
  readonly services: BlengGattService[]
  /** Whether `other` refers to the same native GATT discovery generation. */
  sameSession(other: BlengGattSession): boolean
  /**
   * Waits up to `timeoutMs` (default 10 000 ms) for this GATT generation to become invalid.
   * Once invalidated, subsequent waits resolve immediately, even if the link is still connected.
   * A timeout rejects with `BlengOperationError` (`bleng.timeout`) and permits another wait.
   * Discover a fresh session and explicitly subscribe again to resume notifications.
   */
  awaitInvalidated(timeoutMs?: number): Promise<void>
}

/**
 * Service kind. Both platform contracts answer this for every discovered service
 * (CoreBluetooth's `isPrimary`, Android's `SERVICE_TYPE_PRIMARY`/`SERVICE_TYPE_SECONDARY`), so
 * there is no third "unknown" state to branch on.
 */
export type BlengServiceKind = 'primary' | 'secondary'

export interface BlengGattService {
  readonly uuid: string
  readonly kind: BlengServiceKind
  readonly characteristics: BlengGattCharacteristic[]
}

/** An addressable characteristic; reads, writes, and subscriptions are its controls. */
export interface BlengGattCharacteristic {
  readonly uuid: string
  readonly properties: BlengCharacteristicProperties
  readonly descriptors: BlengGattDescriptor[]
  /**
   * Only Android API 33+ allows an explicit read while notifications on this characteristic
   * are stably enabled. During enable or disable, all platforms reject reads and serialize writes.
   */
  beginRead(): BlengOperation<Uint8Array>
  beginWrite(value: Uint8Array, writeType: BlengWriteType): BlengOperation<void>
  /** One bounded enable; its value stream is a separate bounded lane. */
  beginSubscription(mode?: BlengNotificationModeRequest): BlengSubscription
}

export interface BlengMtuInfo {
  /** Absent when the platform does not expose the negotiated MTU (CoreBluetooth does not). */
  mtu?: number
  maximumWriteWithResponse?: number
  maximumWriteWithoutResponse?: number
}

/** Active BLE physical layer reported by the platform. */
export type BlengBlePhy = 'le1m' | 'le2m' | 'leCoded'

/** Preferred LE Coded PHY coding scheme when `leCoded` is requested. */
export type BlengCodedPhyOption = 'noPreferred' | 's2' | 's8'

/** Bitmask of preferred BLE PHYs for one direction (at least one flag must be true). */
export interface BlengPhyMask {
  le1m: boolean
  le2m: boolean
  leCoded: boolean
}

/** Preferred TX/RX PHYs and optional LE Coded scheme for connection PHY negotiation. */
export interface BlengPhyPreference {
  tx: BlengPhyMask
  rx: BlengPhyMask
  codedOption: BlengCodedPhyOption
}

/** Active TX/RX PHYs reported by the platform for a live connection. */
export interface BlengPhyInfo {
  txPhy: BlengBlePhy
  rxPhy: BlengBlePhy
}
