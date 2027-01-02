/// <reference lib="esnext.disposable" preserve="true" />
import type { BlengAdapterObservation } from './BlengAdapterObservation'
import type { BlengCompanionPresence } from './BlengCompanionPresence'
import type { BlengOperation } from './BlengOperation'
import type { BlengPeripheral, BlengScan, BlengScanOptions } from './BlengScan'

export type BlengAdapterState =
  | 'unknown'
  | 'unavailable'
  | 'poweredOff'
  | 'poweredOn'
  | 'resetting'

export type BlengAuthorizationState =
  | 'notRequired'
  | 'notDetermined'
  | 'denied'
  | 'restricted'
  | 'authorized'

/** Initialization evidence, not a live subscription or a promise of BLE availability. */
export interface BlengAdapterSnapshot {
  state: BlengAdapterState
  scanAuthorization: BlengAuthorizationState
  connectionAuthorization: BlengAuthorizationState
  name?: string
}

export type BlengDeviceQueryKind = 'connected' | 'bonded' | 'companion'

/** One read-only inventory entry; it cannot address native state. */
export interface BlengDeviceInfo {
  /** Opaque and owner-scoped; comparable with `peripheral.key` for the same peer. */
  key: string
  /**
   * The platform's own identity for this peer, when the platform exposes one.
   *
   * Android reports the device address; Apple reports the `CBPeripheral` identifier. Treat it as
   * opaque: store it and compare it, never parse it, never log it. It is not promised stable across
   * platforms, OS versions or app reinstalls — a matching hint for your own storage, not a device
   * identity contract. `undefined` when the platform withholds one.
   *
   * Adoption still takes a `key` from an inventory this owner answered or passes `platformId` to
   * `beginAdoptPlatform(platformId)`.
   */
  platformId?: string
  localName?: string
  connected: boolean
  bonded: boolean
}

/**
 * Apple/Android typed BLE central owner backed by the Rust `bleng-ffi` image.
 *
 * `initialize()` returns the actual initialization snapshot even when radio is off or access is
 * denied. No raw backend handle or operation ID crosses into JS. Refused submissions throw
 * `BlengOperationError` synchronously; async waits reject with `BlengOperationError`.
 */
export interface BlengCentral {
  /** Whether this central owner has completed native retirement. */
  readonly isClosed: boolean
  /**
   * Assembles the owner and resolves with the initialization snapshot, or rejects with
   * `BlengOperationError`.
   *
   * Bounded by the library (10 s for owner initialization). A bound hit rejects with
   * `bleng.timeout`; native work may still be running, so `close()` is the only meaningful next
   * step.
   */
  initialize(): Promise<BlengAdapterSnapshot>
  /** Submits one scan and returns its live scan lane, or throws `BlengOperationError`. */
  beginScan(options?: BlengScanOptions): BlengScan
  /**
   * Reads a read-only system inventory. Results are data (`BlengDeviceInfo[]`), not connectable
   * capabilities. Android supports all three kinds; Apple supports only `connected`, requires at
   * least one service UUID, and refuses `bonded` and `companion` with
   * `bleng.dispatch_rejected.not_supported`.
   */
  beginDeviceQuery(
    kind: BlengDeviceQueryKind,
    serviceUuids?: string[],
  ): BlengOperation<BlengDeviceInfo[]>
  /**
   * Adopts one read-only inventory key as a peripheral capability, or throws `BlengOperationError`.
   *
   * Nothing connects here: the returned capability still submits a normal `beginConnect()`, and a
   * backend that did not allocate the key refuses it. This is how an iOS-restored connection is
   * re-addressed after relaunch, without making every inventory record implicitly connectable.
   */
  adoptPeripheral(key: string): BlengPeripheral
  /**
   * Resolves a platform identity (an inventory record's `platformId`) into a peripheral capability,
   * without scanning.
   *
   * This is how a peer the platform already knows — an Android bonded device after a reboot, or an
   * iOS device the system still holds — is re-addressed after a relaunch. It is a backend command:
   * `wait()` resolves with the adopted `BlengPeripheral`, or rejects with `not_found` when the
   * platform does not know that identity. A backend that cannot resolve identities at all refuses
   * with `bleng.dispatch_rejected.not_supported`. Nothing is connected; submit `beginConnect()` on
   * the returned capability.
   */
  beginAdoptPlatform(platformId: string): BlengOperation<BlengPeripheral>
  /** Opens the adapter state observation stream, or throws `BlengOperationError`. */
  beginAdapterObservation(): BlengAdapterObservation
  /**
   * Live presence transitions for peers associated with `notifyOnDeviceNearby`.
   *
   * Observation only: it cannot associate or connect, and it never changes the adapter. Android
   * reports transitions while the observation is open; Apple has no association model and refuses
   * with `bleng.dispatch_rejected.not_supported`.
   */
  beginCompanionPresence(): BlengCompanionPresence
  /**
   * Explicitly retires this central owner and verifies native resource-zero cleanup.
   *
   * Rejects with `BlengOperationError` if retirement fails or native resources remain after
   * closure (`isClosed` reports whether logical closure completed). Calling `close()` again after
   * a clean close is a no-op; a terminal cleanup failure is retained.
   */
  close(): Promise<void>
  [Symbol.asyncDispose](): Promise<void>
}
