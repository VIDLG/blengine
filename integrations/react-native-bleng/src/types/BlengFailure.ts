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
