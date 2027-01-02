import type { BlengBond, BlengBondProgress, BlengBondState } from '../types/BlengConnection'
import type { BlengEndReason } from '../types/BlengEnd'
import type { BlengCancelOutcome } from '../types/BlengFailure'
import type {
  BlengBlePhy,
  BlengCharacteristicProperties,
  BlengCodedPhyOption,
  BlengGattCharacteristic,
  BlengGattDescriptor,
  BlengGattService,
  BlengGattSession,
  BlengMtuInfo,
  BlengPhyInfo,
  BlengPhyPreference,
  BlengServiceKind,
  BlengWriteType,
} from '../types/BlengGatt'
import type { BlengEventsOptions, BlengOperation } from '../types/BlengOperation'
import type {
  BlengNotificationMode,
  BlengNotificationModeRequest,
  BlengSubscription,
  BlengSubscriptionEvent,
} from '../types/BlengSubscription'
import {
  BlePhy,
  BondState,
  CodedPhyOption,
  NotificationMode,
  NotificationModeRequest,
  WriteType,
} from '../generated/bleng_core'
import type { CharacteristicProperties, PhyPreference } from '../generated/bleng_core'
import {
  ForeignBondProgress_Tags,
  ForeignNotificationEndReason,
} from '../generated/bleng_ffi'
import type {
  CentralBondLike,
  CentralConnectionPriorityLike,
  CentralGattDiscoveryLike,
  CentralGattSessionLike,
  CentralMtuLike,
  CentralNotificationsLike,
  CentralPhyLike,
  CentralRefreshGattCacheLike,
  CentralRssiLike,
  ForeignBondProgress,
  ForeignGattCharacteristic,
  ForeignGattDescriptor,
  ForeignGattService,
  ForeignNotificationBatch,
} from '../generated/bleng_ffi'
import { BlengOperationError } from '../operation'
import { attachSymbolDispose } from '../shared-js'
import { copyUint8Array, requireWriteBytes } from './bytes'
import {
  bridgeFailure,
  resolveTimeoutMs,
  toCancelOutcome,
  toFfiFailure,
} from './errors'
import { BatchedPullCursor } from './events'
import { wrapOperation } from './operation'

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
    default:
      throw new BlengOperationError({
        domain: 'input',
        code: 'invalid_write_type',
        message: `invalid write type: ${String(value)}`,
      })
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
    default:
      throw new BlengOperationError({
        domain: 'input',
        code: 'invalid_notification_mode',
        message: `invalid notification mode: ${String(value)}`,
      })
  }
}

export function wrapGattSession(
  session: CentralGattSessionLike,
  isOwnerAvailable: () => boolean = () => true,
): BlengGattSession {
  return new CentralGattSessionFacade(session, isOwnerAvailable)
}

export function wrapGattDiscovery(
  discovery: CentralGattDiscoveryLike,
  isOwnerAvailable: () => boolean = () => true,
): BlengOperation<BlengGattSession> {
  return wrapOperation(discovery, GATT_BRIDGE_MESSAGE, (session) =>
    wrapGattSession(session, isOwnerAvailable),
  )
}

export function wrapRssi(rssi: CentralRssiLike): BlengOperation<number> {
  return wrapOperation(rssi, GATT_BRIDGE_MESSAGE)
}

export function wrapMtu(mtu: CentralMtuLike): BlengOperation<BlengMtuInfo> {
  return wrapOperation(mtu, GATT_BRIDGE_MESSAGE, (info) => ({
    mtu: info.mtu,
    maximumWriteWithResponse: info.maximumWriteWithResponse,
    maximumWriteWithoutResponse: info.maximumWriteWithoutResponse,
  }))
}

function toBlePhy(value: BlePhy): BlengBlePhy {
  switch (value) {
    case BlePhy.Le1m:
      return 'le1m'
    case BlePhy.Le2m:
      return 'le2m'
    case BlePhy.LeCoded:
      return 'leCoded'
  }
}

function codedPhyOptionOf(value: BlengCodedPhyOption): CodedPhyOption {
  switch (value) {
    case 'noPreferred':
      return CodedPhyOption.NoPreferred
    case 's2':
      return CodedPhyOption.S2
    case 's8':
      return CodedPhyOption.S8
    default:
      throw new BlengOperationError({
        domain: 'input',
        code: 'invalid_phy',
        message: `invalid codedOption: ${String(value)}`,
      })
  }
}

export function phyPreferenceOf(preference: BlengPhyPreference): PhyPreference {
  return {
    tx: {
      le1m: preference.tx.le1m,
      le2m: preference.tx.le2m,
      leCoded: preference.tx.leCoded,
    },
    rx: {
      le1m: preference.rx.le1m,
      le2m: preference.rx.le2m,
      leCoded: preference.rx.leCoded,
    },
    codedOption: codedPhyOptionOf(preference.codedOption),
  }
}

