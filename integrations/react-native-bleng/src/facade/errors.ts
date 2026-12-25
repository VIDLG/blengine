import type { BlengEnd, BlengEndReason } from '../types/BlengEnd'
import type {
  BlengCancelOutcome,
  BlengFailureDomain,
  BlengFailureInfo,
  BlengPlatform,
  BlengPlatformDetails,
} from '../types/BlengFailure'
import {
  CancelOutcome,
  ConnectionEndReason,
  FailureDomain,
  Platform,
} from '../generated/bleng_core'
import type { OperationFailure } from '../generated/bleng_core'
import {
  BlengFfiError_Tags,
  CentralFfiError_Tags,
  ForeignScanEndReason,
  ForeignStreamEndReason,
} from '../generated/bleng_ffi'
import type {
  BlengFfiError,
  CentralFfiError,
  ForeignConnectionEnd,
  ForeignScanEnd,
} from '../generated/bleng_ffi'
import { BlengOperationError, DEFAULT_OPERATION_TIMEOUT_MS } from '../operation'
import { validateOptionalDuration } from '../shared-js'

/**
 * Mechanical projection of the generated ubrn error surface onto the public `src/types/` shapes.
 *
 * Every enum is imported directly from `bleng_core` / `bleng_ffi` — zero hand-coded numeric
 * discriminant tables.
 */

function domainOf(value: FailureDomain): BlengFailureDomain {
  switch (value) {
    case FailureDomain.Input:
      return 'input'
    case FailureDomain.Submission:
      return 'submission'
    case FailureDomain.Operation:
      return 'operation'
    case FailureDomain.Observation:
      return 'observation'
    case FailureDomain.Delivery:
      return 'delivery'
    case FailureDomain.Lifecycle:
      return 'lifecycle'
    default:
      return 'lifecycle'
  }
}

function platformNameOf(value: Platform): BlengPlatform {
  switch (value) {
    case Platform.Windows:
      return 'windows'
    case Platform.Android:
      return 'android'
    case Platform.Apple:
      return 'apple'
    case Platform.Linux:
      return 'linux'
    case Platform.Test:
      return 'test'
    default:
      return 'unknown'
  }
}

export function toCancelOutcome(value: CancelOutcome): BlengCancelOutcome {
  switch (value) {
    case CancelOutcome.Requested:
      return 'requested'
    case CancelOutcome.AlreadyTerminal:
      return 'alreadyTerminal'
    case CancelOutcome.NotInFlight:
      return 'notInFlight'
    case CancelOutcome.NotCancellable:
      return 'notCancellable'
    case CancelOutcome.OwnerUnavailable:
      return 'ownerUnavailable'
    default:
      return 'notInFlight'
  }
}

function scanEndReasonOf(value: ForeignScanEndReason): BlengEndReason {
  switch (value) {
    case ForeignScanEndReason.Requested:
      return 'requested'
    case ForeignScanEndReason.SystemSuspended:
      return 'systemSuspended'
    case ForeignScanEndReason.Failed:
      return 'failed'
    case ForeignScanEndReason.OwnerClosed:
      return 'ownerClosed'
    case ForeignScanEndReason.Overflow:
      return 'overflowed'
    default:
      return 'failed'
  }
}

const CENTRAL_TAGS: ReadonlySet<string> = new Set<string>(
  Object.values(CentralFfiError_Tags),
)

export function resolveTimeoutMs(timeoutMs?: number): number {
  return validateOptionalDuration(timeoutMs, 'timeout', BlengOperationError) ?? DEFAULT_OPERATION_TIMEOUT_MS
}

export function bridgeFailure(domain: BlengFailureDomain, message: string): BlengFailureInfo {
  return { domain, code: 'bridge_failure', message }
}

export function centralClosedFailure(
  message = 'Central is closed; create and initialize a new owner to use the radio again.',
): BlengFailureInfo {
  return { domain: 'lifecycle', code: 'central.closed', message }
}

export function adapterBridgeFailure(): BlengFailureInfo {
  return bridgeFailure('delivery', 'Native adapter bridge failed.')
}

export function toBlengFailureInfo(value: OperationFailure): BlengFailureInfo {
  const platform = value.platformDetails
  return {
    domain: domainOf(value.domain),
    code: value.code,
    message: value.message,
    platform: platform === undefined ? undefined : toPlatformDetails(platform),
  }
}

function toPlatformDetails(
  value: NonNullable<OperationFailure['platformDetails']>,
): BlengPlatformDetails {
  return {
    platform: platformNameOf(value.platform),
    code: value.code,
    name: value.name,
    message: value.message,
    status: value.status,
    attCode: value.attCode,
  }
}

