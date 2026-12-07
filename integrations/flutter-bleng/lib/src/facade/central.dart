import 'dart:io' as io;

import '../generated/bleng_core.dart' as core;
import '../generated/bleng_ffi.dart' as ffi;
import 'adapter.dart';
import 'companion.dart';
import 'errors.dart';
import 'inventory.dart';
import 'lifecycle.dart';
import 'scan.dart';

/// Factory creating the underlying UniFFI [ffi.CentralInterface] for the current platform.
typedef BlengCentralFactory = ffi.CentralInterface Function();

/// Result of [BlengCentral.initialize].
class BlengInitializeResult {
  const BlengInitializeResult({this.snapshot, this.failure});

  final core.AdapterSnapshot? snapshot;
  final BlengFailureInfo? failure;
}

/// Result of [BlengCentral.close].
class BlengCloseResult {
  const BlengCloseResult({required this.closed, this.failure});

  final bool closed;
  final BlengFailureInfo? failure;
}

/// Thrown when startup fails and best-effort cleanup also failed or remained incomplete.
class BlengStartupCleanupException extends BlengOperationException {
  const BlengStartupCleanupException(super.failure, this.close);

  final Future<BlengCloseResult> Function() close;
}

ffi.CentralInterface _defaultCentralFactory() {
  if (io.Platform.isIOS || io.Platform.isMacOS) {
    return ffi.Central.nativeApple();
  }
  if (io.Platform.isAndroid) {
    return ffi.Central.nativeAndroid();
  }
  throw BlengOperationException(
    BlengFailureInfo(
      domain: core.FailureDomain.lifecycle,
      code: 'unsupported_platform',
      message: 'unsupported Flutter platform: ${io.Platform.operatingSystem}',
    ),
  );
}

/// Assembles, retains, and starts one Rust `Central` owner for the current platform
/// (iOS, macOS, or Android).
Future<BlengCentral> createBlengCentral({
  BlengLifecycleBridge lifecycle = const MethodChannelBlengLifecycleBridge(),
  BlengCentralFactory? centralFactory,
}) async {
  await lifecycle.ensureReady();

  final ffi.CentralInterface central;
  try {
    central = (centralFactory ?? _defaultCentralFactory)();
  } on BlengOperationException {
    rethrow;
  } catch (error) {
    throw BlengOperationException(toCentralFailure(error));
  }

  var held = false;
  try {
    // Establish the process-level hold before yielding into `start()` so a late start never
    // outlives engine detachment.
    await lifecycle.hold(central.ownerId());
    held = true;
    final started = await central.start();
    return BlengCentral._(central, started.adapterSnapshot, lifecycle);
  } catch (error) {
    final failure = error is BlengOperationException
        ? error.failure
        : toCentralFailure(error);
    final cleanup = await _shutdownCentral(central, lifecycle, held: held);
    if (!cleanup.closed || cleanup.failure != null) {
      throw BlengStartupCleanupException(
        failure,
        cleanup.closed
            ? () => Future<BlengCloseResult>.value(cleanup)
            : () => _shutdownCentral(central, lifecycle, held: held),
      );
    }
    throw BlengOperationException(failure);
  }
}

/// One started BLEngine central owner exposing owner-scoped submissions and explicit retirement.
class BlengCentral {
  BlengCentral._(this._central, this.adapter, this._lifecycle);

  final core.AdapterSnapshot adapter;
  final BlengLifecycleBridge _lifecycle;
  ffi.CentralInterface? _central;
  Future<BlengCloseResult>? _closing;
  bool _closingRequested = false;

  Future<BlengInitializeResult> initialize() {
    if (!_isAvailable()) {
      return Future<BlengInitializeResult>.value(
        BlengInitializeResult(
          failure: submissionUnavailable(
            'Central session is closing or already closed.',
          ),
        ),
      );
    }
    return Future<BlengInitializeResult>.value(
      BlengInitializeResult(snapshot: adapter),
    );
  }

  BlengScan beginScan(core.ScanOptions options) {
    final central = _central;
    if (central == null) {
      throw BlengOperationException(
        submissionUnavailable(
          'No started session is available for scan submission.',
        ),
      );
    }
    return submitScan(
      ScanOwner(central: central, isAvailable: _isAvailable),
      options,
    );
  }

  BlengAdapterObservationSubmission beginAdapterObservation() {
    final owner = _laneOwner();
    return owner == null
        ? BlengAdapterObservationSubmission(failure: laneUnavailable())
        : submitAdapterObservation(owner);
  }

  BlengDeviceQuerySubmission beginDeviceQuery(
    core.DeviceQueryKind kind, [
    List<String> serviceUuids = const <String>[],
  ]) {
    final owner = _laneOwner();
    return owner == null
        ? BlengDeviceQuerySubmission(failure: laneUnavailable())
        : submitDeviceQuery(owner, kind, serviceUuids);
  }

  BlengPeripheralAdoptSubmission adoptPeripheral(String key) {
    final owner = _laneOwner();
    return owner == null
        ? BlengPeripheralAdoptSubmission(failure: laneUnavailable())
        : submitAdoptPeripheral(owner, key);
  }

  BlengPlatformAdoptSubmission adoptPlatform(String platformId) {
    final owner = _laneOwner();
    return owner == null
        ? BlengPlatformAdoptSubmission(failure: laneUnavailable())
        : submitAdoptPlatform(owner, platformId);
  }

  BlengCompanionPresenceSubmission beginCompanionPresence() {
    final owner = _laneOwner();
    return owner == null
        ? BlengCompanionPresenceSubmission(failure: laneUnavailable())
        : submitCompanionPresence(owner);
  }

  Future<BlengCloseResult> close() {
    _closingRequested = true;
    final inFlight = _closing;
    if (inFlight != null) {
      return inFlight;
    }
    final central = _central;
    if (central == null) {
      return Future<BlengCloseResult>.value(
        const BlengCloseResult(closed: true),
      );
    }
    final pending = _shutdownCentral(central, _lifecycle).then((receipt) {
      if (receipt.closed) {
        _central = null;
      } else {
        _closing = null;
      }
      return receipt;
    });
    _closing = pending;
    return pending;
  }

  bool _isAvailable() => _central != null && !_closingRequested;

  LaneOwner? _laneOwner() {
    final central = _central;
    if (central == null) {
      return null;
    }
    return LaneOwner(central: central, isAvailable: _isAvailable);
  }
}

Future<BlengCloseResult> _shutdownCentral(
  ffi.CentralInterface central,
  BlengLifecycleBridge lifecycle, {
  bool held = true,
}) async {
  try {
    final ownerId = central.ownerId();
    final closeReceipt = await central.shutdownReceipt();
    var failure = closeReceipt.failure == null
        ? null
        : toBlengFailureInfo(closeReceipt.failure!);
    if (closeReceipt.ownerClosed) {
      if (held) {
        try {
          await lifecycle.retire(ownerId);
        } catch (error) {
          failure ??= toCentralFailure(error);
        }
      }
      if (central is ffi.Central) {
        central.dispose();
      }
    }
    return BlengCloseResult(closed: closeReceipt.ownerClosed, failure: failure);
  } catch (error) {
    return BlengCloseResult(closed: false, failure: toCentralFailure(error));
  }
}
