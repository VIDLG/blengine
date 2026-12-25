import 'dart:async';
import 'dart:collection';

import '../generated/bleng_core.dart' as core;
import '../generated/bleng_ffi.dart' as ffi;

/// Maximum operation or observation timeout accepted by the FFI contract (24 hours).
const int maxTimeoutMs = 86400000;

/// Default timeout used when a caller omits an explicit [Duration] on `wait` or `nextEvent`.
const Duration defaultOperationTimeout = Duration(seconds: 10);

/// Default per-pull idle timeout used internally by `events()` streams.
const Duration defaultStreamPollTimeout = Duration(seconds: 30);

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

  /// Whether this failure represents an idle/operation timeout (`bleng.timeout`).
  bool get isTimeout => code == 'bleng.timeout';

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

/// Exception thrown by BLEngine operations, submissions, and lifecycle boundaries.
class BlengOperationException implements Exception {
  const BlengOperationException(this.failure);

  final BlengFailureInfo failure;

  /// Convenience alias for [BlengFailureInfo.isTimeout].
  bool get isTimeout => failure.isTimeout;

  @override
  String toString() =>
      'BlengOperationException(${failure.domain.name}/${failure.code}: ${failure.message})';
}

/// A submitted asynchronous BLE operation with bounded [wait] and independent [cancel].
///
/// [wait] consumes the single terminal result. A caller deadline permits another wait.
/// [cancel] only requests cancellation and returns the platform's typed [core.CancelOutcome];
/// cancellation never rolls back an already-completed remote effect.
class BlengOperation<T> {
  BlengOperation({
    required Future<T> Function(int timeoutMs) wait,
    required Future<core.CancelOutcome> Function() cancel,
    required String bridgeMessage,
  }) : _wait = wait,
       _cancel = cancel,
       _bridgeMessage = bridgeMessage;

  final Future<T> Function(int timeoutMs) _wait;
  final Future<core.CancelOutcome> Function() _cancel;
  final String _bridgeMessage;

  /// Waits up to [timeout] for the operation's terminal result.
  Future<T> wait([Duration timeout = defaultOperationTimeout]) async {
    final timeoutMs = durationToTimeoutMs(timeout);
    try {
      return await _wait(timeoutMs);
    } on BlengOperationException {
      rethrow;
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _bridgeMessage));
    }
  }

  /// Requests cancellation and resolves with the platform's [core.CancelOutcome].
  Future<core.CancelOutcome> cancel() async {
    try {
      return await _cancel();
    } on BlengOperationException {
      rethrow;
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _bridgeMessage));
    }
  }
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

const _invalidTimeout = BlengFailureInfo(
  domain: core.FailureDomain.input,
  code: 'invalid_timeout',
  message: 'timeout must be an integer between 1 ms and 24 hours',
);

/// Validates a timeout in milliseconds against `[1, 86_400_000]`.
BlengFailureInfo? validateTimeoutMs(int timeoutMs) {
  if (timeoutMs < 1 || timeoutMs > maxTimeoutMs) {
    return _invalidTimeout;
  }
  return null;
}

