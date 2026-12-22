import 'dart:io' as io;

import '../generated/bleng_core.dart' as core;
import '../generated/bleng_ffi.dart' as ffi;
import 'adapter.dart';
import 'companion.dart';
import 'errors.dart';
import 'inventory.dart';
import 'lifecycle.dart';
import 'peripheral.dart';
import 'scan.dart';

/// Internal factory creating the underlying UniFFI [ffi.CentralInterface] for tests.
typedef BlengCentralFactory = ffi.CentralInterface Function();

/// Thrown when startup fails and best-effort cleanup also failed or remained incomplete.
class BlengStartupCleanupException extends BlengOperationException {
  const BlengStartupCleanupException(super.failure, this.close);

  final Future<void> Function() close;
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
}) =>
    createBlengCentralForTesting(lifecycle: lifecycle);

/// Internal entry point allowing unit tests to inject a fake [ffi.CentralInterface].
Future<BlengCentral> createBlengCentralForTesting({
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
      var settledClosed = cleanup.closed;
      BlengFailureInfo? retainedFailure = cleanup.failure;
      Future<void>? inFlight;
      throw BlengStartupCleanupException(
        failure,
        () {
          if (settledClosed) {
            if (retainedFailure != null) {
              return Future<void>.error(
                BlengOperationException(retainedFailure!),
              );
            }
            return Future<void>.value();
          }
          if (inFlight != null) {
            return inFlight!;
          }
          final attempt = () async {
            try {
              final retry =
                  await _shutdownCentral(central, lifecycle, held: held);
              if (retry.closed) {
                settledClosed = true;
                retainedFailure = retry.failure;
              }
              if (!retry.closed || retry.failure != null) {
                throw BlengOperationException(
                  retry.failure ??
                      bridgeFailure(
                        core.FailureDomain.lifecycle,
                        'Owner retirement did not complete.',
                      ),
                );
              }
            } finally {
              inFlight = null;
            }
          }();
          inFlight = attempt;
          return attempt;
        },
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
  Future<void>? _closing;
  bool _closingRequested = false;

  /// Whether this central owner has completed retirement.
  bool get isClosed => _central == null;

  /// Submits a scan with [options] (defaults to unfiltered scan).
  BlengScan beginScan([BlengScanOptions options = const BlengScanOptions()]) {
    final central = _central;
    if (central == null) {
      throw BlengOperationException(centralClosedFailure());
    }
    return submitScan(
      ScanOwner(central: central, isAvailable: _isAvailable),
      options,
    );
  }

  /// Opens an adapter state/authorization observation lane.
  BlengAdapterObservation beginAdapterObservation() {
    final owner = _laneOwner();
    if (owner == null) {
      throw BlengOperationException(centralClosedFailure());
    }
    return submitAdapterObservation(owner);
  }

  /// Submits a read-only device inventory query.
  BlengOperation<List<core.DeviceRecord>> beginDeviceQuery(
    core.DeviceQueryKind kind, [
    List<String> serviceUuids = const <String>[],
  ]) {
    final owner = _laneOwner();
    if (owner == null) {
      throw BlengOperationException(centralClosedFailure());
    }
    return submitDeviceQuery(owner, kind, serviceUuids);
  }

  /// Adopts one inventory key as an addressable [BlengPeripheral].
  BlengPeripheral adoptPeripheral(String key) {
    final owner = _laneOwner();
    if (owner == null) {
      throw BlengOperationException(centralClosedFailure());
    }
    return submitAdoptPeripheral(owner, key);
  }

  /// Resolves a platform identifier into an addressable [BlengPeripheral].
  BlengOperation<BlengPeripheral> beginAdoptPlatform(String platformId) {
    final owner = _laneOwner();
    if (owner == null) {
      throw BlengOperationException(centralClosedFailure());
    }
    return submitAdoptPlatform(owner, platformId);
  }

  /// Opens an edge-triggered companion presence observation lane.
  BlengCompanionPresence beginCompanionPresence() {
    final owner = _laneOwner();
    if (owner == null) {
      throw BlengOperationException(centralClosedFailure());
    }
    return submitCompanionPresence(owner);
  }

  /// Explicitly retires this central owner and verifies native resource-zero cleanup.
  ///
  /// Throws [BlengOperationException] if retirement or cleanup fails. Calling [close]
  /// again after a clean close is a no-op; a terminal cleanup failure is retained.
  Future<void> close() {
    _closingRequested = true;
    final inFlight = _closing;
    if (inFlight != null) {
      return inFlight;
    }
    final central = _central;
    if (central == null) {
      return Future<void>.value();
    }
    final pending = _shutdownCentral(central, _lifecycle).then((receipt) {
      if (receipt.closed) {
        _central = null;
      } else {
        _closing = null;
      }
      if (!receipt.closed || receipt.failure != null) {
        throw BlengOperationException(
          receipt.failure ??
              bridgeFailure(
                core.FailureDomain.lifecycle,
                'Owner retirement did not complete.',
              ),
        );
      }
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

class _ShutdownOutcome {
  const _ShutdownOutcome({required this.closed, this.failure});

  final bool closed;
  final BlengFailureInfo? failure;
}

Future<_ShutdownOutcome> _shutdownCentral(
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
    return _ShutdownOutcome(
      closed: closeReceipt.ownerClosed,
      failure: failure,
    );
  } catch (error) {
    return _ShutdownOutcome(closed: false, failure: toCentralFailure(error));
  }
}
