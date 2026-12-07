import '../generated/bleng_core.dart' as core;
import '../generated/bleng_ffi.dart' as ffi;

/// Maximum operation or observation timeout accepted by the FFI contract (24 hours).
const int maxTimeoutMs = 86400000;

/// Minimum ATT MTU accepted by the FFI contract.
const int minMtu = 23;

/// Maximum ATT MTU accepted by the FFI contract.
const int maxMtu = 517;

/// Structured failure projected from `bleng_core::OperationFailure` or lifecycle errors.
class BlengFailureInfo {
  const BlengFailureInfo({
    required this.domain,
    required this.code,
    required this.message,
    this.platform,
  });

  final core.FailureDomain domain;
  final String code;
  final String message;
  final core.PlatformErrorDetails? platform;

  Map<String, Object?> toJson() => <String, Object?>{
        'domain': domain.name,
        'code': code,
        'message': message,
        if (platform != null)
          'platform': <String, Object?>{
            'platform': platform!.platform.name,
            if (platform!.code != null) 'code': platform!.code,
            if (platform!.name != null) 'name': platform!.name,
            if (platform!.message != null) 'message': platform!.message,
            if (platform!.status != null) 'status': platform!.status,
            if (platform!.attCode != null) 'attCode': platform!.attCode,
          },
      };

  @override
  String toString() => 'BlengFailureInfo(${domain.name}/$code: $message)';
}

/// Exception thrown by submission/startup boundaries when an operation fails immediately.
class BlengOperationException implements Exception {
  const BlengOperationException(this.failure);

  final BlengFailureInfo failure;

  @override
  String toString() =>
      'BlengOperationException(${failure.domain.name}/${failure.code}: ${failure.message})';
}

/// Receipt returned by completion or cancellation boundaries that yield no payload.
class BlengReceipt {
  const BlengReceipt({this.outcome, this.failure});

  final core.CancelOutcome? outcome;
  final BlengFailureInfo? failure;

  bool get isOk => failure == null;
}

/// Unified stream/link termination reason matching the RN and Tauri surfaces.
enum BlengEndReason {
  requested,
  unrequested,
  systemSuspended,
  failed,
  ownerClosed,
  overflowed,
  connectionClosed,
  gattInvalidated,
  detached,
}

/// Terminal event on a scan, connection, adapter, companion, or notification lane.
class BlengEnd {
  const BlengEnd({required this.reason, this.failure});

  final BlengEndReason reason;
  final BlengFailureInfo? failure;
}

/// Validates a timeout in milliseconds against `[1, 86_400_000]`.
BlengFailureInfo? validateTimeoutMs(int timeoutMs) {
  if (timeoutMs < 1 || timeoutMs > maxTimeoutMs) {
    return const BlengFailureInfo(
      domain: core.FailureDomain.input,
      code: 'invalid_timeout',
      message: 'timeout must be an integer between 1 ms and 24 hours',
    );
  }
  return null;
}

/// Validates a requested MTU against `[23, 517]`.
BlengFailureInfo? validateMtu(int mtu) {
  if (mtu < minMtu || mtu > maxMtu) {
    return const BlengFailureInfo(
      domain: core.FailureDomain.input,
      code: 'invalid_mtu',
      message: 'mtu must be an integer between 23 and 517',
    );
  }
  return null;
}

BlengFailureInfo bridgeFailure(core.FailureDomain domain, String message) =>
    BlengFailureInfo(domain: domain, code: 'bridgeFailure', message: message);

BlengFailureInfo submissionUnavailable(String message) => BlengFailureInfo(
      domain: core.FailureDomain.lifecycle,
      code: 'submissionUnavailable',
      message: message,
    );

BlengFailureInfo laneUnavailable() =>
    submissionUnavailable('No started session is available.');

BlengFailureInfo adapterBridgeFailure() =>
    bridgeFailure(core.FailureDomain.delivery, 'Native adapter bridge failed.');

BlengFailureInfo toBlengFailureInfo(core.OperationFailure value) =>
    BlengFailureInfo(
      domain: value.domain,
      code: value.code,
      message: value.message,
      platform: value.platformDetails,
    );

BlengReceipt toCancelReceipt(core.CancelOutcome outcome) =>
    BlengReceipt(outcome: outcome);

BlengEndReason scanEndReasonOf(ffi.ForeignScanEndReason value) {
  switch (value) {
    case ffi.ForeignScanEndReason.requested:
      return BlengEndReason.requested;
    case ffi.ForeignScanEndReason.systemSuspended:
      return BlengEndReason.systemSuspended;
    case ffi.ForeignScanEndReason.failed:
      return BlengEndReason.failed;
    case ffi.ForeignScanEndReason.ownerClosed:
      return BlengEndReason.ownerClosed;
    case ffi.ForeignScanEndReason.overflow:
      return BlengEndReason.overflowed;
  }
}