/// Rejects fractional milliseconds before [Duration.inMilliseconds] truncates them.
int durationToTimeoutMs(Duration timeout) {
  if (timeout.inMicroseconds % Duration.microsecondsPerMillisecond != 0) {
    throw const BlengOperationException(_invalidTimeout);
  }
  final ms = timeout.inMilliseconds;
  final invalid = validateTimeoutMs(ms);
  if (invalid != null) {
    throw BlengOperationException(invalid);
  }
  return ms;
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

/// Validates a requested PHY preference so both TX and RX masks enable at least one PHY.
BlengFailureInfo? validatePhyPreference(core.PhyPreference preference) {
  if (!preference.tx.le1m && !preference.tx.le2m && !preference.tx.leCoded) {
    return const BlengFailureInfo(
      domain: core.FailureDomain.input,
      code: 'invalid_phy',
      message: 'tx phy mask must enable at least one PHY',
    );
  }
  if (!preference.rx.le1m && !preference.rx.le2m && !preference.rx.leCoded) {
    return const BlengFailureInfo(
      domain: core.FailureDomain.input,
      code: 'invalid_phy',
      message: 'rx phy mask must enable at least one PHY',
    );
  }
  return null;
}

/// Shared by direct pulls and stream listeners on one facade cursor.
final class LanePullGuard {
  LanePullGuard(this._message);

  final String _message;
  bool _pending = false;

  void acquire() {
    if (_pending) {
      throw BlengOperationException(
        BlengFailureInfo(
          domain: core.FailureDomain.delivery,
          code: 'delivery.pull_busy',
          message: _message,
        ),
      );
    }
    _pending = true;
  }

  void release() => _pending = false;
}

/// Shared single-consumer batched pull cursor for scan and notification lanes.
///
/// Draining bursts in one FFI crossing prevents a briefly busy Dart isolate from overflowing the
/// Rust lane, while preserving terminal events across concurrent owner close and guarding against
/// overlapping pulls or post-detach delivery.
final class BatchedPullCursor<TRawBatch, TEvent, TEnded extends TEvent> {
  BatchedPullCursor({
    required String detachedMessage,
    required String busyMessage,
    required String bridgeMessage,
    required bool Function() isOwnerAvailable,
    required TEvent Function() ownerClosedEvent,
    required Future<TRawBatch> Function(int timeoutMs) pullRawBatch,
    required List<TEvent> Function(TRawBatch batch) decodeBatch,
    required void Function() detachNative,
  })  : _detachedMessage = detachedMessage,
        _bridgeMessage = bridgeMessage,
        _isOwnerAvailable = isOwnerAvailable,
        _ownerClosedEvent = ownerClosedEvent,
        _pullRawBatch = pullRawBatch,
        _decodeBatch = decodeBatch,
        _detachNative = detachNative,
        _guard = LanePullGuard(busyMessage);

  final String _detachedMessage;
  final String _bridgeMessage;
  final bool Function() _isOwnerAvailable;
  final TEvent Function() _ownerClosedEvent;
  final Future<TRawBatch> Function(int timeoutMs) _pullRawBatch;
  final List<TEvent> Function(TRawBatch batch) _decodeBatch;
  final void Function() _detachNative;

  final Queue<TEvent> _buffered = Queue<TEvent>();
  TEnded? _retainedTerminal;
  bool _detached = false;
  final LanePullGuard _guard;

  Future<TEvent> nextEvent([
    Duration timeout = defaultOperationTimeout,
  ]) async {
    final timeoutMs = durationToTimeoutMs(timeout);
    if (_detached) {
      throw _detachedException();
    }
    // Acquire the single-pull guard first so a concurrent caller cannot mutate `_buffered`.
    _guard.acquire();
    try {
      if (!_isOwnerAvailable()) {
        final terminal =
            _retainedTerminal ?? _buffered.whereType<TEnded>().firstOrNull;
        _buffered.clear();
        if (terminal != null) {
          _retainedTerminal = terminal;
          return terminal;
        }
        return _ownerClosedEvent();
      }
      if (_buffered.isNotEmpty) {
        final ready = _buffered.removeFirst();
        if (ready is TEnded) {
          _retainedTerminal = ready;
        }
        return ready;
      }
      final batch = await _pullRawBatch(timeoutMs);
      if (_detached) {
        _buffered.clear();
        throw _detachedException();
      }
      final items = _decodeBatch(batch);
      if (!_isOwnerAvailable()) {
        final terminal =
            _retainedTerminal ?? items.whereType<TEnded>().firstOrNull;
        _buffered.clear();
        if (terminal != null) {
          _retainedTerminal = terminal;
          return terminal;
        }
        return _ownerClosedEvent();
      }
      final first = items.first;
      for (var i = 1; i < items.length; i++) {
        _buffered.addLast(items[i]);
      }
      if (first is TEnded) {
        _retainedTerminal = first;
      }
      return first;
    } on BlengOperationException {
      rethrow;
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _bridgeMessage));
    } finally {
      _guard.release();
    }
  }

  Stream<TEvent> events({
    Duration pollTimeout = defaultStreamPollTimeout,
  }) =>
      pullLaneStream<TEvent>(
        guard: _guard,
        nextEvent: nextEvent,
        isTerminal: (event) => event is TEnded,
        onDetach: detach,
        pollTimeout: pollTimeout,
      );

  void detach() {
    _detached = true;
    _buffered.clear();
    _retainedTerminal = null;
    try {
      _detachNative();
    } catch (_) {
      // Detach is observation-only; there is no native teardown to report.
    }
  }

  BlengOperationException _detachedException() => BlengOperationException(
        BlengFailureInfo(
          domain: core.FailureDomain.delivery,
          code: 'delivery.detached',
          message: _detachedMessage,
        ),
      );
}

