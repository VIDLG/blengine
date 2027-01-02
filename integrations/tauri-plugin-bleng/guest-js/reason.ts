// Generated from integrations/react-native-bleng/src/reason.ts by `pixi run just binding::shared-js-update`. Do not edit.
import type { BlengErrorCode, BlengFailureInfo } from './bleng-types'

/**
 * Canonical stable failure codes for control-flow branching on `error.code`.
 *
 * Mirrors Rust's failure taxonomy across `@blengine/react-native` and `@blengine/tauri`.
 */
export const BLENG_ERROR_CODES = {
  TIMEOUT: 'bleng.timeout',
  CANCELLED: 'bleng.cancelled',
  CLOSED: 'bleng.closed',
  DISCONNECTED: 'bleng.disconnected',
  OPERATION_RESULT_CONSUMED: 'bleng.operation_result_consumed',
  TRANSPORT_FAULT: 'bleng.transport_fault',
  WORKER_STOPPED: 'bleng.worker_stopped',
  PERMISSION: 'bleng.operation.permission',
  ADAPTER_UNAVAILABLE: 'bleng.operation.adapter_unavailable',
  INVALID_STATE: 'bleng.operation.invalid_state',
  NOT_FOUND: 'bleng.operation.not_found',
  OPERATION_TIMEOUT: 'bleng.operation.timeout',
  OPERATION_CANCELLED: 'bleng.operation.cancelled',
  OPERATION_ABORTED: 'bleng.operation.operation_aborted',
  CONNECTION: 'bleng.operation.connection',
  GATT: 'bleng.operation.gatt',
  PROTOCOL: 'bleng.operation.protocol',
  OPERATION_NOT_SUPPORTED: 'bleng.operation.not_supported',
  BACKEND: 'bleng.operation.backend',
  INTERNAL: 'bleng.operation.internal',
  BACKEND_NOT_ASSEMBLED: 'bleng.not_ready.backend_not_assembled',
  NOT_INITIALIZED: 'bleng.not_ready.not_initialized',
  SCAN_NOT_ACTIVE: 'bleng.not_ready.scan_not_active',
  CONNECTION_NOT_ACTIVE: 'bleng.not_ready.connection_not_active',
  GATT_NOT_READY: 'bleng.not_ready.gatt_not_ready',
  SUBSCRIPTION_NOT_ACTIVE: 'bleng.not_ready.subscription_not_active',
  BUSY_SCAN: 'bleng.busy.scan',
  BUSY_PERIPHERAL: 'bleng.busy.peripheral',
  BUSY_GATT: 'bleng.busy.gatt',
  BUSY_OPERATION: 'bleng.busy.operation',
  BUSY_BACKEND_SLOT_OCCUPIED: 'bleng.busy.backend_slot_occupied',
  RESOURCE_EXHAUSTED_PENDING_WAITERS: 'bleng.resource_exhausted.pending_waiters',
  RESOURCE_EXHAUSTED_SUBMISSION_QUEUE: 'bleng.resource_exhausted.submission_queue',
  RESOURCE_EXHAUSTED_IDENTIFIERS: 'bleng.resource_exhausted.identifiers',
  NOT_SUPPORTED: 'bleng.dispatch_rejected.not_supported',
  DISPATCH_INVALID_REQUEST: 'bleng.dispatch_rejected.invalid_request',
  DISPATCH_INVALID_STATE: 'bleng.dispatch_rejected.invalid_state',
  DISPATCH_RESOURCE_EXHAUSTED: 'bleng.dispatch_rejected.resource_exhausted',
  BACKEND_UNAVAILABLE: 'bleng.dispatch_rejected.backend_unavailable',
  DISPATCH_CLOSED: 'bleng.dispatch_rejected.closed',
  ASSEMBLY_RESOURCE_BUSY: 'bleng.assembly.resource_busy',
  CLEANUP_RESOURCE_BUSY: 'bleng.cleanup.resource_busy',
  CENTRAL_ALREADY_STARTED: 'central.already_started',
  CENTRAL_BUSY: 'central.busy',
  CENTRAL_CLOSED: 'central.closed',
  CENTRAL_TIMEOUT: 'central.timeout',
  CENTRAL_UNAVAILABLE: 'central.unavailable',
  CENTRAL_RESOURCES_NOT_ZERO: 'central.resources_not_zero',
  CENTRAL_STARTUP_CLEANUP_FAILED: 'central.startup_cleanup_failed',
  CENTRAL_RETIREMENT_CLEANUP_FAILED: 'central.retirement_cleanup_failed',
  CENTRAL_PLATFORM_FAILURE: 'central.platform_failure',
  DELIVERY_PULL_BUSY: 'delivery.pull_busy',
  DELIVERY_BUSY: 'delivery.busy',
  DELIVERY_DETACHED: 'delivery.detached',
  DELIVERY_START_FAILED: 'delivery.start_failed',
  DELIVERY_OWNER_RETIRED: 'delivery.owner_retired',
  DELIVERY_UNAVAILABLE: 'delivery.unavailable',
  DELIVERY_ADVERTISEMENT_OVERFLOW: 'delivery.advertisement_overflow',
  DELIVERY_BYTE_OVERFLOW: 'delivery.byte_overflow',
  DELIVERY_VALUE_OVERFLOW: 'delivery.value_overflow',
  DELIVERY_SNAPSHOT_OVERFLOW: 'delivery.snapshot_overflow',
  DELIVERY_PRESENCE_OVERFLOW: 'delivery.presence_overflow',
  DELIVERY_STOP_DATA_OVERFLOW: 'delivery.stop_data_overflow',
  DELIVERY_PENDING_EVENT_OVERFLOW: 'delivery.pending_event_overflow',
  ADAPTER_OWNER_RETIRED: 'adapter.owner_retired',
  COMPANION_PRESENCE_OWNER_RETIRED: 'companion.presence_owner_retired',
  BOND_PROGRESS_OVERFLOW: 'bond_progress.overflow',
  BOND_PROGRESS_OWNER_RETIRED: 'bond_progress.owner_retired',
  BOND_PROGRESS_CONNECTION_LOST: 'bond_progress.connection_lost',
  OWNER_UNINITIALIZED: 'owner_uninitialized',
  INVALID_TIMEOUT: 'invalid_timeout',
  INVALID_MTU: 'invalid_mtu',
  INVALID_PHY: 'invalid_phy',
  INVALID_SCAN_OPTIONS: 'invalid_scan_options',
  INVALID_NOTIFICATION_MODE: 'invalid_notification_mode',
  INVALID_VALUE: 'invalid_value',
  BRIDGE_FAILURE: 'bridge_failure',
} as const satisfies Record<string, BlengErrorCode>

