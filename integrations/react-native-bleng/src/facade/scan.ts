import type { BlengCancelOutcome } from '../types/BlengFailure'
import type { BlengEventsOptions, BlengOperation } from '../types/BlengOperation'
import type {
  BlengAndroidScanMode,
  BlengAndroidScanPhy,
  BlengManufacturerData,
  BlengScan,
  BlengScanAdvertisement,
  BlengScanEvent,
  BlengScanOptions,
  BlengServiceData,
} from '../types/BlengScan'
import { AndroidScanMode, AndroidScanPhy } from '../generated/bleng_core'
import type { ScanOptions } from '../generated/bleng_core'
import type {
  CentralLike,
  CentralScanLike,
  ForeignScanAdvertisement,
  ForeignScanBatch,
} from '../generated/bleng_ffi'
import { BlengOperationError } from '../operation'
import { scanInteger } from '../shared-js'
import { copyByteArray, copyUint8Array } from './bytes'
import {
  bridgeFailure,
  centralClosedFailure,
  resolveTimeoutMs,
  toCancelOutcome,
  toFfiFailure,
  toScanEnd,
} from './errors'
import { pullLaneEvents } from './events'
import { wrapOperation } from './operation'
import { wrapPeripheral } from './peripheral'

export { copyByteArray } from './bytes'

const SCAN_BRIDGE_MESSAGE = 'Native scan bridge failed.'

/**
 * How many already-buffered advertisements one native pull may carry. Draining bursts in one JSI
 * crossing prevents a briefly busy JS thread from overflowing the Rust scan lane.
 */
const SCAN_BATCH = 64

/** What the central hands the scan facade. */
export interface ScanOwner {
  readonly central: CentralLike
  /** False once the owner is closing/closed, so no submission can race shutdown. */
  readonly isAvailable: () => boolean
  /** False only once owner retirement actually completed (`ownerClosed: true`). */
  readonly isObservationOpen?: () => boolean
}

/**
 * Submits one scan against the generated `Central`.
 */
export function beginScan(owner: ScanOwner, options: BlengScanOptions = {}): BlengScan {
  if (!owner.isAvailable()) {
    throw new BlengOperationError(centralClosedFailure())
  }

  try {
    const scan = owner.central.beginScan(toScanOptions(options))
    return new CentralScanFacade(scan, owner.isObservationOpen ?? owner.isAvailable)
  } catch (error) {
    if (error instanceof BlengOperationError) {
      throw error
    }
    throw new BlengOperationError(toFfiFailure(error, SCAN_BRIDGE_MESSAGE))
  }
}

class CentralScanFacade implements BlengScan {
  /** Items already pulled from native in a batch but not yet handed to the caller, in order. */
  private buffered: BlengScanEvent[] = []
  private detached = false
  private pulling = false

  constructor(
    private readonly scan: CentralScanLike,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {}

  get isScanning(): boolean {
    try {
      return this.scan.isScanning()
    } catch {
      return false
    }
  }

  async waitUntilStarted(timeoutMs?: number): Promise<void> {
    const budget = resolveTimeoutMs(timeoutMs)
    try {
      await this.scan.waitStarted(budget)
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, SCAN_BRIDGE_MESSAGE))
    }
  }

  async cancelStart(): Promise<BlengCancelOutcome> {
    try {
      return toCancelOutcome(await this.scan.cancelStart())
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, SCAN_BRIDGE_MESSAGE))
    }
  }

  async nextEvent(timeoutMs?: number): Promise<BlengScanEvent> {
    const budget = resolveTimeoutMs(timeoutMs)
    if (this.detached) {
      throw new BlengOperationError({
        domain: 'delivery',
        code: 'delivery.detached',
        message: 'scan observation was detached',
      })
    }
    // Check `pulling` first so a concurrent caller cannot mutate `buffered` while a pull is active.
    if (this.pulling) {
      throw new BlengOperationError({
        domain: 'delivery',
        code: 'delivery.pull_busy',
        message: 'another scan pull is pending',
      })
    }
    if (!this.isOwnerAvailable()) {
      const terminal = this.buffered.find((item) => item.kind === 'ended')
      this.buffered = []
      return terminal ?? { kind: 'ended', ended: { reason: 'ownerClosed', failure: undefined } }
    }
    const ready = this.buffered.shift()
    if (ready !== undefined) {
      return ready
    }
    this.pulling = true
    try {
      const batch = await this.scan.nextObservations(SCAN_BATCH, budget)
      if (this.detached) {
        this.buffered = []
        throw new BlengOperationError({
          domain: 'delivery',
          code: 'delivery.detached',
          message: 'scan observation was detached',
        })
      }
      const items = toScanBatch(batch, this.isOwnerAvailable)
      // Preserve an explicit native terminal (e.g. failed/overflowed) even if close() finished
      // concurrently; drop stale non-terminal advertisements once the owner is closed.
      if (!this.isOwnerAvailable()) {
        const terminal = items.find((item) => item.kind === 'ended')
        this.buffered = []
        return terminal ?? { kind: 'ended', ended: { reason: 'ownerClosed', failure: undefined } }
      }
      this.buffered = items
      return this.buffered.shift() as BlengScanEvent
    } catch (error) {
      if (error instanceof BlengOperationError) {
        throw error
      }
      throw new BlengOperationError(toFfiFailure(error, SCAN_BRIDGE_MESSAGE))
    } finally {
      this.pulling = false
    }
  }

  events(options?: BlengEventsOptions): AsyncIterable<BlengScanEvent> {
    return pullLaneEvents(
      (timeoutMs) => this.nextEvent(timeoutMs),
      () => this.detach(),
      options,
    )
  }

  beginStop(): BlengOperation<void> {
    try {
      return wrapOperation(this.scan.beginStop(), SCAN_BRIDGE_MESSAGE, () => undefined)
    } catch (error) {
      throw new BlengOperationError(toFfiFailure(error, SCAN_BRIDGE_MESSAGE))
    }
  }

  detach(): void {
    this.detached = true

    this.buffered = []
    try {
      this.scan.detach()
    } catch {
      // Detach is observation-only; a failure here has no native stop to report.
    }
  }
}