/// Shared single-consumer pull cursor for adapter and companion-presence observation lanes.
///
/// Enforces single-pending-pull and a synchronous local `_detached` guard so an already-settled
/// native observation cannot deliver a live event after `detach()` has returned.
class SinglePullCursor<TRaw, TEvent, TEnded extends TEvent> {
  SinglePullCursor({
    required String busyMessage,
    required String bridgeMessage,
    required TEnded Function() detachedEvent,
    required Future<TRaw> Function(int timeoutMs) pullRaw,
    required TEvent Function(TRaw raw) decode,
    required void Function() detachNative,
  })  : _bridgeMessage = bridgeMessage,
        _detachedEvent = detachedEvent,
        _pullRaw = pullRaw,
        _decode = decode,
        _detachNative = detachNative,
        _guard = LanePullGuard(busyMessage);

  final String _bridgeMessage;
  final TEnded Function() _detachedEvent;
  final Future<TRaw> Function(int timeoutMs) _pullRaw;
  final TEvent Function(TRaw raw) _decode;
  final void Function() _detachNative;
  final LanePullGuard _guard;
  bool _detached = false;

  Future<TEvent> nextEvent([
    Duration timeout = defaultOperationTimeout,
  ]) async {
    final timeoutMs = durationToTimeoutMs(timeout);
    if (_detached) {
      return _detachedEvent();
    }
    _guard.acquire();
    try {
      if (_detached) {
        return _detachedEvent();
      }
      final raw = await _pullRaw(timeoutMs);
      if (_detached) {
        return _detachedEvent();
      }
      return _decode(raw);
    } on BlengOperationException {
      rethrow;
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _bridgeMessage));
    } finally {
      _guard.release();
    }
  }

  Stream<TEvent> events({
    Duration pollTimeout = defaultStreamPollTimeout,
  }) =>
      pullLaneStream<TEvent>(
        guard: _guard,
        nextEvent: nextEvent,
        isTerminal: (event) => event is TEnded,
        onDetach: detach,
        pollTimeout: pollTimeout,
      );

  void detach() {
    _detached = true;
    try {
      _detachNative();
    } catch (_) {
      // Detach is observation-only; nothing native to tear down.
    }
  }
}

