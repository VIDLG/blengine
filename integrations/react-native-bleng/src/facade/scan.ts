import type {
  BlengAndroidScanMode,
  BlengAndroidScanPhy,
  BlengManufacturerData,
  BlengScan,
  BlengScanAdvertisement,
  BlengScanNext,
  BlengScanOptions,
  BlengScanStop,
  BlengScanStopSubmission,
  BlengServiceData,
} from '../../specs/BlengScan'
import type { BlengReceipt } from '../../specs/BlengFailure'
import { BlengOperationError } from '../pending'
import { copyByteArray, copyUint8Array } from './bytes'
import { AndroidScanMode, AndroidScanPhy } from '../generated/bleng_core'
import type { ScanOptions } from '../generated/bleng_core'
import type {
  CentralLike,
  CentralScanLike,
  CentralScanStopLike,
  ForeignScanAdvertisement,
  ForeignScanBatch,
} from '../generated/bleng_ffi'
import {
  bridgeFailure,
  submissionUnavailable,
  toCancelReceipt,
  toFfiFailure,
  toScanEnd,
  validateTimeoutMs,
} from './errors'
import { wrapPeripheral } from './peripheral'
import { FacadeObject } from './facadeObject'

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
}

/**
 * Submits one scan against the generated `Central`.
 */
export function beginScan(owner: ScanOwner, options: BlengScanOptions = {}): BlengScan {
  if (!owner.isAvailable()) {
    throw new BlengOperationError(
      submissionUnavailable('No started session is available for scan submission.'),
    )
  }

  try {
    const scan = owner.central.beginScan(toScanOptions(options))
    return new CentralScanFacade(scan, owner.isAvailable)
  } catch (error) {
    throw new BlengOperationError(toFfiFailure(error, SCAN_BRIDGE_MESSAGE))
  }
}

class CentralScanFacade extends FacadeObject implements BlengScan {
  readonly name = 'CentralScan'

  /** Items already pulled from native in a batch but not yet handed to the caller, in order. */
  private buffered: BlengScanNext[] = []
  private detached = false
  private generation = 0

  constructor(
    private readonly scan: CentralScanLike,
    private readonly isOwnerAvailable: () => boolean = () => true,
  ) {
    super()
  }

  async waitUntilStarted(timeoutMs: number): Promise<BlengReceipt> {
    try {
      await this.scan.waitStarted(timeoutMs)
      return {}
    } catch (error) {
      return { failure: toFfiFailure(error, SCAN_BRIDGE_MESSAGE) }
    }
  }

  async cancelStart(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.scan.cancelStart())
    } catch (error) {
      return { failure: toFfiFailure(error, SCAN_BRIDGE_MESSAGE) }
    }
  }

  isScanning(): boolean {
    try {
      return this.scan.isScanning()
    } catch {
      return false
    }
  }

  async nextEvent(timeoutMs: number): Promise<BlengScanNext> {
    const invalidTimeout = validateTimeoutMs(timeoutMs)
    if (invalidTimeout !== undefined) {
      return { failure: invalidTimeout }
    }
    if (this.detached) {
      return {
        failure: {
          domain: 'delivery',
          code: 'delivery.detached',
          message: 'scan observation was detached',
        },
      }
    }
    if (!this.isOwnerAvailable()) {
      this.buffered = []
      return { ended: { reason: 'ownerClosed', failure: undefined } }
    }
    const ready = this.buffered.shift()
    if (ready !== undefined) {
      return ready
    }
    const generation = this.generation
    try {
      const items = toScanBatch(
        await this.scan.nextObservations(SCAN_BATCH, timeoutMs),
        this.isOwnerAvailable,
      )
      if (this.detached || this.generation !== generation) {
        return {
          failure: {
            domain: 'delivery',
            code: 'delivery.detached',
            message: 'scan observation was detached',
          },
        }
      }
      if (!this.isOwnerAvailable()) {
        this.buffered = []
        return { ended: { reason: 'ownerClosed', failure: undefined } }
      }
      const first = items.shift() as BlengScanNext
      this.buffered.push(...items)
      return first
    } catch (error) {
      return { failure: toFfiFailure(error, SCAN_BRIDGE_MESSAGE) }
    }
  }

  beginStop(): BlengScanStopSubmission {
    try {
      return { stop: new CentralScanStopFacade(this.scan.beginStop()) }
    } catch (error) {
      return { failure: toFfiFailure(error, SCAN_BRIDGE_MESSAGE) }
    }
  }

  detach(): void {
    this.detached = true
    this.generation += 1
    this.buffered = []
    try {
      this.scan.detach()
    } catch {
      // Detach is observation-only; a failure here has no native stop to report.
    }
  }

  override dispose(): void {
    this.detach()
  }
}

class CentralScanStopFacade extends FacadeObject implements BlengScanStop {
  readonly name = 'CentralScanStop'

  constructor(private readonly stop: CentralScanStopLike) {
    super()
  }

  async wait(timeoutMs: number): Promise<BlengReceipt> {
    try {
      await this.stop.wait(timeoutMs)
      return {}
    } catch (error) {
      return { failure: toFfiFailure(error, SCAN_BRIDGE_MESSAGE) }
    }
  }

  async cancel(): Promise<BlengReceipt> {
    try {
      return toCancelReceipt(await this.stop.cancel())
    } catch (error) {
      return { failure: toFfiFailure(error, SCAN_BRIDGE_MESSAGE) }
    }
  }
}

function toScanBatch(
  batch: ForeignScanBatch,
  isOwnerAvailable: () => boolean,
): BlengScanNext[] {
  const items: BlengScanNext[] = batch.advertisements.map((advertisement) => ({
    advertisement: toScanAdvertisement(advertisement, isOwnerAvailable),
  }))
  if (batch.ended !== undefined) {
    items.push({ ended: toScanEnd(batch.ended) })
  }
  return items.length > 0 ? items : [{ failure: bridgeFailure('delivery', SCAN_BRIDGE_MESSAGE) }]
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
  const android = options.android
  return {
    serviceUuids: (options.serviceUuids ?? []).map((value) => ({ value })),
    namePrefix: options.namePrefix,
    exactName: options.exactName,
    companyId: options.companyId,
    minRssi: options.minRssi,
    manufacturerData:
      options.manufacturerData === undefined
        ? undefined
        : {
            companyId: options.manufacturerData.companyId,
            data: copyByteArray(options.manufacturerData.data),
            mask:
              options.manufacturerData.mask === undefined
                ? undefined
                : copyByteArray(options.manufacturerData.mask),
          },
    android:
      android === undefined
        ? undefined
        : {
            scanMode:
              android.scanMode === undefined ? undefined : androidScanModeOf(android.scanMode),
            phy: android.phy === undefined ? undefined : androidScanPhyOf(android.phy),
            reportDelayMs: android.reportDelayMs,
            legacy: android.legacy,
          },
    allowDuplicates: options.allowDuplicates ?? false,
  }
}