BlengEnd toScanEnd(ffi.ForeignScanEnd value) => BlengEnd(
      reason: scanEndReasonOf(value.reason),
      failure: value.failure == null ? null : toBlengFailureInfo(value.failure!),
    );

BlengEnd toStreamEnd(ffi.ForeignStreamEndReason reason) => BlengEnd(
      reason: reason == ffi.ForeignStreamEndReason.ownerClosed
          ? BlengEndReason.ownerClosed
          : BlengEndReason.detached,
    );

BlengEnd toConnectionEnd(ffi.ForeignConnectionEnd value) {
  final BlengEndReason reason;
  switch (value.reason) {
    case core.ConnectionEndReason.requested:
      reason = BlengEndReason.requested;
    case core.ConnectionEndReason.unrequested:
      reason = BlengEndReason.unrequested;
    case core.ConnectionEndReason.ownerClosed:
      reason = BlengEndReason.ownerClosed;
  }
  return BlengEnd(
    reason: reason,
    failure: value.failure == null ? null : toBlengFailureInfo(value.failure!),
  );
}

BlengEndReason notificationEndReasonOf(ffi.ForeignNotificationEndReason value) {
  switch (value) {
    case ffi.ForeignNotificationEndReason.disabled:
      return BlengEndReason.requested;
    case ffi.ForeignNotificationEndReason.connectionClosed:
      return BlengEndReason.connectionClosed;
    case ffi.ForeignNotificationEndReason.ownerClosed:
      return BlengEndReason.ownerClosed;
    case ffi.ForeignNotificationEndReason.overflow:
      return BlengEndReason.overflowed;
    case ffi.ForeignNotificationEndReason.gattInvalidated:
      return BlengEndReason.gattInvalidated;
  }
}

/// Projects any `BlengFfiException`, `CentralFfiException`, or unexpected error into
/// `BlengFailureInfo`.
BlengFailureInfo toFfiFailure(Object error, String fallbackMessage) {
  if (error is ffi.OperationBlengFfiException) {
    return toBlengFailureInfo(error.failure);
  }
  if (error is ffi.CentralFfiException) {
    return toCentralFailure(error);
  }
  return bridgeFailure(core.FailureDomain.delivery, fallbackMessage);
}

/// Projects a central lifecycle exception into the canonical `central.*` error codes.
BlengFailureInfo toCentralFailure(Object error) {
  if (error is ffi.OperationBlengFfiException) {
    return toBlengFailureInfo(error.failure);
  }
  if (error is BlengOperationException) {
    return error.failure;
  }
  if (error is ffi.AlreadyStartedCentralFfiException) {
    return const BlengFailureInfo(
      domain: core.FailureDomain.lifecycle,
      code: 'central.already_started',
      message: 'Central has already started its initial session.',
    );
  }
  if (error is ffi.ClosedCentralFfiException) {
    return const BlengFailureInfo(
      domain: core.FailureDomain.lifecycle,
      code: 'central.closed',
      message: 'Central is closed.',
    );
  }
  if (error is ffi.ResourcesNotZeroCentralFfiException) {
    return const BlengFailureInfo(
      domain: core.FailureDomain.lifecycle,
      code: 'central.resources_not_zero',
      message: 'Native resources remained after retirement.',
    );
  }
  if (error is ffi.StartupCleanupCentralFfiException) {
    return BlengFailureInfo(
      domain: core.FailureDomain.lifecycle,
      code: 'central.startup_cleanup_failed',
      message:
          'Session startup failed: ${error.primary}; cleanup failed: ${error.cleanup}',
    );
  }
  if (error is ffi.RetirementCleanupCentralFfiException) {
    return BlengFailureInfo(
      domain: core.FailureDomain.lifecycle,
      code: 'central.retirement_cleanup_failed',
      message:
          'Owner retirement failed: ${error.primary}; additional failures: ${error.additional}',
    );
  }
  if (error is ffi.TimeoutCentralFfiException) {
    return BlengFailureInfo(
      domain: core.FailureDomain.lifecycle,
      code: 'central.timeout',
      message: error.detail,
    );
  }
  if (error is ffi.BusyCentralFfiException) {
    return const BlengFailureInfo(
      domain: core.FailureDomain.lifecycle,
      code: 'central.busy',
      message: 'Central operation is already in progress.',
    );
  }
  if (error is ffi.PlatformCentralFfiException) {
    return BlengFailureInfo(
      domain: core.FailureDomain.lifecycle,
      code: 'central.platform_failure',
      message: error.detail,
    );
  }
  return bridgeFailure(core.FailureDomain.lifecycle, error.toString());
}
