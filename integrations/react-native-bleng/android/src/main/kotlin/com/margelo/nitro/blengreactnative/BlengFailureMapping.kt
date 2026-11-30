package com.margelo.nitro.blengreactnative

import dev.blehub.Platform
import dev.blehub.PlatformErrorDetails
import dev.blehub.CancelOutcome
import dev.bleng_supervisor.ForeignCancelResult
import dev.bleng_supervisor.ForeignOperationCommandResult
import dev.bleng_supervisor.ForeignOperationFailure
import dev.bleng_supervisor.ForeignOperationFailureDomain
import dev.bleng_supervisor.SupervisorFfiException

/**
 * The one native projection of Rust's operation failure. Scan and connection views classify the
 * same failure with this code instead of keeping a second mapping.
 */
internal object BlengFailureMapping {
    fun bridgeFailure(domain: BlengFailureDomain, message: String) = BlengFailureInfo(
        domain = domain,
        code = "bridgeFailure",
        message = message,
        platform = null,
    )

    /**
     * The one classification of a supervisor boundary error. [Timeout] keeps its own stable code so
     * callers can distinguish a bounded owner-assembly wait from a genuine platform failure.
     */
    fun supervisorFailure(value: SupervisorFfiException) = when (value) {
        is SupervisorFfiException.InvalidContext -> BlengFailureInfo(
            domain = BlengFailureDomain.INPUT,
            code = "bleng.invalid_request.context",
            message = value.detail,
            platform = null,
        )

        is SupervisorFfiException.InvalidConfiguration -> BlengFailureInfo(
            domain = BlengFailureDomain.INPUT,
            code = "bleng.invalid_request.configuration",
            message = value.detail,
            platform = null,
        )

        is SupervisorFfiException.NoActiveContext -> BlengFailureInfo(
            domain = BlengFailureDomain.LIFECYCLE,
            code = "submissionUnavailable",
            message = "Supervisor has no active owner context.",
            platform = null,
        )

        is SupervisorFfiException.AlreadyActive -> BlengFailureInfo(
            domain = BlengFailureDomain.LIFECYCLE,
            code = "supervisor.already_active",
            message = "Supervisor already has an active session.",
            platform = null,
        )

        is SupervisorFfiException.AlreadyStarted -> BlengFailureInfo(
            domain = BlengFailureDomain.LIFECYCLE,
            code = "supervisor.already_started",
            message = "Supervisor has already started its initial session.",
            platform = null,
        )

        is SupervisorFfiException.ContextMismatch -> BlengFailureInfo(
            domain = BlengFailureDomain.LIFECYCLE,
            code = "supervisor.context_mismatch",
            message = "Platform session context does not match the requested context.",
            platform = null,
        )

        is SupervisorFfiException.MissingResource -> BlengFailureInfo(
            domain = BlengFailureDomain.LIFECYCLE,
            code = "supervisor.missing_resource",
            message = "Required resource is missing from the retirement snapshot: ${value.resource}",
            platform = null,
        )

        is SupervisorFfiException.ResourcesNotZero -> BlengFailureInfo(
            domain = BlengFailureDomain.LIFECYCLE,
            code = "supervisor.resources_not_zero",
            message = "Native resources remained after retirement.",
            platform = null,
        )

        is SupervisorFfiException.StartupCleanup -> BlengFailureInfo(
            domain = BlengFailureDomain.LIFECYCLE,
            code = "supervisor.startup_cleanup_failed",
            message = "Session startup failed: ${value.primary}; cleanup failed: ${value.cleanup}",
            platform = null,
        )

        is SupervisorFfiException.RetirementCleanup -> BlengFailureInfo(
            domain = BlengFailureDomain.LIFECYCLE,
            code = "supervisor.retirement_cleanup_failed",
            message = "Owner retirement failed: ${value.primary}; additional failures: " +
                    value.additional,
            platform = null,
        )

        is SupervisorFfiException.RecoveryNotPending -> BlengFailureInfo(
            domain = BlengFailureDomain.LIFECYCLE,
            code = "supervisor.recovery_not_pending",
            message = "Recovery action is not pending: ${value.action}",
            platform = null,
        )

        is SupervisorFfiException.RecoveryNotPlatform -> BlengFailureInfo(
            domain = BlengFailureDomain.LIFECYCLE,
            code = "supervisor.recovery_not_platform",
            message = "Recovery action is not executable by the platform session: ${value.action}",
            platform = null,
        )

        is SupervisorFfiException.RecoveryTargetMissing -> BlengFailureInfo(
            domain = BlengFailureDomain.INPUT,
            code = "bleng.invalid_request.recovery_target_missing",
            message = "Recovery target is required for action: ${value.action}",
            platform = null,
        )

        is SupervisorFfiException.InvalidRecoveryTarget -> BlengFailureInfo(
            domain = BlengFailureDomain.INPUT,
            code = "bleng.invalid_request.invalid_recovery_target",
            message = value.detail,
            platform = null,
        )

        is SupervisorFfiException.RecoverySequenceMismatch -> BlengFailureInfo(
            domain = BlengFailureDomain.LIFECYCLE,
            code = "supervisor.recovery_sequence_mismatch",
            message = "Recovery action sequence mismatch: expected ${value.expected}, " +
                    "received ${value.received}",
            platform = null,
        )

        is SupervisorFfiException.RecoveryRejected -> BlengFailureInfo(
            domain = BlengFailureDomain.INPUT,
            code = "bleng.invalid_request.recovery_rejected.${value.reason}",
            message = value.detail,
            platform = null,
        )

        is SupervisorFfiException.Timeout -> BlengFailureInfo(
            domain = BlengFailureDomain.LIFECYCLE,
            code = "bleng.timeout",
            message = value.detail,
            platform = null,
        )

        is SupervisorFfiException.Busy -> BlengFailureInfo(
            domain = BlengFailureDomain.LIFECYCLE,
            code = "supervisor.busy",
            message = "Supervisor operation is already in progress.",
            platform = null,
        )

        is SupervisorFfiException.Platform -> BlengFailureInfo(
            domain = BlengFailureDomain.LIFECYCLE,
            code = "bridgeFailure",
            message = value.detail,
            platform = null,
        )
    }

