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
  const ScanOwner({required this.central, required this.isAvailable});

  final ffi.CentralInterface central;
  final bool Function() isAvailable;
}

/// One scanned advertisement with its owner-scoped peripheral capability.
class BlengScanAdvertisement {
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
  final List<core.ServiceData> serviceData;
  final int? rssi;
  final bool? connectable;
}

/// One observation pulled from [BlengScan.nextEvent].
class BlengScanNext {
  const BlengScanNext({this.advertisement, this.ended, this.failure});

  final BlengScanAdvertisement? advertisement;
  final BlengEnd? ended;
  final BlengFailureInfo? failure;
}

/// Submission result of [BlengScan.beginStop].
class BlengScanStopSubmission {
  const BlengScanStopSubmission({this.stop, this.failure});

  final BlengScanStop? stop;
  final BlengFailureInfo? failure;
}

/// Submits one scan against the generated `Central`.
BlengScan submitScan(ScanOwner owner, core.ScanOptions options) {
  if (!owner.isAvailable()) {
    throw BlengOperationException(
      submissionUnavailable(
        'No started session is available for scan submission.',
      ),
    );
  }
  final invalidOptions = _validateScanOptions(options);
  if (invalidOptions != null) {
    throw BlengOperationException(invalidOptions);
  }
  try {
    final scan = owner.central.beginScan(options: options);
    return BlengScan(scan, owner.isAvailable);
  } catch (error) {
    throw BlengOperationException(toFfiFailure(error, _scanBridgeMessage));
  }
}

BlengFailureInfo? _validateScanOptions(core.ScanOptions options) {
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
      message: 'manufacturerData.companyId must be a 16-bit unsigned integer (0..65535)',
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

/// Active scan handle with bounded start wait, batched pull cursor, and explicit stop.
class BlengScan {
  BlengScan(this._scan, [this._isOwnerAvailable = _alwaysAvailable]);

  final ffi.CentralScanInterface _scan;
  final bool Function() _isOwnerAvailable;

  final Queue<BlengScanNext> _buffered = Queue<BlengScanNext>();
  bool _detached = false;
  int _generation = 0;

  Future<BlengReceipt> waitUntilStarted(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengReceipt(failure: invalidTimeout);
    }
    try {
      await _scan.waitStarted(timeoutMs: timeoutMs);
      return const BlengReceipt();
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _scanBridgeMessage));
    }
  }

  Future<BlengReceipt> cancelStart() async {
    try {
      return toCancelReceipt(await _scan.cancelStart());
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _scanBridgeMessage));
    }
  }

  bool isScanning() {
    try {
      return _scan.isScanning();
    } catch (_) {
      return false;
    }
  }

  Future<BlengScanNext> nextEvent(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengScanNext(failure: invalidTimeout);
    }
    if (_detached) {
      return const BlengScanNext(
        failure: BlengFailureInfo(
          domain: core.FailureDomain.delivery,
          code: 'delivery.detached',
          message: 'scan observation was detached',
        ),
      );
    }
    if (!_isOwnerAvailable()) {
      _buffered.clear();
      return const BlengScanNext(
        ended: BlengEnd(reason: BlengEndReason.ownerClosed),
      );
    }
    if (_buffered.isNotEmpty) {
      return _buffered.removeFirst();
    }
    final generation = _generation;
    try {
      final batch = await _scan.nextObservations(
        maxItems: _scanBatchSize,
        timeoutMs: timeoutMs,
      );
      final items = _toScanBatch(batch, _isOwnerAvailable);
      if (_detached || _generation != generation) {
        return const BlengScanNext(
          failure: BlengFailureInfo(
            domain: core.FailureDomain.delivery,
            code: 'delivery.detached',
            message: 'scan observation was detached',
          ),
        );
      }
      if (!_isOwnerAvailable()) {
        _buffered.clear();
        return const BlengScanNext(
          ended: BlengEnd(reason: BlengEndReason.ownerClosed),
        );
      }
      final first = items.first;
      for (var i = 1; i < items.length; i++) {
        _buffered.addLast(items[i]);
      }
      return first;
    } catch (error) {
      return BlengScanNext(failure: toFfiFailure(error, _scanBridgeMessage));
    }
  }

  BlengScanStopSubmission beginStop() {
    try {
      return BlengScanStopSubmission(stop: BlengScanStop(_scan.beginStop()));
    } catch (error) {
      return BlengScanStopSubmission(
        failure: toFfiFailure(error, _scanBridgeMessage),
      );
    }
  }

  void detach() {
    _detached = true;
    _generation += 1;
    _buffered.clear();
    try {
      _scan.detach();
    } catch (_) {
      // Detach is observation-only; a failure here has no native stop to report.
    }
  }

  void dispose() => detach();
}

/// In-flight scan stop command.
class BlengScanStop {
  BlengScanStop(this._stop);

  final ffi.CentralScanStopInterface _stop;

  Future<BlengReceipt> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengReceipt(failure: invalidTimeout);
    }
    try {
      await _stop.wait(timeoutMs: timeoutMs);
      return const BlengReceipt();
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _scanBridgeMessage));
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _stop.cancel());
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _scanBridgeMessage));
    }
  }
}

List<BlengScanNext> _toScanBatch(
  ffi.ForeignScanBatch batch,
  bool Function() isOwnerAvailable,
) {
  final items = <BlengScanNext>[
    for (final ad in batch.advertisements)
      BlengScanNext(advertisement: _toScanAdvertisement(ad, isOwnerAvailable)),
  ];
  if (batch.ended != null) {
    items.add(BlengScanNext(ended: toScanEnd(batch.ended!)));
  }
  if (items.isEmpty) {
    return <BlengScanNext>[
      BlengScanNext(
        failure: bridgeFailure(core.FailureDomain.delivery, _scanBridgeMessage),
      ),
    ];
  }
  return items;
}

BlengScanAdvertisement _toScanAdvertisement(
  ffi.ForeignScanAdvertisement value,
  bool Function() isOwnerAvailable,
) {
  return BlengScanAdvertisement(
    peripheral: BlengPeripheral(value.peripheral, isOwnerAvailable),
    localName: value.localName,
    advertisedServices: value.advertisedServices.map((u) => u.value).toList(),
    manufacturerData: value.manufacturerData
        .map(
          (entry) => core.ManufacturerData(
            companyId: entry.companyId,
            payload: Uint8List.fromList(entry.payload),
          ),
        )
        .toList(),
    serviceData: value.serviceData
        .map(
          (entry) => core.ServiceData(
            serviceUuid: entry.serviceUuid,
            payload: Uint8List.fromList(entry.payload),
          ),
        )
        .toList(),
    rssi: value.rssi,
    connectable: value.connectable,
  );
}

bool _alwaysAvailable() => true;
