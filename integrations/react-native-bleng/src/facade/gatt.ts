import type { BlengEndReason } from '../../specs/BlengEnd'
import type { BlengReceipt } from '../../specs/BlengFailure'
import type {
  BlengBond,
  BlengBondProgressResult,
  BlengBondResult,
  BlengGattCacheRefresh,
  BlengPriority,
} from '../../specs/BlengConnection'
import type {
  BlengCharacteristicProperties,
  BlengDescriptorRead,
  BlengDescriptorReadResult,
  BlengDescriptorReadSubmission,
  BlengDescriptorWrite,
  BlengDescriptorWriteSubmission,
  BlengGattCharacteristic,
  BlengGattDescriptor,
  BlengGattDiscovery,
  BlengGattDiscoveryResult,
  BlengGattService,
  BlengGattSession,
  BlengMtu,
  BlengMtuResult,
  BlengRead,
  BlengReadResult,
  BlengReadSubmission,
  BlengRssi,
  BlengRssiResult,
  BlengServiceKind,
  BlengWrite,
  BlengWriteSubmission,
  BlengWriteType,
} from '../../specs/BlengGatt'
import type {
  BlengNotificationMode,
  BlengNotificationModeRequest,
  BlengSubscription,
  BlengSubscriptionDisable,
  BlengSubscriptionDisableSubmission,
  BlengSubscriptionNext,
  BlengSubscriptionResult,
  BlengSubscriptionSubmission,
} from '../../specs/BlengSubscription'
import {
  BondState,
  NotificationMode,
  NotificationModeRequest,
  WriteType,
} from '../generated/bleng_core'
import type { CharacteristicProperties } from '../generated/bleng_core'
import {
  ForeignBondProgress_Tags,
  ForeignNotificationEndReason,
} from '../generated/bleng_ffi'
import type {
  CentralBondLike,
  CentralConnectionPriorityLike,
  CentralDescriptorReadLike,
  CentralDescriptorWriteLike,
  CentralGattDiscoveryLike,
  CentralGattSessionLike,
  CentralMtuLike,
  CentralNotificationDisableLike,
  CentralNotificationsLike,
  CentralReadLike,
  CentralRefreshGattCacheLike,
  CentralRssiLike,
  CentralWriteLike,
  ForeignBondProgress,
  ForeignGattCharacteristic,
  ForeignGattDescriptor,
  ForeignGattService,
  ForeignNotificationBatch,
} from '../generated/bleng_ffi'
import { copyByteArray, copyUint8Array } from './bytes'
import { bridgeFailure, toCancelReceipt, toFfiFailure, validateTimeoutMs } from './errors'
import { FacadeObject } from './facadeObject'

/**
 * GATT, link-facts, bonding, and notifications facade over the slimmed `Central*` proxies.
 *
 * Services, characteristics, and descriptors travel across FFI as plain value records returned by
 * `CentralGattSession.services()`, while all GATT I/O dispatches directly onto `CentralGattSession`.
 */

const GATT_BRIDGE_MESSAGE = 'Native GATT bridge failed.'

function writeTypeOf(value: BlengWriteType): WriteType {
  switch (value) {
    case 'withResponse':
      return WriteType.WithResponse
    case 'withoutResponse':
      return WriteType.WithoutResponse
  }
}

function notificationModeRequestOf(value: BlengNotificationModeRequest): NotificationModeRequest {
  switch (value) {
    case 'platformDefault':
      return NotificationModeRequest.PlatformDefault
    case 'requireNotification':
      return NotificationModeRequest.RequireNotification
    case 'requireIndication':
      return NotificationModeRequest.RequireIndication
  }
}

/** The session capability plus the generator's owner-scoped identity check. */
export interface FacadeGattSession extends BlengGattSession {
  sameSession(other: FacadeGattSession): boolean
}

export function wrapGattSession(
  session: CentralGattSessionLike,
  isOwnerAvailable: () => boolean = () => true,
): FacadeGattSession {
  return new CentralGattSessionFacade(session, isOwnerAvailable)
}

export function wrapGattDiscovery(
  discovery: CentralGattDiscoveryLike,
  isOwnerAvailable: () => boolean = () => true,
): BlengGattDiscovery {
  return new CentralGattDiscoveryFacade(discovery, isOwnerAvailable)
}

