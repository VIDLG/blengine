import 'dart:collection';
import 'dart:typed_data';

import '../generated/bleng_core.dart' as core;
import '../generated/bleng_ffi.dart' as ffi;
import 'errors.dart';
import 'peripheral.dart';

const String _scanBridgeMessage = 'Native scan bridge failed.';

/// How many already-buffered advertisements one native pull may carry. Draining bursts in one FFI
/// crossing prevents a briefly busy Dart isolate from overflowing the Rust scan lane.
const int _scanBatchSize = 64;

/// Owner capability handed to [submitScan].
class ScanOwner {
  const ScanOwner({
    required this.central,
    required this.isAvailable,
    this.isObservationOpen,
  });

  final ffi.CentralInterface central;
  final bool Function() isAvailable;
  final bool Function()? isObservationOpen;
}

/// Options and filters for [BlengCentral.beginScan].
class BlengScanOptions {
  const BlengScanOptions({
    this.serviceUuids = const <String>[],
    this.namePrefix,
    this.exactName,
    this.companyId,
    this.minRssi,
    this.manufacturerData,
    this.android,
    this.allowDuplicates = false,
  });

  final List<String> serviceUuids;
  final String? namePrefix;
  final String? exactName;
  final int? companyId;
  final int? minRssi;
  final core.ManufacturerDataFilter? manufacturerData;
  final core.AndroidScanOptions? android;
  final bool allowDuplicates;

  core.ScanOptions toCore() => core.ScanOptions(
    serviceUuids: serviceUuids
        .map((u) => core.BluetoothUuid(value: u))
        .toList(),
    namePrefix: namePrefix,
    exactName: exactName,
    companyId: companyId,
    minRssi: minRssi,
    manufacturerData: manufacturerData,
    android: android,
    allowDuplicates: allowDuplicates,
  );
}

/// Service data advertised for one service UUID.
class BlengServiceData {
  const BlengServiceData({required this.serviceUuid, required this.payload});

  final String serviceUuid;
  final Uint8List payload;
}

/// One event yielded by [BlengScan].
sealed class BlengScanEvent {
  const BlengScanEvent();
}

/// One scanned advertisement with its owner-scoped peripheral capability.
final class BlengScanAdvertisement extends BlengScanEvent {
  const BlengScanAdvertisement({
    required this.peripheral,
    this.localName,
    required this.advertisedServices,
    required this.manufacturerData,
    required this.serviceData,
    this.rssi,
    this.connectable,
  });

  final BlengPeripheral peripheral;
  final String? localName;
  final List<String> advertisedServices;
  final List<core.ManufacturerData> manufacturerData;
  final List<BlengServiceData> serviceData;
  final int? rssi;
  final bool? connectable;
}

/// Terminal event on a scan lane.
final class BlengScanEnded extends BlengScanEvent {
  const BlengScanEnded(this.end);

  final BlengEnd end;
}

/// Submits one scan against the generated `Central`.
BlengScan submitScan(ScanOwner owner, BlengScanOptions options) {
  if (!owner.isAvailable()) {
    throw BlengOperationException(centralClosedFailure());
  }
  final invalidOptions = _validateScanOptions(options);
  if (invalidOptions != null) {
    throw BlengOperationException(invalidOptions);
  }
  try {
    final scan = owner.central.beginScan(options: options.toCore());
    return BlengScan(scan, owner.isObservationOpen ?? owner.isAvailable);
  } catch (error) {
    throw BlengOperationException(toFfiFailure(error, _scanBridgeMessage));
  }
}

BlengFailureInfo? _validateScanOptions(BlengScanOptions options) {
  final companyId = options.companyId;
  if (companyId != null && (companyId < 0 || companyId > 0xFFFF)) {
    return const BlengFailureInfo(
      domain: core.FailureDomain.input,
      code: 'invalid_scan_options',
      message: 'companyId must be a 16-bit unsigned integer (0..65535)',
    );
  }
  final minRssi = options.minRssi;
  if (minRssi != null && (minRssi < -32768 || minRssi > 32767)) {
    return const BlengFailureInfo(
      domain: core.FailureDomain.input,
      code: 'invalid_scan_options',
      message: 'minRssi must be a 16-bit signed integer (-32768..32767)',
    );
  }
  final mfg = options.manufacturerData;
  if (mfg != null && (mfg.companyId < 0 || mfg.companyId > 0xFFFF)) {
    return const BlengFailureInfo(
      domain: core.FailureDomain.input,
      code: 'invalid_scan_options',
      message:
          'manufacturerData.companyId must be a 16-bit unsigned integer (0..65535)',
    );
  }
  final reportDelayMs = options.android?.reportDelayMs;
  if (reportDelayMs != null &&
      (reportDelayMs < 0 || reportDelayMs > 0xFFFFFFFF)) {
    return const BlengFailureInfo(
      domain: core.FailureDomain.input,
      code: 'invalid_scan_options',
      message: 'android.reportDelayMs must be a 32-bit unsigned integer',
    );
  }
  return null;
}

/// Active scan handle with bounded start wait, batched pull cursor, [Stream] view, and explicit stop.
class BlengScan {
  BlengScan(this._scan, [this._isOwnerAvailable = _alwaysAvailable]);

  final ffi.CentralScanInterface _scan;
  final bool Function() _isOwnerAvailable;