export function wrapPhy(phy: CentralPhyLike): BlengOperation<BlengPhyInfo> {
  return wrapOperation(phy, GATT_BRIDGE_MESSAGE, (info) => ({
    txPhy: toBlePhy(info.txPhy),
    rxPhy: toBlePhy(info.rxPhy),
  }))
}

export function wrapPriority(priority: CentralConnectionPriorityLike): BlengOperation<void> {
  return wrapOperation(priority, GATT_BRIDGE_MESSAGE, () => undefined)
}

export function wrapGattCacheRefresh(
  refresh: CentralRefreshGattCacheLike,
): BlengOperation<void> {
  return wrapOperation(refresh, GATT_BRIDGE_MESSAGE, () => undefined)
}

export function wrapBond(bond: CentralBondLike): BlengBond {
  return new CentralBondFacade(bond)
}

class CentralGattSessionFacade implements BlengGattSession {
  private cachedServices: BlengGattService[] | undefined

  constructor(
    private readonly session: CentralGattSessionLike,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {}

  get services(): BlengGattService[] {
    if (this.cachedServices !== undefined) {
      return this.cachedServices
    }
    try {
      const list = Object.freeze(
        this.session
          .services()
          .map<BlengGattService>(
            (service) => new GattServiceFacade(this.session, service, this.isOwnerAvailable),
          ),
      ) as BlengGattService[]
      this.cachedServices = list
      return list
    } catch {
      return []
    }
  }

  sameSession(other: BlengGattSession): boolean {
    if (other instanceof CentralGattSessionFacade) {
      try {
        return this.session.sameSession(other.session)
      } catch {
        return false
      }
    }
    return other === this
  }

  async awaitInvalidated(timeoutMs?: number): Promise<void> {
    const budget = resolveTimeoutMs(timeoutMs)
    try {
      await this.session.awaitInvalidated(budget)
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, GATT_BRIDGE_MESSAGE))
    }
  }
}

class GattServiceFacade implements BlengGattService {
  constructor(
    private readonly session: CentralGattSessionLike,
    private readonly service: ForeignGattService,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {}

  get uuid(): string {
    return this.service.uuid.value
  }

  get kind(): BlengServiceKind {
    return this.service.primary ? 'primary' : 'secondary'
  }

  get characteristics(): BlengGattCharacteristic[] {
    return this.service.characteristics.map(
      (characteristic) =>
        new GattCharacteristicFacade(this.session, characteristic, this.isOwnerAvailable),
    )
  }
}

class GattCharacteristicFacade implements BlengGattCharacteristic {
  constructor(
    private readonly session: CentralGattSessionLike,
    private readonly characteristic: ForeignGattCharacteristic,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {}

  get uuid(): string {
    return this.characteristic.uuid.value
  }

  get properties(): BlengCharacteristicProperties {
    return toProperties(this.characteristic.properties)
  }

  get descriptors(): BlengGattDescriptor[] {
    return this.characteristic.descriptors.map(
      (descriptor) => new GattDescriptorFacade(this.session, this.characteristic.id, descriptor),
    )
  }

  beginRead(): BlengOperation<Uint8Array> {
    try {
      return wrapOperation(
        this.session.beginReadCharacteristic(this.characteristic.id),
        GATT_BRIDGE_MESSAGE,
        copyUint8Array,
      )
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, GATT_BRIDGE_MESSAGE))
    }
  }

  beginWrite(value: Uint8Array, writeType: BlengWriteType): BlengOperation<void> {
    const bytes = requireWriteBytes(value)
    const mappedType = writeTypeOf(writeType)
    try {
      return wrapOperation(
        this.session.beginWriteCharacteristic(this.characteristic.id, bytes, mappedType),
        GATT_BRIDGE_MESSAGE,
        () => undefined,
      )
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, GATT_BRIDGE_MESSAGE))
    }
  }

  beginSubscription(mode: BlengNotificationModeRequest = 'platformDefault'): BlengSubscription {
    const mappedMode = notificationModeRequestOf(mode)
    try {
      return new CentralSubscriptionFacade(
        this.session.beginEnableNotifications(this.characteristic.id, mappedMode),
        this.isOwnerAvailable,
      )
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, GATT_BRIDGE_MESSAGE))
    }
  }
}

class GattDescriptorFacade implements BlengGattDescriptor {
  constructor(
    private readonly session: CentralGattSessionLike,
    private readonly characteristicId: bigint,
    private readonly descriptor: ForeignGattDescriptor,
  ) {}

  get uuid(): string {
    return this.descriptor.uuid.value
  }