export function wrapRssi(rssi: CentralRssiLike): BlengRssi {
  return new CentralRssiFacade(rssi)
}

export function wrapMtu(mtu: CentralMtuLike): BlengMtu {
  return new CentralMtuFacade(mtu)
}

export function wrapPriority(priority: CentralConnectionPriorityLike): BlengPriority {
  return new CentralPriorityFacade(priority)
}

export function wrapGattCacheRefresh(refresh: CentralRefreshGattCacheLike): BlengGattCacheRefresh {
  return new CentralGattCacheRefreshFacade(refresh)
}

export function wrapBond(bond: CentralBondLike): BlengBond {
  return new CentralBondFacade(bond)
}

class CentralGattSessionFacade extends FacadeObject implements FacadeGattSession {
  readonly name = 'BlengGattSession'

  constructor(
    private readonly session: CentralGattSessionLike,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {
    super()
  }

  services(): BlengGattService[] {
    try {
      return this.session
        .services()
        .map((service) => new GattServiceFacade(this.session, service, this.isOwnerAvailable))
    } catch {
      return []
    }
  }

  sameSession(other: FacadeGattSession): boolean {
    return (
      other instanceof CentralGattSessionFacade
      && this.session.sameSession(other.session)
    )
  }
}

class GattServiceFacade extends FacadeObject implements BlengGattService {
  readonly name = 'BlengGattService'

  constructor(
    private readonly session: CentralGattSessionLike,
    private readonly service: ForeignGattService,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {
    super()
  }

  uuid(): string {
    return this.service.uuid.value
  }

  kind(): BlengServiceKind {
    return this.service.primary ? 'primary' : 'secondary'
  }

  characteristics(): BlengGattCharacteristic[] {
    return this.service.characteristics.map(
      (characteristic) =>
        new GattCharacteristicFacade(this.session, characteristic, this.isOwnerAvailable),
    )
  }
}

class GattCharacteristicFacade extends FacadeObject implements BlengGattCharacteristic {
  readonly name = 'BlengGattCharacteristic'

