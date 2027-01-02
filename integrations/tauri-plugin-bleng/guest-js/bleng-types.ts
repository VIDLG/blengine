/// <reference lib="esnext.disposable" preserve="true" />
// Generated from integrations/react-native-bleng/src/types/*.ts by `pixi run just binding::shared-js-update`. Do not edit.

export interface BlengAdapterSnapshotEvent {
  kind: 'snapshot'
  snapshot: BlengAdapterSnapshot
}

export interface BlengAdapterEndedEvent {
  kind: 'ended'
  /** Reports `ownerClosed` or `detached`. */
  ended: BlengEnd
}

export type BlengAdapterEvent = BlengAdapterSnapshotEvent | BlengAdapterEndedEvent

/**
 * The adapter's own reported state, as a stream.
 *
 * This is the only surface that reports a radio change *after* `initialize()`: the snapshot here is
 * what the platform said, never what the App assumed. It is an observation and nothing else — the
 * engine's recovery, the adapter and every operation stay independent of whether anyone is pulling.
 */
export interface BlengAdapterObservation {
  /** At most one pending pull; rejects with `BlengOperationError` on timeout/fault. */
  nextEvent(timeoutMs?: number): Promise<BlengAdapterEvent>
  /**
   * Exposes this observation cursor as an `AsyncIterable` for `for await` loops.
   *
   * Idle timeouts (`bleng.timeout`) are retried transparently. Exiting the loop early calls
   * `detach()` only.
   */
  events(options?: BlengEventsOptions): AsyncIterable<BlengAdapterEvent>
  /** Ends observation only. Never alters adapter state or other observers. */
  detach(): void
  [Symbol.dispose](): void
}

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

/**
 * One presence transition for one associated peer.
 *
 * Presence is an association fact, not a link: `present` never means connected. `key` is the
 * owner-scoped inventory key, comparable with `peripheral.key` for the same peer; `localName` is
 * the platform's association label when it has one. Transitions are edge-triggered while the
 * observation is open, so a late observer does not receive a replayed current state.
 */
export interface BlengCompanionPresenceTransitionEvent {
  kind: 'presence'
  present: boolean
  key: string
  localName?: string
}

export interface BlengCompanionPresenceEndedEvent {
  kind: 'ended'
  /** Reports `ownerClosed` or `detached`. */
  ended: BlengEnd
}

export type BlengCompanionPresenceEvent =
  | BlengCompanionPresenceTransitionEvent
  | BlengCompanionPresenceEndedEvent

/**
 * Live presence transitions for an associated peer.
 *
 * This is observation only. It cannot associate, connect or change the adapter, and whether anyone
 * pulls has no effect on the association or the platform's presence subscription. Presence needs an
 * association created with `notifyOnDeviceNearby`; without it the platform reports nothing.
 */
export interface BlengCompanionPresence {
  /** At most one pending pull; rejects with `BlengOperationError` on timeout/fault. */
  nextEvent(timeoutMs?: number): Promise<BlengCompanionPresenceEvent>
  /**
   * Exposes this presence observation cursor as an `AsyncIterable` for `for await` loops.
   *
   * Idle timeouts (`bleng.timeout`) are retried transparently. Exiting the loop early calls
   * `detach()` only.
   */
  events(options?: BlengEventsOptions): AsyncIterable<BlengCompanionPresenceEvent>
  /** Ends observation only. Never changes the companion association or platform presence state. */
  detach(): void
  [Symbol.dispose](): void
}

/**
 * Owner-scoped connection capability created by Rust.
 *
 * It carries no address, handle or owner identity. Native code can only address a connection
 * through the object Rust returned for the engine that produced it.
 */
