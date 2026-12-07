import type { BlengObject } from './BlengObject'
import type {
  BlengAdapterObservationSubmission,
} from './BlengAdapterObservation'
import type { BlengReceipt, BlengFailure, BlengFailureInfo } from './BlengFailure'
import type { BlengCompanionPresenceSubmission } from './BlengCompanionPresence'
import type { BlengScanOptions, BlengPeripheral, BlengScanSubmission } from './BlengScan'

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

/**
 * Owner closure is independent of cleanup success; neither a failure nor a closed owner proves
 * resource-zero. A close can therefore report `closed: true` with a cleanup failure.
 */
export interface BlengCloseResult {
  closed: boolean
  failure?: BlengFailureInfo
}

/** The initialization evidence of one successful owner assembly. */
export interface BlengInitializeOutcome {
  snapshot: BlengAdapterSnapshot
}

/** A transition failure is data, like every other operation outcome. */
export type BlengInitializeResult = BlengInitializeOutcome | BlengFailure

export type BlengDeviceQueryKind = 'connected' | 'bonded' | 'companion'

/** One read-only inventory entry; it cannot address native state. */
export interface BlengDeviceInfo {
  /** Opaque and owner-scoped; comparable with `peripheral.key()` for the same peer. */
  key: string
  /**
   * The platform's own identity for this peer, when the platform exposes one.
   *
   * Android reports the device address; Apple reports the `CBPeripheral` identifier. Treat it as
   * opaque: store it and compare it, never parse it, never log it. It is not promised stable across
   * platforms, OS versions or app reinstalls — a matching hint for your own storage, not a device
   * identity contract. `undefined` when the platform withholds one.
   *
   * Adoption still takes a `key` from an inventory this owner answered: a `platformId` alone cannot
   * address a peer yet.
   */
  platformId?: string
  localName?: string
  connected: boolean
  bonded: boolean
}

export interface BlengDeviceQueryOutcome {
  devices: BlengDeviceInfo[]
}

/** A read-only inventory snapshot or a typed failure. */
export type BlengDeviceQueryResult = BlengDeviceQueryOutcome | BlengFailure

export interface BlengDeviceQuery extends BlengObject {
  wait(timeoutMs: number): Promise<BlengDeviceQueryResult>
  cancel(): Promise<BlengReceipt>
}

export interface BlengDeviceQueryAccepted {
  query: BlengDeviceQuery
}

export type BlengDeviceQuerySubmission = BlengDeviceQueryAccepted | BlengFailure

/** One explicitly adopted inventory key; nothing is connected here. */
export interface BlengPeripheralAdoptAccepted {
  peripheral: BlengPeripheral
}

export type BlengPeripheralAdoptSubmission = BlengPeripheralAdoptAccepted | BlengFailure

/** The peripheral a platform identity resolved to; nothing is connected here. */
export interface BlengPlatformAdoptOutcome {
  peripheral: BlengPeripheral
}

/** A resolved peripheral capability or a typed failure. */
export type BlengPlatformAdoptResult = BlengPlatformAdoptOutcome | BlengFailure

/**
 * One platform-identity resolution; `wait` yields an adopted peripheral capability.
 *
 * Unlike `adoptPeripheral`, resolving a platform id is a backend command: it asks the platform
 * whether it knows that identity, so it settles asynchronously and can fail with a typed
 * `not_found` when the platform does not.
 */
export interface BlengPlatformAdopt extends BlengObject {
  wait(timeoutMs: number): Promise<BlengPlatformAdoptResult>
  cancel(): Promise<BlengReceipt>
}

export interface BlengPlatformAdoptAccepted {
  adoption: BlengPlatformAdopt
}

export type BlengPlatformAdoptSubmission = BlengPlatformAdoptAccepted | BlengFailure

/**
 * Apple/Android typed session bridge backed by the Rust Supervisor.
 *
 * Start returns the actual initialization snapshot even when radio is off or access is denied.
 * No raw Bleng object, backend handle, operation ID or recovery context/plan crosses into JS.
 * Scan control/results delegate to Rust; observations carry opaque peripheral capabilities.
 */
export interface BlengCentral extends BlengObject {
  /**
   * Assembles the owner and returns the initialization snapshot.
   *
   * Bounded by the library (currently 30 s for owner assembly, including backend attach and the
   * initialize operation). A bound hit is reported as `bleng.timeout`; native work may still be
   * running, so `close()` is the only meaningful next step.
   */
  initialize(): Promise<BlengInitializeResult>
  beginScan(options?: BlengScanOptions): BlengScanSubmission
  /**
   * Reads a read-only system inventory. Results are data (`BlengDeviceInfo`), not connectable
   * capabilities. Android supports all three kinds; Apple supports only `connected`, requires at
   * least one service UUID, and refuses `bonded` and `companion` with
   * `bleng.dispatch_rejected.not_supported`.
   */
  beginDeviceQuery(
    kind: BlengDeviceQueryKind,
    serviceUuids: string[],
  ): BlengDeviceQuerySubmission
  /**
   * Adopts one read-only inventory key as a peripheral capability.
   *
   * Nothing connects here: the returned capability still submits a normal `beginConnect()`, and a
   * backend that did not allocate the key refuses it. This is how an iOS-restored connection is
   * re-addressed after relaunch, without making every inventory record implicitly connectable.
   */
  adoptPeripheral(key: string): BlengPeripheralAdoptSubmission
  /**
   * Resolves a platform identity (an inventory record's `platformId`) into a peripheral capability,
   * without scanning.
   *
   * This is how a peer the platform already knows — an Android bonded device after a reboot, or an
   * iOS device the system still holds — is re-addressed after a relaunch. It is a backend command:
   * `wait` settles with `{ peripheral }` when the platform resolves the identity, or a typed
   * `not_found` when it does not. A backend that cannot resolve identities at all refuses with
   * `bleng.dispatch_rejected.not_supported`. Nothing is connected; submit `beginConnect()` on the
   * returned capability.
   */
  adoptPlatform(platformId: string): BlengPlatformAdoptSubmission
  /** The adapter's own reported state, as a stream; observation only. */
  beginAdapterObservation(): BlengAdapterObservationSubmission
  /**
   * Live presence transitions for peers associated with `notifyOnDeviceNearby`.
   *
   * Observation only: it cannot associate or connect, and it never changes the adapter. Android
   * reports transitions while the observation is open; Apple has no association model and refuses
   * with `bleng.dispatch_rejected.not_supported`. Open it after `beginCompanionAssociation()` resolves.
   */
  beginCompanionPresence(): BlengCompanionPresenceSubmission
  close(): Promise<BlengCloseResult>
}