/// Exposes a bounded pull cursor as a single-subscription Dart [Stream].
///
/// Pausing stops new pulls, including idle timeout (`bleng.timeout`) retries.
/// A pending pull may still queue its event for resume. Cancelling the stream subscription
/// calls [onDetach] only — it never stops a scan or disables a remote notification.
Stream<T> pullLaneStream<T>({
  required LanePullGuard guard,
  required Future<T> Function(Duration timeout) nextEvent,
  required bool Function(T event) isTerminal,
  required void Function() onDetach,
  Duration pollTimeout = defaultStreamPollTimeout,
}) {
  // Validate before returning the stream, even if the caller never listens.
  durationToTimeoutMs(pollTimeout);
  late final StreamController<T> controller;
  var cancelled = false;
  var pulling = false;
  // StreamController also runs onCancel when it delivers done.
  var detachOnCancel = true;

  Future<void> pump() async {
    // A pause/resume cycle can finish while the previous pull is still pending.
    if (pulling) return;
    while (!cancelled && !controller.isClosed && !controller.isPaused) {
      pulling = true;
      try {
        // Cancellation can precede an async pull_busy. Leave detached/closed
        // precedence to nextEvent, but never detach another consumer's pull.
        detachOnCancel = !guard._pending;
        final event = await nextEvent(pollTimeout);
        if (cancelled || controller.isClosed) {
          return;
        }
        controller.add(event);
        if (isTerminal(event)) {
          detachOnCancel = false;
          // Do not await `controller.close()`: on a paused stream Dart delays
          // `close()` completion until resumed, which would pin `pulling = true`.
          unawaited(controller.close());
          return;
        }
      } on BlengOperationException catch (error) {
        if (cancelled || controller.isClosed) {
          return;
        }
        if (error.isTimeout) {
          continue;
        }
        if (error.failure.code == 'delivery.detached') {
          detachOnCancel = false;
          unawaited(controller.close());
          return;
        }
        // A refused listener must leave the other consumer's pending pull intact.
        if (error.failure.code == 'delivery.pull_busy') detachOnCancel = false;
        controller.addError(error);
        unawaited(controller.close());
        return;
      } catch (error, stackTrace) {
        if (!cancelled && !controller.isClosed) {
          controller.addError(error, stackTrace);
          unawaited(controller.close());
        }
        return;
      } finally {
        pulling = false;
      }
    }
  }

  controller = StreamController<T>(
    onListen: () => unawaited(pump()),
    onResume: () => unawaited(pump()),
    onCancel: () {
      cancelled = true;
      // Never detach another consumer's active pull when this stream was paused (pulling == false)
      // and a different caller currently holds `guard._pending`.
      if (detachOnCancel && (pulling || !guard._pending)) {
        onDetach();
      }
    },
  );
  return controller.stream;
}

BlengFailureInfo bridgeFailure(core.FailureDomain domain, String message) =>
    BlengFailureInfo(domain: domain, code: 'bridge_failure', message: message);

BlengFailureInfo centralClosedFailure([
  String message =
      'Central is closed; create a new owner to use Bluetooth again.',
]) => BlengFailureInfo(
  domain: core.FailureDomain.lifecycle,
  code: 'central.closed',
  message: message,
);

BlengFailureInfo adapterBridgeFailure() =>
    bridgeFailure(core.FailureDomain.delivery, 'Native adapter bridge failed.');

BlengFailureInfo toBlengFailureInfo(core.OperationFailure value) =>
    BlengFailureInfo(
      domain: value.domain,
      code: value.code,
      message: value.message,
      platform: value.platformDetails,
    );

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
  if (error is BlengOperationException) {
    return error.failure;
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
  if (error is ffi.BusyCentralFfiException) {
    return const BlengFailureInfo(
      domain: core.FailureDomain.lifecycle,
      code: 'central.busy',
      message: 'Central is busy.',
    );
  }
  if (error is ffi.TimeoutCentralFfiException) {
    return BlengFailureInfo(
      domain: core.FailureDomain.lifecycle,
      code: 'central.timeout',
      message: error.detail,
    );
  }
  if (error is ffi.ResourcesNotZeroCentralFfiException) {
    final detail = error.resources
        .map((resource) => '${resource.name}=${resource.count}')
        .join(', ');
    return BlengFailureInfo(
      domain: core.FailureDomain.lifecycle,
      code: 'central.resources_not_zero',
      message: detail.isEmpty
          ? 'Native resources remained after retirement.'
          : 'Native resources remained after retirement: $detail.',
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
  if (error is ffi.PlatformCentralFfiException) {
    return BlengFailureInfo(
      domain: core.FailureDomain.lifecycle,
      code: 'central.platform_failure',
      message: error.detail,
    );
  }
  return bridgeFailure(
    core.FailureDomain.lifecycle,
    'Native central lifecycle bridge failed.',
  );
}