export interface BlengConnection {
  /**
   * Whether this connection's own lane currently sees the link as up.
   *
   * A connect still awaiting platform confirmation reports `false`, and so does an ended lane. It
   * is the engine's observation, not a fresh platform probe of the peer.
   */
  readonly isConnected: boolean
  /**
   * The peer's self-reported advertisement name, when the peripheral capability carried one.
   *
   * This is the name observed in the advertisement that produced the peripheral, not a fresh
   * platform read and not a claim about the live link. It is `undefined` when the peer advertised
   * no name and for a capability adopted from an inventory key.
   */
  readonly localName: string | undefined
  /** Whether `other` refers to the same native owner-scoped connection generation. */
  sameConnection(other: BlengConnection): boolean
  beginDisconnect(): BlengOperation<void>
  /** One discovery per call; a later discovery yields a new session identity. */
  beginDiscoverGatt(): BlengOperation<BlengGattSession>
  /** Connected RSSI is a bounded request/response, not a subscription. */
  beginReadRssi(): BlengOperation<number>
  /** Requests an MTU where supported; the result reports what the platform actually did. */
  beginRequestMtu(mtu: number): BlengOperation<BlengMtuInfo>
  /** Queries current MTU/payload limits without requesting native negotiation. */
  beginQueryMtu(): BlengOperation<BlengMtuInfo>
  /** Queries the active TX/RX PHY without requesting native negotiation. */
  beginQueryPhy(): BlengOperation<BlengPhyInfo>
  /** Requests a preferred TX/RX PHY where supported; the result is the active platform PHY. */
  beginRequestPhy(preference: BlengPhyPreference): BlengOperation<BlengPhyInfo>
  /**
   * Requests a link scheduling preference where the platform supports it.
   *
   * Settlement only records that the platform accepted the request: no platform reports the
   * effective scheduling back, so this is not a measurement of the link mode.
   */
  beginSetConnectionPriority(priority: BlengConnectionPriority): BlengOperation<void>
  /**
   * Requests bonding (pairing) where the platform supports it.
   *
   * Success means the platform reported `bonded`; it is not a promise that the link is encrypted or
   * that a later reconnect happens without user interaction. Apple has no programmatic bonding API,
   * so it refuses with `bleng.dispatch_rejected.not_supported` instead of pretending.
   *
   * `pin` is only the platform's numeric PIN pairing input (Android); omit it to leave the system
   * pairing UI in charge. A passkey/consent prompt is never auto-answered, and the PIN is dropped as
   * soon as the platform consumes it.
   */
  beginBond(pin?: string): BlengBond
  /**
   * Requests bond removal where the platform supports it.
   *
   * Success means the platform reported `none`. Apple has no public API to remove a bond, so it
   * refuses with `bleng.dispatch_rejected.not_supported`.
   */
  beginRemoveBond(): BlengBond
  /**
   * Requests invalidation of the platform's cached GATT topology.
   *
   * Android refreshes through the platform cache control; on success this connection's earlier
   * GATT sessions are stale and must be rediscovered. Apple refuses with
   * `bleng.dispatch_rejected.not_supported`.
   */
  beginGattCacheRefresh(): BlengOperation<void>
  /**
   * Waits up to `timeoutMs` (default 10 000 ms) for the link's retained end (`requested`,
   * `unrequested`, or `ownerClosed`), or rejects with `BlengOperationError` on timeout/fault.
   *
   * At most one pull is pending. A timeout (`bleng.timeout`) is the caller's own bound, not a
   * statement about the link; the end stays readable afterwards and can be read more than once.
   */
  awaitEnd(timeoutMs?: number): Promise<BlengEnd>
}

/** What the caller asks the link to optimise for. The platform decides whether it applies it. */
export type BlengConnectionPriority = 'balanced' | 'high' | 'lowPower'

/** The platform-reported bond state. `bonding` is progress, not a terminal. */
export type BlengBondState = 'none' | 'bonding' | 'bonded'

/** One platform-reported bond state transition (`ended: true` on the terminal transition). */
export interface BlengBondStateProgress {
  kind: 'state'
  state: BlengBondState
  ended: boolean
}

