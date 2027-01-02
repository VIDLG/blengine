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
 * Open union preserving IDE autocomplete for every known stable code while staying
 * forward-compatible with codes introduced in newer native releases.
 */
export type BlengErrorCode =
  | 'bleng.timeout'
  | 'bleng.cancelled'
  | 'bleng.permission'
  | 'bleng.adapter_unavailable'
  | 'bleng.not_found'
  | 'bleng.connection'
  | 'bleng.gatt'
  | 'bleng.protocol'
  | 'bleng.invalid_state'
  | 'bleng.invalid_request'
  | 'bleng.operation_aborted'
  | 'bleng.closed'
  | 'bleng.resource_exhausted'
  | 'bleng.resource_busy'
  | 'bleng.backend'
  | 'bleng.internal'
  | 'bleng.busy.gatt'
  | 'bleng.dispatch_rejected.not_supported'
  | 'bleng.dispatch_rejected.invalid_request'
  | 'bleng.dispatch_rejected.invalid_state'
  | 'bleng.dispatch_rejected.backend_unavailable'
  | 'bleng.dispatch_rejected.closed'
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
  | 'delivery.owner_retired'
  | 'delivery.unavailable'
  | 'delivery.advertisement_overflow'
  | 'delivery.byte_overflow'
  | 'delivery.value_overflow'
  | 'delivery.snapshot_overflow'
  | 'delivery.presence_overflow'
  | 'adapter.owner_retired'
  | 'companion.presence_owner_retired'
  | 'bond_progress.overflow'
  | 'owner_uninitialized'
  | 'invalid_timeout'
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
