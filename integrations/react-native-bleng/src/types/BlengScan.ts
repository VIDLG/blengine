/// <reference lib="esnext.disposable" preserve="true" />
import type { BlengConnection } from './BlengConnection'
import type { BlengEnd } from './BlengEnd'
import type { BlengCancelOutcome } from './BlengFailure'
import type { BlengEventsOptions, BlengOperation } from './BlengOperation'

export interface BlengScanOptions {
  serviceUuids?: string[] | undefined
  namePrefix?: string | undefined
  exactName?: string | undefined
  companyId?: number | undefined
  minRssi?: number | undefined
  /** Match one manufacturer payload by prefix, or byte-for-byte under `mask`. */
  manufacturerData?: BlengManufacturerDataFilter | undefined
  /**
   * Android-only native scanner tuning. Apple refuses a scan that sets it with
   * `bleng.dispatch_rejected.not_supported` instead of scanning with different behaviour.
   */
  android?: BlengAndroidScanOptions | undefined
  allowDuplicates?: boolean | undefined
}

export type BlengAndroidScanMode =
  | 'lowPower'
  | 'balanced'
  | 'lowLatency'
  | 'opportunistic'

export type BlengAndroidScanPhy = 'le1m' | 'le2m' | 'leCoded'

/** Scanner hints, not match filters: they change how Android scans, never what matches. */
export interface BlengAndroidScanOptions {
  scanMode?: BlengAndroidScanMode | undefined
  /** Requires API 26. */
  phy?: BlengAndroidScanPhy | undefined
  /** Batch delay in ms; `0` reports every result immediately. */
  reportDelayMs?: number | undefined
  /** Requires API 27. */
  legacy?: boolean | undefined
}

export interface BlengManufacturerDataFilter {
  companyId: number
  data: Uint8Array
  mask?: Uint8Array | undefined
}

export interface BlengManufacturerData {
  companyId: number
  payload: Uint8Array
}

export interface BlengServiceData {
  serviceUuid: string
  payload: Uint8Array
}

/**
 * Native-created owner-bound capability, not a device ID or a connected device.
 *
 * Connecting is the only control a scanned observation offers; the resulting connection is again
 * a Rust-created capability.
 */
export interface BlengPeripheral {
  /**
   * Opaque and owner-scoped: stable across advertisements of the same peer, useful only as a map
   * key. It is not a platform device id and cannot address native state.
   */
  readonly key: string
  /**
   * Local name from the advertisement that produced this capability.
   *
   * `undefined` when the peer advertised no name, and for a capability adopted from an inventory
   * key before any new observation. It is the peer's self-reported name, never a platform device
   * name and never a claim about a live link.
   */
  readonly localName: string | undefined
  /** Whether `other` refers to the same native owner-scoped peripheral capability. */
  samePeripheral(other: BlengPeripheral): boolean
  /** One-shot connect attempt. */
  beginConnect(): BlengOperation<BlengConnection>
  /**
   * Asks the platform to establish the link whenever the peer becomes available.
   *
   * Both platforms express this by waiting: Android passes `autoConnect = true` to `connectGatt`,
   * and CoreBluetooth's `connect` stays pending until the peripheral is connectable. Neither
   * reconnects after an established link ends — a peer that returns later needs a new connect.
   */
  beginAutoConnect(): BlengOperation<BlengConnection>
}

export interface BlengScanAdvertisement {
  peripheral: BlengPeripheral
  localName?: string
  advertisedServices: string[]
  manufacturerData: BlengManufacturerData[]
  serviceData: BlengServiceData[]
  rssi?: number
  connectable?: boolean
}

export interface BlengScanAdvertisementEvent {
  kind: 'advertisement'
  advertisement: BlengScanAdvertisement
}

export interface BlengScanEndedEvent {
  kind: 'ended'
  /** Reports `requested`, `systemSuspended`, `failed`, `ownerClosed` or `overflowed`. */
  ended: BlengEnd
}

export type BlengScanEvent = BlengScanAdvertisementEvent | BlengScanEndedEvent

export interface BlengScan {
  /**
   * Whether this lane has observed a confirmed start that has not ended.
   *
   * `false` means the engine does not know a scan is active (start unconfirmed, or a terminal was
   * observed, including this lane's own overflow). It never claims the native scan has stopped.
   */
  readonly isScanning: boolean
  /** Single-consumer original start result; timeout does not stop native scanning. */
  waitUntilStarted(timeoutMs?: number): Promise<void>
  cancelStart(): Promise<BlengCancelOutcome>
  /** At most one pending pull; rejects with `BlengOperationError` on timeout/fault. */
  nextEvent(timeoutMs?: number): Promise<BlengScanEvent>
  /**
   * Exposes this scan's observation cursor as an `AsyncIterable` for `for await` loops.
   *
   * Idle timeouts (`bleng.timeout`) are retried transparently. Exiting the loop early calls
   * `detach()` only — call `beginStop()` to stop the radio scan.
   */
  events(options?: BlengEventsOptions): AsyncIterable<BlengScanEvent>
  beginStop(): BlengOperation<void>
  /** Ends local observation only; native scanning stays independent until stopped. */
  detach(): void
  [Symbol.dispose](): void
}