/** Retained end of the bond progress lane after the operation has settled. */
export interface BlengBondEndedProgress {
  kind: 'ended'
}

/**
 * One step yielded by {@link BlengBond.nextState}.
 *
 * Branch on `kind`: `'state'` carries a platform-reported `BlengBondState` (with `ended: true` on
 * the final state transition); `'ended'` marks the retained end of the progress lane. Stop pulling
 * once `kind === 'ended'` or `ended === true`; the authoritative terminal state still comes from
 * `wait()`.
 */
export type BlengBondProgress = BlengBondStateProgress | BlengBondEndedProgress

/** One bounded bond (pairing) operation; `wait()` resolves with the terminal `BlengBondState`. */
export interface BlengBond extends BlengOperation<BlengBondState> {
  /**
   * Pulls the next platform-reported state (usually `bonding`), or rejects with
   * `BlengOperationError` on timeout/fault. This is observation only: the terminal state stays on
   * `wait()`, and a timeout is the caller's deadline, not a cancellation.
   */
  nextState(timeoutMs?: number): Promise<BlengBondProgress>
}

/**
 * Why a capability stopped being observable, in one vocabulary shared by every lane.
 *
 * Each lane reports only the subset it can actually distinguish; the value is a fact about
 * observation, never a claim about the native radio, link or subscription itself.
 *
 * - `requested` — the caller asked this capability to end it (stop, disable, disconnect).
 * - `unrequested` — the link or peer ended it without this capability asking.
 * - `failed` — the platform reported a failure.
 * - `systemSuspended` — the platform suspended scanning (Android).
 * - `connectionClosed` — a subscription lane lost the link it belonged to.
 * - `ownerClosed` — the engine was retired; observation ended, the radio is not implied off.
 * - `detached` — this endpoint stopped observing; other observers keep running.
 * - `overflowed` — a bounded lane buffer overflowed and the lane failed closed.
 * - `gattInvalidated` — the peer's GATT database changed (Service Changed) under a subscription's
 *   session; the link is still up, and a fresh discovery plus a new subscription are required.
 */
export type BlengEndReason =
  | 'requested'
  | 'unrequested'
  | 'failed'
  | 'systemSuspended'
  | 'connectionClosed'
  | 'ownerClosed'
  | 'detached'
  | 'overflowed'
  | 'gattInvalidated'

/** The one end record every lane reports. `failure` is present only when the end was a failure. */
export interface BlengEnd {
  reason: BlengEndReason
  failure?: BlengFailureInfo
}

/**
 * One failure projection for every BLEngine operation view.
 *
 * The domain is fixed by Rust and describes where in the operation path the failure was observed;
 * it is not a second BLE taxonomy. `code` is stable and is the only field safe for control flow.
 */
export type BlengFailureDomain =
  | 'input'
  | 'submission'
  | 'operation'
  | 'observation'
  | 'delivery'
  | 'lifecycle'

/** Diagnostic platform identifier reported inside {@link BlengPlatformDetails}. */
export type BlengPlatform =
  | 'apple'
  | 'android'
  | 'windows'
  | 'linux'
  | 'test'
  | 'unknown'
  | (string & {})

export interface BlengPlatformDetails {
  platform: BlengPlatform
  code?: string
  name?: string
  message?: string
  /** Numeric platform status when the platform reports one. */
  status?: number
  /** Bluetooth ATT error code when the failure came from an ATT response. */
  attCode?: number
}

/**
 * Canonical dotted failure codes emitted by BLEngine across Rust, React Native, and Tauri.
 *
 * Derived directly from `crates/bleng/src/failure.rs` and the JS facade input/bridge boundary.
 * Open union preserving IDE autocomplete for every known stable code while staying
 * forward-compatible with codes introduced in newer native releases.
 */