/**
 * Canonical, display-oriented reason for a stable failure `code`.
 *
 * This is derived, never a second taxonomy: `code` stays the only field safe for control flow,
 * and `reason` is a stable English sentence for logs and UI. It falls back to the native
 * `message` for any code this table does not know, so a newly added `code` still has a usable
 * display string without a release of this package.
 *
 * Codes are `path.suffix` (for example `bleng.dispatch_rejected.not_supported` or
 * `delivery.byte_overflow`). A full code is looked up first, then its last segment. The full-code
 * tier exists because two families can share a last segment with different meanings
 * (`central.busy` is not `delivery.busy`); the suffix tier keeps older and newly added family
 * members displayable without a release of this package. Every code uses snake_case across Rust
 * and the platform bridges.
 */
const REASONS: Readonly<Record<string, string>> = {
  // Dispatch / backend failures (`bleng.*`).
  not_supported: 'The platform does not support this operation.',
  permission: 'Bluetooth permission is missing or denied.',
  adapter_unavailable: 'The Bluetooth adapter is unavailable.',
  invalid_state: 'The operation is not valid in the current state.',
  invalid_request: 'The request was invalid.',
  not_found: 'The target was not found.',
  timeout: 'The operation timed out.',
  cancelled: 'The operation was cancelled.',
  operation_aborted: 'The platform aborted the operation.',
  connection: 'The connection failed or was lost.',
  gatt: 'A GATT operation failed.',
  protocol: 'The peer or platform reported a protocol error.',
  backend: 'The native backend failed.',
  internal: 'An internal error occurred.',
  closed: 'The engine is closed.',
  transport_fault: 'The transport failed.',
  worker_stopped: 'The runtime worker stopped.',
  resource_exhausted: 'A bounded resource is exhausted.',
  resource_busy: 'A bounded resource is busy.',
  backend_unavailable: 'The native backend is unavailable.',
  backend_assembly: 'The native backend failed to assemble.',
  backend_cleanup: 'The native backend failed to clean up.',
  invalid_configuration: 'The configuration is invalid.',
  contract_violation: 'The native backend broke its contract.',
  invalid_timeout: 'The timeout is not a valid bounded budget.',
  // Owner-level conditions share their last segment with another family, so they are keyed by the
  // full code: a suffix lookup would hand `central.busy` the delivery lane's sentence.
  'central.busy': 'Another lifecycle operation is already in progress on this central.',
  'central.closed': 'The central is closed; create and initialize a new owner to use Bluetooth again.',
  'central.unavailable':
    'The central is unavailable after an interrupted lifecycle operation.',
  // Admission (`bleng.busy.*`) is the only family whose last segment collides with the BLE
  // categories; every other member falls back to the native sentence, which already names the
  // busy resource.
  'bleng.busy.gatt': 'GATT discovery conflicts with pending work or an active subscription.',

  // Bridge-level codes.
  bridge_failure: 'The native bridge failed.',

  // Observation delivery failures (`delivery.*`). These are the codes the central emits
  // today, as the last segment of the stable dotted code; a lane cannot have two consumers, so
  // the refusals name which contract was broken.
  pull_busy: 'Another pull is already pending on this lane.',
  'delivery.busy': 'Another delivery consumer is still attached to this lane.',
  conflicting_source: 'This lane already has a different delivery source.',
  conflicting_start: 'Another start is already in flight for this lane.',
  unexpected_started: 'The platform reported a start this lane did not submit.',
  start_failed: 'The lane failed before its start was observed.',
  advertisement_overflow: 'The bounded advertisement buffer overflowed and ended the lane.',
  byte_overflow: 'The bounded byte buffer overflowed and ended the lane.',
  value_overflow: 'The bounded value buffer overflowed and ended the lane.',
  snapshot_overflow: 'The bounded snapshot buffer overflowed and ended the lane.',
  presence_overflow: 'The bounded presence buffer overflowed and ended the lane.',
  stop_data_overflow: 'The scan-stop payload overflowed and ended the lane.',
  pending_event_overflow: 'The pending event buffer overflowed and ended the lane.',
  owner_retired: 'The owner retired this lane.',
  detached: 'The lane was detached.',
  'delivery.unavailable': 'The lane is no longer available.',
}

/** The last `.`-separated segment of a stable failure code. */
function suffix(code: string): string {
  const index = code.lastIndexOf('.')
  return index < 0 ? code : code.slice(index + 1)
}

/**
 * A stable English sentence for a failure (accepting either {@link BlengFailureInfo} or a
 * `BlengOperationError`), or the native `message` when the code is unknown.
 *
 * ```ts
 * try {
 *   await connection.beginRequestMtu(247).wait(5_000)
 * } catch (error) {
 *   if (isBlengError(error)) console.log(error.code, error.reason)
 * }
 * ```
 */
export function failureReason(
  info: BlengFailureInfo | { readonly failure: BlengFailureInfo },
): string {
  const target = 'failure' in info ? info.failure : info
  return REASONS[target.code] ?? REASONS[suffix(target.code)] ?? target.message
}