  final Queue<BlengScanEvent> _buffered = Queue<BlengScanEvent>();
  bool _detached = false;
  final _guard = LanePullGuard('another scan pull is pending');

  /// Whether this scan handle currently observes an active scan.
  bool get isScanning {
    try {
      return _scan.isScanning();
    } catch (_) {
      return false;
    }
  }

  /// Waits up to [timeout] for the platform to confirm scan startup.
  Future<void> waitUntilStarted([
    Duration timeout = defaultOperationTimeout,
  ]) async {
    final timeoutMs = durationToTimeoutMs(timeout);
    try {
      await _scan.waitStarted(timeoutMs: timeoutMs);
    } on BlengOperationException {
      rethrow;
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _scanBridgeMessage));
    }
  }

  /// Requests cancellation of an in-flight scan start.
  Future<core.CancelOutcome> cancelStart() async {
    try {
      return await _scan.cancelStart();
    } on BlengOperationException {
      rethrow;
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _scanBridgeMessage));
    }
  }

  /// Pulls the next advertisement or terminal scan event within [timeout].
  Future<BlengScanEvent> nextEvent([
    Duration timeout = defaultOperationTimeout,
  ]) async {
    final timeoutMs = durationToTimeoutMs(timeout);
    if (_detached) {
      throw const BlengOperationException(
        BlengFailureInfo(
          domain: core.FailureDomain.delivery,
          code: 'delivery.detached',
          message: 'scan observation was detached',
        ),
      );
    }
    // Acquire the single-pull guard first so a concurrent caller cannot mutate `_buffered`.
    _guard.acquire();
    try {
      if (!_isOwnerAvailable()) {
        final terminal = _buffered.whereType<BlengScanEnded>().firstOrNull;
        _buffered.clear();
        return terminal ??
            const BlengScanEnded(BlengEnd(reason: BlengEndReason.ownerClosed));
      }
      if (_buffered.isNotEmpty) {
        return _buffered.removeFirst();
      }
      final batch = await _scan.nextObservations(
        maxItems: _scanBatchSize,
        timeoutMs: timeoutMs,
      );
      if (_detached) {
        _buffered.clear();
        throw const BlengOperationException(
          BlengFailureInfo(
            domain: core.FailureDomain.delivery,
            code: 'delivery.detached',
            message: 'scan observation was detached',
          ),
        );
      }
      final items = _toScanBatch(batch, _isOwnerAvailable);
      if (!_isOwnerAvailable()) {
        final terminal = items.whereType<BlengScanEnded>().firstOrNull;
        _buffered.clear();
        return terminal ??
            const BlengScanEnded(BlengEnd(reason: BlengEndReason.ownerClosed));
      }
      final first = items.first;
      for (var i = 1; i < items.length; i++) {
        _buffered.addLast(items[i]);
      }
      return first;
    } on BlengOperationException {
      rethrow;
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _scanBridgeMessage));
    } finally {
      _guard.release();
    }
  }

  /// Exposes this scan's observation cursor as a Dart [Stream].
  ///
  /// Cancelling the stream subscription detaches local observation only; call [beginStop]
  /// to stop the radio scan.
  Stream<BlengScanEvent> events({
    Duration pollTimeout = defaultStreamPollTimeout,
  }) => pullLaneStream<BlengScanEvent>(
    guard: _guard,
    nextEvent: nextEvent,
    isTerminal: (event) => event is BlengScanEnded,
    onDetach: detach,
    pollTimeout: pollTimeout,
  );

  /// Submits a scan stop operation.
  BlengOperation<void> beginStop() {
    try {
      final op = _scan.beginStop();
      return BlengOperation<void>(
        wait: (timeoutMs) => op.wait(timeoutMs: timeoutMs),
        cancel: op.cancel,
        bridgeMessage: _scanBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _scanBridgeMessage));
    }
  }

  /// Detaches local observation without stopping the underlying scan.
  void detach() {
    _detached = true;
    _buffered.clear();
    try {
      _scan.detach();
    } catch (_) {
      // Detach is observation-only; a failure here has no native stop to report.
    }
  }
}

List<BlengScanEvent> _toScanBatch(
  ffi.ForeignScanBatch batch,
  bool Function() isOwnerAvailable,
) {
  final items = <BlengScanEvent>[
    for (final adv in batch.advertisements)
      BlengScanAdvertisement(
        peripheral: BlengPeripheral(adv.peripheral, isOwnerAvailable),
        localName: adv.localName,
        advertisedServices: adv.advertisedServices
            .map((uuid) => uuid.value)
            .toList(),
        manufacturerData: adv.manufacturerData
            .map(
              (entry) => core.ManufacturerData(
                companyId: entry.companyId,
                payload: Uint8List.fromList(entry.payload),
              ),
            )
            .toList(),
        serviceData: adv.serviceData
            .map(
              (entry) => BlengServiceData(
                serviceUuid: entry.serviceUuid.value,
                payload: Uint8List.fromList(entry.payload),
              ),
            )
            .toList(),
        rssi: adv.rssi,
        connectable: adv.connectable,
      ),
  ];
  if (batch.ended != null) {
    items.add(BlengScanEnded(toScanEnd(batch.ended!)));
  }
  if (items.isEmpty) {
    throw BlengOperationException(
      bridgeFailure(core.FailureDomain.delivery, _scanBridgeMessage),
    );
  }
  return items;
}

bool _alwaysAvailable() => true;