export function toScanEnd(value: ForeignScanEnd): BlengEnd {
  return {
    reason: scanEndReasonOf(value.reason),
    failure: value.failure === undefined ? undefined : toBlengFailureInfo(value.failure),
  }
}

export function toStreamEnd(reason: ForeignStreamEndReason): BlengEnd {
  return {
    reason: reason === ForeignStreamEndReason.OwnerClosed ? 'ownerClosed' : 'detached',
  }
}

export function toConnectionEnd(value: ForeignConnectionEnd): BlengEnd {
  let reason: BlengEndReason
  switch (value.reason) {
    case ConnectionEndReason.Requested:
      reason = 'requested'
      break
    case ConnectionEndReason.Unrequested:
      reason = 'unrequested'
      break
    case ConnectionEndReason.OwnerClosed:
      reason = 'ownerClosed'
      break
    default:
      reason = 'ownerClosed'
      break
  }
  return {
    reason,
    failure: value.failure === undefined ? undefined : toBlengFailureInfo(value.failure),
  }
}

/**
 * Extracts a structured `BlengFailureInfo` from any thrown `BlengFfiError`, `CentralFfiError`,
 * or unexpected native exception.
 */
export function toFfiFailure(error: unknown, fallbackMessage: string): BlengFailureInfo {
  const ffi = asFfiError(error)
  if (ffi !== undefined) {
    return toBlengFailureInfo(ffi.inner.failure)
  }
  const central = asCentralError(error)
  if (central !== undefined) {
    return toCentralFailure(central)
  }
  return bridgeFailure('delivery', fallbackMessage)
}

export function toCentralFailure(error: unknown): BlengFailureInfo {
  const ffi = asFfiError(error)
  if (ffi !== undefined) {
    return toBlengFailureInfo(ffi.inner.failure)
  }
  const value = asCentralError(error)
  if (value === undefined) {
    return bridgeFailure('lifecycle', messageOf(error))
  }
  switch (value.tag) {
    case CentralFfiError_Tags.AlreadyStarted:
      return {
        domain: 'lifecycle',
        code: 'central.already_started',
        message: 'Central has already started its initial session.',
      }
    case CentralFfiError_Tags.Closed:
      return {
        domain: 'lifecycle',
        code: 'central.closed',
        message: 'Central is closed.',
      }
    case CentralFfiError_Tags.ResourcesNotZero: {
      const detail = value.inner.resources
        .map((resource) => `${resource.name}=${resource.count}`)
        .join(', ')
      return {
        domain: 'lifecycle',
        code: 'central.resources_not_zero',
        message:
          detail.length === 0
            ? 'Native resources remained after retirement.'
            : `Native resources remained after retirement: ${detail}.`,
      }
    }
    case CentralFfiError_Tags.StartupCleanup:
      return {
        domain: 'lifecycle',
        code: 'central.startup_cleanup_failed',
        message: `Session startup failed: ${value.inner.primary}; cleanup failed: ${value.inner.cleanup}`,
      }
    case CentralFfiError_Tags.RetirementCleanup:
      return {
        domain: 'lifecycle',
        code: 'central.retirement_cleanup_failed',
        message: `Owner retirement failed: ${value.inner.primary}; additional failures: ${value.inner.additional}`,
      }
    case CentralFfiError_Tags.Timeout:
      return { domain: 'lifecycle', code: 'central.timeout', message: value.inner.detail }
    case CentralFfiError_Tags.Busy:
      return {
        domain: 'lifecycle',
        code: 'central.busy',
        message: 'Central operation is already in progress.',
      }
    case CentralFfiError_Tags.Platform:
      return {
        domain: 'lifecycle',
        code: 'central.platform_failure',
        message: value.inner.detail,
      }
  }
}

function asFfiError(value: unknown): BlengFfiError | undefined {
  if (value === null || typeof value !== 'object') {
    return undefined
  }
  const candidate = value as { tag?: unknown; inner?: { failure?: unknown } }
  if (
    candidate.tag === BlengFfiError_Tags.Operation
    && candidate.inner !== undefined
    && candidate.inner !== null
    && typeof candidate.inner.failure === 'object'
    && candidate.inner.failure !== null
  ) {
    return value as BlengFfiError
  }
  return undefined
}

function asCentralError(value: unknown): CentralFfiError | undefined {
  if (value === null || typeof value !== 'object') {
    return undefined
  }
  const tag = (value as { tag?: unknown }).tag
  return typeof tag === 'string' && CENTRAL_TAGS.has(tag)
    ? (value as CentralFfiError)
    : undefined
}

function messageOf(value: unknown): string {
  if (value instanceof Error) {
    return value.message
  }
  return 'Native central bridge failed.'
}