export type BlengErrorCode =
  | 'bleng.timeout'
  | 'bleng.cancelled'
  | 'bleng.closed'
  | 'bleng.disconnected'
  | 'bleng.operation_result_consumed'
  | 'bleng.transport_fault'
  | 'bleng.worker_stopped'
  | 'bleng.operation.permission'
  | 'bleng.operation.adapter_unavailable'
  | 'bleng.operation.invalid_state'
  | 'bleng.operation.not_found'
  | 'bleng.operation.timeout'
  | 'bleng.operation.cancelled'
  | 'bleng.operation.operation_aborted'
  | 'bleng.operation.connection'
  | 'bleng.operation.gatt'
  | 'bleng.operation.protocol'
  | 'bleng.operation.not_supported'
  | 'bleng.operation.backend'
  | 'bleng.operation.internal'
  | 'bleng.not_ready.backend_not_assembled'
  | 'bleng.not_ready.not_initialized'
  | 'bleng.not_ready.scan_not_active'
  | 'bleng.not_ready.connection_not_active'
  | 'bleng.not_ready.gatt_not_ready'
  | 'bleng.not_ready.subscription_not_active'
  | 'bleng.busy.scan'
  | 'bleng.busy.peripheral'
  | 'bleng.busy.gatt'
  | 'bleng.busy.operation'
  | 'bleng.busy.backend_slot_occupied'
  | 'bleng.resource_exhausted.pending_waiters'
  | 'bleng.resource_exhausted.submission_queue'
  | 'bleng.resource_exhausted.identifiers'
  | 'bleng.dispatch_rejected.not_supported'
  | 'bleng.dispatch_rejected.invalid_request'
  | 'bleng.dispatch_rejected.invalid_state'
  | 'bleng.dispatch_rejected.resource_exhausted'
  | 'bleng.dispatch_rejected.backend_unavailable'
  | 'bleng.dispatch_rejected.closed'
  | 'bleng.assembly.resource_busy'
  | 'bleng.cleanup.resource_busy'
  | 'central.already_started'
  | 'central.busy'
  | 'central.closed'
  | 'central.timeout'
  | 'central.unavailable'
  | 'central.resources_not_zero'
  | 'central.startup_cleanup_failed'
  | 'central.retirement_cleanup_failed'
  | 'central.platform_failure'
  | 'delivery.pull_busy'
  | 'delivery.busy'
  | 'delivery.detached'
  | 'delivery.start_failed'
  | 'delivery.owner_retired'
  | 'delivery.unavailable'
  | 'delivery.advertisement_overflow'
  | 'delivery.byte_overflow'
  | 'delivery.value_overflow'
  | 'delivery.snapshot_overflow'
  | 'delivery.presence_overflow'
  | 'delivery.stop_data_overflow'
  | 'delivery.pending_event_overflow'
  | 'adapter.owner_retired'
  | 'companion.presence_owner_retired'
  | 'bond_progress.overflow'
  | 'bond_progress.owner_retired'
  | 'bond_progress.connection_lost'
  | 'owner_uninitialized'
  | 'invalid_timeout'
  | 'invalid_mtu'
  | 'invalid_phy'
  | 'invalid_scan_options'
  | 'invalid_notification_mode'
  | 'invalid_value'
  | 'bridge_failure'
  | (string & {})

/** Classified in Rust; `message` is for display and must never drive control flow. */
export interface BlengFailureInfo {
  domain: BlengFailureDomain
  code: BlengErrorCode
  message: string
  platform?: BlengPlatformDetails
}

/**
 * The typed answer to one cancellation request.
 *
 * `requested` is the only value where a controller accepted the request (and the operation's own
 * terminal still follows). The other arms are answers, not failures: the operation was already
 * terminal, nothing of that kind was in flight, the capability cannot be cancelled, or the owner is
 * closing. A real fault rejects with `BlengOperationError` instead.
 */