function toScanBatch(
  batch: ForeignScanBatch,
  isOwnerAvailable: () => boolean,
): BlengScanEvent[] {
  const items: BlengScanEvent[] = batch.advertisements.map((advertisement) => ({
    kind: 'advertisement',
    advertisement: toScanAdvertisement(advertisement, isOwnerAvailable),
  }))
  if (batch.ended !== undefined) {
    items.push({ kind: 'ended', ended: toScanEnd(batch.ended) })
  }
  if (items.length === 0) {
    throw new BlengOperationError(bridgeFailure('delivery', SCAN_BRIDGE_MESSAGE))
  }
  return items
}

function toScanAdvertisement(
  value: ForeignScanAdvertisement,
  isOwnerAvailable: () => boolean,
): BlengScanAdvertisement {
  return {
    peripheral: wrapPeripheral(value.peripheral, isOwnerAvailable),
    localName: value.localName,
    advertisedServices: value.advertisedServices.map((uuid) => uuid.value),
    manufacturerData: value.manufacturerData.map(
      (entry): BlengManufacturerData => ({
        companyId: entry.companyId,
        payload: copyUint8Array(entry.payload),
      }),
    ),
    serviceData: value.serviceData.map(
      (entry): BlengServiceData => ({
        serviceUuid: entry.serviceUuid.value,
        payload: copyUint8Array(entry.payload),
      }),
    ),
    rssi: value.rssi,
    connectable: value.connectable,
  }
}

function androidScanModeOf(mode: BlengAndroidScanMode): AndroidScanMode {
  switch (mode) {
    case 'lowPower':
      return AndroidScanMode.LowPower
    case 'balanced':
      return AndroidScanMode.Balanced
    case 'lowLatency':
      return AndroidScanMode.LowLatency
    case 'opportunistic':
      return AndroidScanMode.Opportunistic
  }
}

function androidScanPhyOf(phy: BlengAndroidScanPhy): AndroidScanPhy {
  switch (phy) {
    case 'le1m':
      return AndroidScanPhy.Le1m
    case 'le2m':
      return AndroidScanPhy.Le2m
    case 'leCoded':
      return AndroidScanPhy.LeCoded
  }
}


function toScanOptions(options: BlengScanOptions): ScanOptions {
  const { android, companyId, minRssi, manufacturerData } = options
  const reportDelayMs = android?.reportDelayMs
  return {
    serviceUuids: (options.serviceUuids ?? []).map((value) => ({ value })),
    namePrefix: options.namePrefix,
    exactName: options.exactName,
    companyId: companyId === undefined ? undefined : scanInteger('companyId', companyId, BlengOperationError),
    minRssi: minRssi === undefined ? undefined : scanInteger('minRssi', minRssi, BlengOperationError),
    manufacturerData:
      manufacturerData === undefined
        ? undefined
        : {
            companyId: scanInteger(
              'manufacturerData.companyId', manufacturerData.companyId, BlengOperationError,
            ),
            data: copyByteArray(manufacturerData.data),
            mask: manufacturerData.mask === undefined ? undefined : copyByteArray(manufacturerData.mask),
          },
    android:
      android === undefined
        ? undefined
        : {
            scanMode:
              android.scanMode === undefined ? undefined : androidScanModeOf(android.scanMode),
            phy: android.phy === undefined ? undefined : androidScanPhyOf(android.phy),
            reportDelayMs:
              reportDelayMs === undefined
                ? undefined
                : scanInteger('android.reportDelayMs', reportDelayMs, BlengOperationError),
            legacy: android.legacy,
          },
    allowDuplicates: options.allowDuplicates ?? false,
  }
}
