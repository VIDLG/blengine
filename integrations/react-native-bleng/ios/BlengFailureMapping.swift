import BleHubUniFfi
import Foundation
import NitroModules

/// The one native projection of Rust's operation failure. Scan and connection views classify the
/// same failure with this code instead of keeping a second mapping.
enum BlengFailureMapping {
  static func bridgeFailure(domain: BlengFailureDomain, message: String) -> BlengFailureInfo {
    BlengFailureInfo(domain: domain, code: "bridgeFailure", message: message, platform: nil)
  }

  /// The one classification of a supervisor boundary error. `Timeout` keeps its own stable code so
  /// callers can distinguish a bounded owner-assembly wait from a genuine platform failure.
  static func supervisorFailure(_ value: SupervisorFfiError) -> BlengFailureInfo {
    switch value {
    case .InvalidContext(let detail):
      return BlengFailureInfo(
        domain: .input, code: "bleng.invalid_request.context", message: detail, platform: nil)
    case .InvalidConfiguration(let detail):
      return BlengFailureInfo(
        domain: .input, code: "bleng.invalid_request.configuration", message: detail, platform: nil)
    case .NoActiveContext:
      return BlengFailureInfo(
        domain: .lifecycle, code: "submissionUnavailable",
        message: "Supervisor has no active owner context.", platform: nil)
    case .AlreadyActive:
      return BlengFailureInfo(
        domain: .lifecycle, code: "supervisor.already_active",
        message: "Supervisor already has an active session.", platform: nil)
    case .AlreadyStarted:
      return BlengFailureInfo(
        domain: .lifecycle, code: "supervisor.already_started",
        message: "Supervisor has already started its initial session.", platform: nil)
    case .ContextMismatch:
      return BlengFailureInfo(
        domain: .lifecycle, code: "supervisor.context_mismatch",
        message: "Platform session context does not match the requested context.", platform: nil)
    case .MissingResource(let resource):
      return BlengFailureInfo(
        domain: .lifecycle, code: "supervisor.missing_resource",
        message: "Required resource is missing from the retirement snapshot: \(resource)", platform: nil)
    case .ResourcesNotZero:
      return BlengFailureInfo(
        domain: .lifecycle, code: "supervisor.resources_not_zero",
        message: "Native resources remained after retirement.", platform: nil)
    case .StartupCleanup(let primary, let cleanup):
      return BlengFailureInfo(
        domain: .lifecycle, code: "supervisor.startup_cleanup_failed",
        message: "Session startup failed: \(primary); cleanup failed: \(cleanup)", platform: nil)
    case .RetirementCleanup(let primary, let additional):
      return BlengFailureInfo(
        domain: .lifecycle, code: "supervisor.retirement_cleanup_failed",
        message: "Owner retirement failed: \(primary); additional failures: \(additional)",
        platform: nil)
    case .RecoveryNotPending(let action):
      return BlengFailureInfo(
        domain: .lifecycle, code: "supervisor.recovery_not_pending",
        message: "Recovery action is not pending: \(action)", platform: nil)
    case .RecoveryNotPlatform(let action):
      return BlengFailureInfo(
        domain: .lifecycle, code: "supervisor.recovery_not_platform",
        message: "Recovery action is not executable by the platform session: \(action)", platform: nil)
    case .RecoveryTargetMissing(let action):
      return BlengFailureInfo(
        domain: .input, code: "bleng.invalid_request.recovery_target_missing",
        message: "Recovery target is required for action: \(action)", platform: nil)
    case .InvalidRecoveryTarget(let detail):
      return BlengFailureInfo(
        domain: .input, code: "bleng.invalid_request.invalid_recovery_target",
        message: detail, platform: nil)
    case .RecoverySequenceMismatch(let expected, let received):
      return BlengFailureInfo(
        domain: .lifecycle, code: "supervisor.recovery_sequence_mismatch",
        message: "Recovery action sequence mismatch: expected \(expected), received \(received)",
        platform: nil)
    case .RecoveryRejected(let reason, let detail):
      return BlengFailureInfo(
        domain: .input, code: "bleng.invalid_request.recovery_rejected.\(reason)",
        message: detail, platform: nil)
    case .Timeout(let detail):
      return BlengFailureInfo(domain: .lifecycle, code: "bleng.timeout", message: detail, platform: nil)
    case .Busy:
      return BlengFailureInfo(
        domain: .lifecycle, code: "supervisor.busy",
        message: "Supervisor operation is already in progress.", platform: nil)
    case .Platform(let detail):
      return BlengFailureInfo(domain: .lifecycle, code: "bridgeFailure", message: detail, platform: nil)
    }
  }

  static func failure(_ value: ForeignOperationFailure) -> BlengFailureInfo {
    let domain: BlengFailureDomain
    switch value.domain {
    case .input: domain = .input
    case .submission: domain = .submission
    case .operation: domain = .operation
    case .observation: domain = .observation
    case .delivery: domain = .delivery
    case .lifecycle: domain = .lifecycle
    }
    return BlengFailureInfo(
      domain: domain,
      code: value.code,
      message: value.message,
      platform: value.platformDetails.map(platformDetails)
    )
  }

  static func command(_ value: ForeignOperationCommandResult) -> BlengReceipt {
    BlengReceipt(failure: value.failure.map(failure), outcome: nil)
  }

  /// The typed answer to a cancellation request. `requested` is the only arm that means a
  /// controller accepted it; the rest are answers, and `failed` is the only real fault.
  static func cancel(_ value: ForeignCancelResult) -> BlengReceipt {
    switch value {
    case let .outcome(outcome):
      return BlengReceipt(failure: nil, outcome: cancelOutcome(outcome))
    case let .failed(failure):
      return BlengReceipt(failure: self.failure(failure), outcome: nil)
    }
  }

  private static func cancelOutcome(_ value: CancelOutcome) -> BlengCancelOutcome {
    switch value {
    case .requested: return .requested
    case .alreadyTerminal: return .alreadyterminal
    case .notInFlight: return .notinflight
    case .notCancellable: return .notcancellable
    case .ownerUnavailable: return .ownerunavailable
    }
  }

  private static func platform(_ value: Platform) -> String {
    switch value {
    case .apple: return "apple"
    case .android: return "android"
    case .windows: return "windows"
    case .linux: return "linux"
    case .test: return "test"
    }
  }

  private static func platformDetails(_ value: PlatformErrorDetails) -> BlengPlatformDetails {
    BlengPlatformDetails(
      platform: platform(value.platform), code: value.code, name: value.name, message: value.message,
      status: value.status.map { Double($0) }, attCode: value.attCode.map { Double($0) }
    )
  }
}

/// Resolves a bridge Promise from one Rust operation result; never invents a native outcome.
func blengPromise<Value>(_ action: @escaping () async -> Value) -> Promise<Value> {
  let promise = Promise<Value>()
  Task {
    promise.resolve(withResult: await action())
  }
  return promise
}
