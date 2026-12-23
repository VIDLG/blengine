import '../generated/bleng_core.dart' as core;
import 'adapter.dart';
import 'errors.dart';
import 'peripheral.dart';

const String _adapterBridgeMessage = 'Native adapter bridge failed.';

BlengOperation<List<core.DeviceRecord>> submitDeviceQuery(
  LaneOwner owner,
  core.DeviceQueryKind kind,
  List<String> serviceUuids,
) {
  if (!owner.isAvailable()) {
    throw BlengOperationException(centralClosedFailure());
  }
  try {
    final query = owner.central.beginQueryDevices(
      kind: kind,
      serviceUuids:
          serviceUuids.map((value) => core.BluetoothUuid(value: value)).toList(),
    );
    return BlengOperation<List<core.DeviceRecord>>(
      wait: (timeoutMs) => query.wait(timeoutMs: timeoutMs),
      cancel: query.cancel,
      bridgeMessage: _adapterBridgeMessage,
    );
  } catch (error) {
    throw BlengOperationException(toFfiFailure(error, _adapterBridgeMessage));
  }
}

BlengPeripheral submitAdoptPeripheral(LaneOwner owner, String key) {
  if (!owner.isAvailable()) {
    throw BlengOperationException(centralClosedFailure());
  }
  try {
    return BlengPeripheral(
      owner.central.adoptPeripheral(key: key),
      owner.isObservationOpen ?? owner.isAvailable,
    );
  } catch (error) {
    throw BlengOperationException(toFfiFailure(error, _adapterBridgeMessage));
  }
}

BlengOperation<BlengPeripheral> submitAdoptPlatform(
  LaneOwner owner,
  String platformId,
) {
  if (!owner.isAvailable()) {
    throw BlengOperationException(centralClosedFailure());
  }
  try {
    final adoption = owner.central.beginAdoptPlatform(platformId: platformId);
    return BlengOperation<BlengPeripheral>(
      wait: (timeoutMs) async {
        final peripheral = await adoption.wait(timeoutMs: timeoutMs);
        return BlengPeripheral(
          peripheral,
          owner.isObservationOpen ?? owner.isAvailable,
        );
      },
      cancel: adoption.cancel,
      bridgeMessage: _adapterBridgeMessage,
    );
  } catch (error) {
    throw BlengOperationException(toFfiFailure(error, _adapterBridgeMessage));
  }
}
