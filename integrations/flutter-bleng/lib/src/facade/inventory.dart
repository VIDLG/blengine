import '../generated/bleng_core.dart' as core;
import '../generated/bleng_ffi.dart' as ffi;
import 'adapter.dart';
import 'errors.dart';
import 'peripheral.dart';

const String _adapterBridgeMessage = 'Native adapter bridge failed.';

/// Submission result of [BlengCentral.beginDeviceQuery].
class BlengDeviceQuerySubmission {
  const BlengDeviceQuerySubmission({this.query, this.failure});

  final BlengDeviceQuery? query;
  final BlengFailureInfo? failure;
}

/// Terminal result of [BlengDeviceQuery.wait].
class BlengDeviceQueryResult {
  const BlengDeviceQueryResult({this.devices, this.failure});

  final List<core.DeviceRecord>? devices;
  final BlengFailureInfo? failure;
}

/// Submission result of [BlengCentral.adoptPeripheral].
class BlengPeripheralAdoptSubmission {
  const BlengPeripheralAdoptSubmission({this.peripheral, this.failure});

  final BlengPeripheral? peripheral;
  final BlengFailureInfo? failure;
}

/// Submission result of [BlengCentral.adoptPlatform].
class BlengPlatformAdoptSubmission {
  const BlengPlatformAdoptSubmission({this.adoption, this.failure});

  final BlengPlatformAdopt? adoption;
  final BlengFailureInfo? failure;
}

/// Terminal result of [BlengPlatformAdopt.wait].
class BlengPlatformAdoptResult {
  const BlengPlatformAdoptResult({this.peripheral, this.failure});

  final BlengPeripheral? peripheral;
  final BlengFailureInfo? failure;
}

/// Bounded query for connected, bonded, or companion devices.
class BlengDeviceQuery {
  BlengDeviceQuery(this._query);

  final ffi.CentralDeviceQueryInterface _query;

  Future<BlengDeviceQueryResult> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengDeviceQueryResult(failure: invalidTimeout);
    }
    try {
      final devices = await _query.wait(timeoutMs: timeoutMs);
      return BlengDeviceQueryResult(devices: devices);
    } catch (error) {
      return BlengDeviceQueryResult(
        failure: toFfiFailure(error, _adapterBridgeMessage),
      );
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _query.cancel());
    } catch (error) {
      return BlengReceipt(
        failure: toFfiFailure(error, _adapterBridgeMessage),
      );
    }
  }
}

/// Bounded platform identifier adoption operation.
class BlengPlatformAdopt {
  BlengPlatformAdopt(
    this._adoption, [
    this._isOwnerAvailable = _alwaysAvailable,
  ]);

  final ffi.CentralPlatformAdoptionInterface _adoption;
  final bool Function() _isOwnerAvailable;

  Future<BlengPlatformAdoptResult> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengPlatformAdoptResult(failure: invalidTimeout);
    }
    try {
      final peripheral = await _adoption.wait(timeoutMs: timeoutMs);
      return BlengPlatformAdoptResult(
        peripheral: BlengPeripheral(peripheral, _isOwnerAvailable),
      );
    } catch (error) {
      return BlengPlatformAdoptResult(
        failure: toFfiFailure(error, _adapterBridgeMessage),
      );
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _adoption.cancel());
    } catch (error) {
      return BlengReceipt(
        failure: toFfiFailure(error, _adapterBridgeMessage),
      );
    }
  }
}

BlengDeviceQuerySubmission submitDeviceQuery(
  LaneOwner owner,
  core.DeviceQueryKind kind,
  List<String> serviceUuids,
) {
  if (!owner.isAvailable()) {
    return BlengDeviceQuerySubmission(failure: laneUnavailable());
  }
  try {
    final query = owner.central.beginQueryDevices(
      kind: kind,
      serviceUuids:
          serviceUuids.map((value) => core.BluetoothUuid(value: value)).toList(),
    );
    return BlengDeviceQuerySubmission(query: BlengDeviceQuery(query));
  } catch (error) {
    return BlengDeviceQuerySubmission(
      failure: toFfiFailure(error, _adapterBridgeMessage),
    );
  }
}

BlengPeripheralAdoptSubmission submitAdoptPeripheral(
  LaneOwner owner,
  String key,
) {
  if (!owner.isAvailable()) {
    return BlengPeripheralAdoptSubmission(failure: laneUnavailable());
  }
  try {
    return BlengPeripheralAdoptSubmission(
      peripheral: BlengPeripheral(
        owner.central.adoptPeripheral(key: key),
        owner.isAvailable,
      ),
    );
  } catch (error) {
    return BlengPeripheralAdoptSubmission(
      failure: toFfiFailure(error, _adapterBridgeMessage),
    );
  }
}

BlengPlatformAdoptSubmission submitAdoptPlatform(
  LaneOwner owner,
  String platformId,
) {
  if (!owner.isAvailable()) {
    return BlengPlatformAdoptSubmission(failure: laneUnavailable());
  }
  try {
    final adoption = owner.central.beginAdoptPlatform(platformId: platformId);
    return BlengPlatformAdoptSubmission(
      adoption: BlengPlatformAdopt(adoption, owner.isAvailable),
    );
  } catch (error) {
    return BlengPlatformAdoptSubmission(
      failure: toFfiFailure(error, _adapterBridgeMessage),
    );
  }
}

bool _alwaysAvailable() => true;