  beginRead(): BlengOperation<Uint8Array> {
    try {
      return wrapOperation(
        this.session.beginReadDescriptor(this.characteristicId, this.descriptor.id),
        GATT_BRIDGE_MESSAGE,
        copyUint8Array,
      )
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, GATT_BRIDGE_MESSAGE))
    }
  }

  beginWrite(value: Uint8Array): BlengOperation<void> {
    const bytes = requireWriteBytes(value)
    try {
      return wrapOperation(
        this.session.beginWriteDescriptor(
          this.characteristicId,
          this.descriptor.id,
          bytes,
        ),
        GATT_BRIDGE_MESSAGE,
        () => undefined,
      )
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, GATT_BRIDGE_MESSAGE))
    }
  }
}

class CentralBondFacade implements BlengBond {
  constructor(private readonly bond: CentralBondLike) {}

  async wait(timeoutMs?: number): Promise<BlengBondState> {
    const budget = resolveTimeoutMs(timeoutMs)
    try {
      return bondStateOf(await this.bond.wait(budget))
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, GATT_BRIDGE_MESSAGE))
    }
  }

  async cancel(): Promise<BlengCancelOutcome> {
    try {
      return toCancelOutcome(await this.bond.cancel())
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, GATT_BRIDGE_MESSAGE))
    }
  }

  async nextState(timeoutMs?: number): Promise<BlengBondProgress> {
    const budget = resolveTimeoutMs(timeoutMs)
    try {
      return toBondProgress(await this.bond.nextState(budget))
    } catch (error) {
      if (error instanceof BlengOperationError) {
        throw error
      }
      throw new BlengOperationError(toFfiFailure(error, GATT_BRIDGE_MESSAGE))
    }
  }
}

const NOTIFICATION_BATCH = 64

class CentralSubscriptionFacade implements BlengSubscription {
  private readonly cursor: BatchedPullCursor<ForeignNotificationBatch, BlengSubscriptionEvent>

  constructor(
    private readonly notifications: CentralNotificationsLike,
    isOwnerAvailable: () => boolean = () => true,
  ) {
    this.cursor = new BatchedPullCursor<ForeignNotificationBatch, BlengSubscriptionEvent>({
      detachedMessage: 'notification observation was detached',
      busyMessage: 'another notification pull is pending',
      bridgeMessage: GATT_BRIDGE_MESSAGE,
      isOwnerAvailable,
      ownerClosedEvent: () => ({ kind: 'ended', ended: { reason: 'ownerClosed' } }),
      pullRawBatch: (timeoutMs) =>
        this.notifications.nextObservations(NOTIFICATION_BATCH, timeoutMs),
      decodeBatch: toSubscriptionBatch,
      detachNative: () => this.notifications.detach(),
    })
  }

  async waitUntilEnabled(timeoutMs?: number): Promise<BlengNotificationMode | undefined> {
    const budget = resolveTimeoutMs(timeoutMs)
    try {
      const actualMode = await this.notifications.wait(budget)
      return actualMode === undefined ? undefined : notificationModeOf(actualMode)
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, GATT_BRIDGE_MESSAGE))
    }
  }

  async cancelEnable(): Promise<BlengCancelOutcome> {
    try {
      return toCancelOutcome(await this.notifications.cancel())
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, GATT_BRIDGE_MESSAGE))
    }
  }

  nextEvent(timeoutMs?: number): Promise<BlengSubscriptionEvent> {
    return this.cursor.nextEvent(timeoutMs)
  }

  events(options?: BlengEventsOptions): AsyncIterable<BlengSubscriptionEvent> {
    return this.cursor.events(options)
  }

  beginDisable(): BlengOperation<void> {
    try {
      return wrapOperation(
        this.notifications.beginDisable(),
        GATT_BRIDGE_MESSAGE,
        () => undefined,
      )
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, GATT_BRIDGE_MESSAGE))
    }
  }

  detach(): void {
    this.cursor.detach()
  }
}

interface CentralSubscriptionFacade {
  [Symbol.dispose](): void
}
attachSymbolDispose(CentralSubscriptionFacade.prototype, 'sync', 'detach')

function toBondProgress(value: ForeignBondProgress): BlengBondProgress {
  switch (value.tag) {
    case ForeignBondProgress_Tags.State:
      return {
        kind: 'state',
        state: bondStateOf(value.inner.state),
        ended: value.inner.ended,
      }
    case ForeignBondProgress_Tags.Ended:
      return { kind: 'ended' }
    default:
      throw new BlengOperationError(bridgeFailure('delivery', GATT_BRIDGE_MESSAGE))
  }
}

function toSubscriptionBatch(value: ForeignNotificationBatch): BlengSubscriptionEvent[] {
  const items: BlengSubscriptionEvent[] = value.values.map((bytes) => ({
    kind: 'value',
    value: copyUint8Array(bytes),
  }))
  if (value.ended !== undefined) {
    items.push({ kind: 'ended', ended: { reason: notificationEndReasonOf(value.ended) } })
  }
  if (items.length === 0) {
    throw new BlengOperationError(bridgeFailure('delivery', GATT_BRIDGE_MESSAGE))
  }
  return items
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

function bondStateOf(value: BondState): BlengBondState {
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