export type BlengCancelOutcome =
  | 'requested'
  | 'alreadyTerminal'
  | 'notInFlight'
  | 'notCancellable'
  | 'ownerUnavailable'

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

/**
 * Options for a pull-lane `events()` async iterable.
 *
 * `timeoutMs` controls the internal per-pull idle poll budget (default 30 000 ms). Idle timeouts
 * (`bleng.timeout`) are retried transparently while the lane remains open.
 */
export interface BlengEventsOptions {
  /** Per-pull idle poll budget in milliseconds (defaults to 30 000 ms). */
  timeoutMs?: number | undefined
}

/**
 * One bounded, single-shot BLE operation returned by `begin*()`.
 *
 * Submitting a `begin*()` method creates a native reservation immediately; `wait()` consumes its
 * single terminal result (`T`) or rejects with `BlengOperationError`, and `cancel()` submits an
 * explicit cancellation request. Dropping the returned object or its `wait()` promise never
 * cancels native work, and a `cancel()` receipt records that a request was submitted rather than
 * local rollback.
 */
export interface BlengOperation<T> {
  /**
   * Waits up to `timeoutMs` (default 10 000 ms) for the single terminal result `T`, or rejects with
   * `BlengOperationError`.
   *
   * A caller timeout (`bleng.timeout`) ends only this wait; native work continues until it settles
   * or is explicitly cancelled.
   */
  wait(timeoutMs?: number): Promise<T>
  /**
   * Submits an explicit cancellation request for this operation.
   *
   * Resolves with the typed {@link BlengCancelOutcome} receipt (`requested`, `alreadyTerminal`,
   * `notInFlight`, `notCancellable`, or `ownerUnavailable`), or rejects with `BlengOperationError`
   * on a real transport/bridge fault.
   */
  cancel(): Promise<BlengCancelOutcome>
}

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

/** What the caller asks for. The platform decides which mode is actually used. */
export type BlengNotificationModeRequest =
  | 'platformDefault'
  | 'requireNotification'
  | 'requireIndication'

export type BlengNotificationMode = 'notification' | 'indication'

/**
 * One subscription's values.
 *
 * This is a stream, not a single-shot receipt: a slow consumer fails closed instead of losing a
 * value, so `nextEvent` (or `events()`) must be pulled to keep the subscription readable.
 */
export interface BlengSubscription {
  /**
   * Consumes the original enable result, resolving with the active notification mode when the
   * platform reports it (`undefined` otherwise), or rejecting with `BlengOperationError`.
   */
  waitUntilEnabled(timeoutMs?: number): Promise<BlengNotificationMode | undefined>
  /** Requests cancellation of the enable operation; does not roll back a completed subscription. */
  cancelEnable(): Promise<BlengCancelOutcome>
  /** At most one pending pull; rejects with `BlengOperationError` on timeout/fault. */
  nextEvent(timeoutMs?: number): Promise<BlengSubscriptionEvent>
  /**
   * Exposes this subscription's observation cursor as an `AsyncIterable` for `for await` loops.
   *
   * Idle timeouts (`bleng.timeout`) are retried transparently. Exiting the loop early calls
   * `detach()` only — call `beginDisable()` to disable notifications on the remote peer.
   */
  events(options?: BlengEventsOptions): AsyncIterable<BlengSubscriptionEvent>
  beginDisable(): BlengOperation<void>
  /** Ends observation only; the native subscription and an explicit disable stay independent. */
  detach(): void
  [Symbol.dispose](): void
}

export interface BlengSubscriptionValueEvent {
  kind: 'value'
  value: Uint8Array
}

export interface BlengSubscriptionEndedEvent {
  kind: 'ended'
  /** Reports `requested`, `connectionClosed`, `ownerClosed`, `overflowed` or `gattInvalidated`. */
  ended: BlengEnd
}

export type BlengSubscriptionEvent = BlengSubscriptionValueEvent | BlengSubscriptionEndedEvent