    fun failure(value: ForeignOperationFailure) = BlengFailureInfo(
        domain = when (value.domain) {
            ForeignOperationFailureDomain.INPUT -> BlengFailureDomain.INPUT
            ForeignOperationFailureDomain.SUBMISSION -> BlengFailureDomain.SUBMISSION
            ForeignOperationFailureDomain.OPERATION -> BlengFailureDomain.OPERATION
            ForeignOperationFailureDomain.OBSERVATION -> BlengFailureDomain.OBSERVATION
            ForeignOperationFailureDomain.DELIVERY -> BlengFailureDomain.DELIVERY
            ForeignOperationFailureDomain.LIFECYCLE -> BlengFailureDomain.LIFECYCLE
        },
        code = value.code,
        message = value.message,
        platform = value.platformDetails?.let(::platformDetails),
    )

    fun command(value: ForeignOperationCommandResult) = BlengReceipt(
        value.failure?.let(::failure),
        null,
    )

    /**
     * The typed answer to a cancellation request. [BlengCancelOutcome.REQUESTED] is the only arm
     * that means a controller accepted it; the rest are answers, and a real fault arrives through
     * the failure arm instead.
     */
    fun cancel(value: ForeignCancelResult) = when (value) {
        is ForeignCancelResult.Outcome -> BlengReceipt(
            null,
            when (value.outcome) {
                CancelOutcome.REQUESTED -> BlengCancelOutcome.REQUESTED
                CancelOutcome.ALREADY_TERMINAL -> BlengCancelOutcome.ALREADYTERMINAL
                CancelOutcome.NOT_IN_FLIGHT -> BlengCancelOutcome.NOTINFLIGHT
                CancelOutcome.NOT_CANCELLABLE -> BlengCancelOutcome.NOTCANCELLABLE
                CancelOutcome.OWNER_UNAVAILABLE -> BlengCancelOutcome.OWNERUNAVAILABLE
            },
        )

        is ForeignCancelResult.Failed -> BlengReceipt(failure(value.failure), null)
    }

    private fun platform(value: Platform): String = when (value) {
        Platform.APPLE -> "apple"
        Platform.ANDROID -> "android"
        Platform.WINDOWS -> "windows"
        Platform.LINUX -> "linux"
        Platform.TEST -> "test"
    }

    private fun platformDetails(value: PlatformErrorDetails) = BlengPlatformDetails(
        platform = platform(value.platform),
        code = value.code,
        name = value.name,
        message = value.message,
        status = value.status?.toDouble(),
        attCode = value.attCode?.toDouble(),
    )
}