  constructor(
    private readonly session: CentralGattSessionLike,
    private readonly characteristic: ForeignGattCharacteristic,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {
    super()
  }

  uuid(): string {
    return this.characteristic.uuid.value
  }

  properties(): BlengCharacteristicProperties {
    return toProperties(this.characteristic.properties)
  }

  descriptors(): BlengGattDescriptor[] {
    return this.characteristic.descriptors.map(
      (descriptor) => new GattDescriptorFacade(this.session, this.characteristic.id, descriptor),
    )
  }

  beginRead(): BlengReadSubmission {
    try {
      return { read: new CentralReadFacade(this.session.beginReadCharacteristic(this.characteristic.id)) }
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  beginWrite(value: Uint8Array, writeType: BlengWriteType): BlengWriteSubmission {
    try {
      return {
        write: new CentralWriteFacade(
          this.session.beginWriteCharacteristic(
            this.characteristic.id,
            copyByteArray(value),
            writeTypeOf(writeType),
          ),
        ),
      }
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  beginSubscription(mode: BlengNotificationModeRequest): BlengSubscriptionSubmission {
    try {
      return {
        notifications: new CentralSubscriptionFacade(
          this.session.beginEnableNotifications(
            this.characteristic.id,
            notificationModeRequestOf(mode),
          ),
          this.isOwnerAvailable,
        ),
      }
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }
}

class GattDescriptorFacade extends FacadeObject implements BlengGattDescriptor {
  readonly name = 'BlengGattDescriptor'

  constructor(
    private readonly session: CentralGattSessionLike,
    private readonly characteristicId: bigint,
    private readonly descriptor: ForeignGattDescriptor,
  ) {
    super()
  }

  uuid(): string {
    return this.descriptor.uuid.value
  }

  beginRead(): BlengDescriptorReadSubmission {
    try {
      return {
        read: new CentralDescriptorReadFacade(
          this.session.beginReadDescriptor(this.characteristicId, this.descriptor.id),
        ),
      }
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  beginWrite(value: Uint8Array): BlengDescriptorWriteSubmission {
    try {
      return {
        write: new CentralDescriptorWriteFacade(
          this.session.beginWriteDescriptor(
            this.characteristicId,
            this.descriptor.id,
            copyByteArray(value),
          ),
        ),
      }
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }
}

class CentralGattDiscoveryFacade extends FacadeObject implements BlengGattDiscovery {
  readonly name = 'BlengGattDiscovery'

  constructor(
    private readonly discovery: CentralGattDiscoveryLike,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengGattDiscoveryResult> {
    try {
      const session = await this.discovery.wait(timeoutMs)
      return { session: wrapGattSession(session, this.isOwnerAvailable) }
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.discovery.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }
}

class CentralReadFacade extends FacadeObject implements BlengRead {
  readonly name = 'BlengRead'

  constructor(private readonly read: CentralReadLike) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengReadResult> {
    try {
      return { value: copyUint8Array(await this.read.wait(timeoutMs)) }
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.read.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }
}

class CentralWriteFacade extends FacadeObject implements BlengWrite {
  readonly name = 'BlengWrite'

  constructor(private readonly write: CentralWriteLike) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengReceipt> {
    try {
      await this.write.wait(timeoutMs)
      return {}
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.write.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }
}

class CentralDescriptorReadFacade extends FacadeObject implements BlengDescriptorRead {
  readonly name = 'BlengDescriptorRead'

  constructor(private readonly read: CentralDescriptorReadLike) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengDescriptorReadResult> {
    try {
      return { value: copyUint8Array(await this.read.wait(timeoutMs)) }
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.read.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }
}

class CentralDescriptorWriteFacade extends FacadeObject implements BlengDescriptorWrite {
  readonly name = 'BlengDescriptorWrite'

  constructor(private readonly write: CentralDescriptorWriteLike) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengReceipt> {
    try {
      await this.write.wait(timeoutMs)
      return {}
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.write.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }
}

class CentralRssiFacade extends FacadeObject implements BlengRssi {
  readonly name = 'BlengRssi'

  constructor(private readonly rssi: CentralRssiLike) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengRssiResult> {
    try {
      return { rssi: await this.rssi.wait(timeoutMs) }
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.rssi.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }
}

class CentralMtuFacade extends FacadeObject implements BlengMtu {
  readonly name = 'BlengMtu'

  constructor(private readonly mtu: CentralMtuLike) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengMtuResult> {
    try {
      const info = await this.mtu.wait(timeoutMs)
      return {
        info: {
          mtu: info.mtu,
          maximumWriteWithResponse: info.maximumWriteWithResponse,
          maximumWriteWithoutResponse: info.maximumWriteWithoutResponse,
        },
      }
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.mtu.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }
}

class CentralPriorityFacade extends FacadeObject implements BlengPriority {
  readonly name = 'BlengPriority'

  constructor(private readonly priority: CentralConnectionPriorityLike) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengReceipt> {
    try {
      await this.priority.wait(timeoutMs)
      return {}
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.priority.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }
}

class CentralGattCacheRefreshFacade extends FacadeObject implements BlengGattCacheRefresh {
  readonly name = 'BlengGattCacheRefresh'

  constructor(private readonly refresh: CentralRefreshGattCacheLike) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengReceipt> {
    try {
      await this.refresh.wait(timeoutMs)
      return {}
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.refresh.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }
}

class CentralBondFacade extends FacadeObject implements BlengBond {
  readonly name = 'BlengBond'

  constructor(private readonly bond: CentralBondLike) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengBondResult> {
    try {
      return { state: bondStateOf(await this.bond.wait(timeoutMs)) }
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.bond.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  async nextState(timeoutMs: number): Promise<BlengBondProgressResult> {
    try {
      return toBondProgress(await this.bond.nextState(timeoutMs))
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }
}

const NOTIFICATION_BATCH = 64

class CentralSubscriptionFacade extends FacadeObject implements BlengSubscription {
  readonly name = 'BlengSubscription'

  /** Items already pulled from native but not yet handed to the caller, in order. */
  private buffered: BlengSubscriptionNext[] = []
  private detached = false
  private generation = 0

  constructor(
    private readonly notifications: CentralNotificationsLike,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {
    super()
  }

  async waitUntilEnabled(timeoutMs: number): Promise<BlengSubscriptionResult> {
    try {
      const actualMode = await this.notifications.wait(timeoutMs)
      return actualMode === undefined ? {} : { mode: notificationModeOf(actualMode) }
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.notifications.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  async nextEvent(timeoutMs: number): Promise<BlengSubscriptionNext> {
    const invalidTimeout = validateTimeoutMs(timeoutMs)
    if (invalidTimeout !== undefined) {
      return { failure: invalidTimeout }
    }
    if (this.detached) {
      return {
        failure: {
          domain: 'delivery',
          code: 'delivery.detached',
          message: 'notification observation was detached',
        },
      }
    }
    if (!this.isOwnerAvailable()) {
      this.buffered = []
      return { ended: { reason: 'ownerClosed' } }
    }
    const ready = this.buffered.shift()
    if (ready !== undefined) {
      return ready
    }
    const generation = this.generation
    try {
      const items = toSubscriptionBatch(
        await this.notifications.nextObservations(NOTIFICATION_BATCH, timeoutMs),
      )
      if (this.detached || this.generation !== generation) {
        return {
          failure: {
            domain: 'delivery',
            code: 'delivery.detached',
            message: 'notification observation was detached',
          },
        }
      }
      if (!this.isOwnerAvailable()) {
        this.buffered = []
        return { ended: { reason: 'ownerClosed' } }
      }
      const first = items.shift() as BlengSubscriptionNext
      this.buffered.push(...items)
      return first
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  beginDisable(): BlengSubscriptionDisableSubmission {
    try {
      return { disable: new CentralSubscriptionDisableFacade(this.notifications.beginDisable()) }
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  detach(): void {
    this.detached = true
    this.generation += 1
    this.buffered = []
    try {
      this.notifications.detach()
    } catch {
      // Detach is observation-only; there is no native teardown to report.
    }
  }

  override dispose(): void {
    this.detach()
  }
}

class CentralSubscriptionDisableFacade extends FacadeObject implements BlengSubscriptionDisable {
  readonly name = 'BlengSubscriptionDisable'

  constructor(private readonly disable: CentralNotificationDisableLike) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengReceipt> {
    try {
      await this.disable.wait(timeoutMs)
      return {}
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.disable.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, GATT_BRIDGE_MESSAGE) }
    }
  }
}

function toBondProgress(value: ForeignBondProgress): BlengBondProgressResult {
  switch (value.tag) {
    case ForeignBondProgress_Tags.State:
      return {
        state: bondStateOf(value.inner.state),
        ended: value.inner.ended,
      }
    case ForeignBondProgress_Tags.Ended:
      return { ended: true }
    default:
      return { failure: bridgeFailure('delivery', GATT_BRIDGE_MESSAGE) }
  }
}

function toSubscriptionBatch(value: ForeignNotificationBatch): BlengSubscriptionNext[] {
  const items: BlengSubscriptionNext[] = value.values.map((bytes) => ({
    value: copyUint8Array(bytes),
  }))
  if (value.ended !== undefined) {
    items.push({ ended: { reason: notificationEndReasonOf(value.ended) } })
  }
  return items.length > 0 ? items : [{ failure: bridgeFailure('delivery', GATT_BRIDGE_MESSAGE) }]
}

function toProperties(value: CharacteristicProperties): BlengCharacteristicProperties {
  return {
    readable: value.readable,
    writableWithResponse: value.writableWithResponse,
    writableWithoutResponse: value.writableWithoutResponse,
    notifiable: value.notifiable,
    indicatable: value.indicatable,
  }
}

function bondStateOf(value: BondState): 'none' | 'bonding' | 'bonded' {
  switch (value) {
    case BondState.None:
      return 'none'
    case BondState.Bonding:
      return 'bonding'
    case BondState.Bonded:
      return 'bonded'
    default:
      return 'none'
  }
}

function notificationModeOf(value: NotificationMode): BlengNotificationMode {
  return value === NotificationMode.Indication ? 'indication' : 'notification'
}

function notificationEndReasonOf(value: ForeignNotificationEndReason): BlengEndReason {
  switch (value) {
    case ForeignNotificationEndReason.Disabled:
      return 'requested'
    case ForeignNotificationEndReason.ConnectionClosed:
      return 'connectionClosed'
    case ForeignNotificationEndReason.OwnerClosed:
      return 'ownerClosed'
    case ForeignNotificationEndReason.Overflow:
      return 'overflowed'
    case ForeignNotificationEndReason.GattInvalidated:
      return 'gattInvalidated'
    default:
      return 'ownerClosed'
  }
}
