import '../generated/bleng_core.dart' as core;
import '../generated/bleng_ffi.dart' as ffi;
import 'errors.dart';
import 'gatt.dart';

const String _connectionBridgeMessage = 'Native connection bridge failed.';

/// Result of [BlengConnection.awaitEnd].
class BlengConnectionNext {
  const BlengConnectionNext({this.ended, this.failure});

  final BlengEnd? ended;
  final BlengFailureInfo? failure;
}

/// Submission result of [BlengConnection.beginDisconnect].
class BlengDisconnectSubmission {
  const BlengDisconnectSubmission({this.disconnect, this.failure});

  final BlengDisconnect? disconnect;
  final BlengFailureInfo? failure;
}

/// Owner-scoped live BLE connection capability.
class BlengConnection {
  BlengConnection(
    this._connection, [
    this._isOwnerAvailable = _alwaysAvailable,
  ]);

  final ffi.CentralConnectionInterface _connection;
  final bool Function() _isOwnerAvailable;

  String? localName() {
    try {
      return _connection.localName();
    } catch (_) {
      return null;
    }
  }

  bool isConnected() {
    try {
      return _connection.isConnected();
    } catch (_) {
      return false;
    }
  }

  Future<BlengConnectionNext> awaitEnd(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengConnectionNext(failure: invalidTimeout);
    }
    try {
      final end = await _connection.awaitEnd(timeoutMs: timeoutMs);
      return BlengConnectionNext(ended: toConnectionEnd(end));
    } catch (error) {
      return BlengConnectionNext(
        failure: toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  bool sameConnection(BlengConnection other) {
    final selfNative = _connection;
    final otherNative = other._connection;
    if (selfNative is ffi.CentralConnection &&
        otherNative is ffi.CentralConnection) {
      return selfNative.sameConnection(other: otherNative);
    }
    return identical(selfNative, otherNative);
  }

  BlengDisconnectSubmission beginDisconnect() {
    try {
      return BlengDisconnectSubmission(
        disconnect: BlengDisconnect(_connection.beginDisconnect()),
      );
    } catch (error) {
      return BlengDisconnectSubmission(
        failure: toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  BlengGattDiscoverySubmission beginDiscoverGatt() {
    try {
      return BlengGattDiscoverySubmission(
        discovery: BlengGattDiscovery(
          _connection.beginDiscoverGatt(),
          _isOwnerAvailable,
        ),
      );
    } catch (error) {
      return BlengGattDiscoverySubmission(
        failure: toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  BlengRssiSubmission beginReadRssi() {
    try {
      return BlengRssiSubmission(rssi: BlengRssi(_connection.beginReadRssi()));
    } catch (error) {
      return BlengRssiSubmission(
        failure: toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  BlengMtuSubmission beginQueryMtu() {
    try {
      return BlengMtuSubmission(mtu: BlengMtu(_connection.beginQueryMtu()));
    } catch (error) {
      return BlengMtuSubmission(
        failure: toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  BlengMtuSubmission beginRequestMtu(int mtu) {
    final invalidMtu = validateMtu(mtu);
    if (invalidMtu != null) {
      return BlengMtuSubmission(failure: invalidMtu);
    }
    try {
      return BlengMtuSubmission(
        mtu: BlengMtu(_connection.beginRequestMtu(mtu: mtu)),
      );
    } catch (error) {
      return BlengMtuSubmission(
        failure: toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  BlengPrioritySubmission beginSetConnectionPriority(
    core.ConnectionPriority priority,
  ) {
    try {
      return BlengPrioritySubmission(
        priority: BlengPriority(
          _connection.beginSetConnectionPriority(priority: priority),
        ),
      );
    } catch (error) {
      return BlengPrioritySubmission(
        failure: toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  BlengGattCacheRefreshSubmission beginGattCacheRefresh() {
    try {
      return BlengGattCacheRefreshSubmission(
        refresh: BlengGattCacheRefresh(_connection.beginRefreshGattCache()),
      );
    } catch (error) {
      return BlengGattCacheRefreshSubmission(
        failure: toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  BlengBondSubmission beginBond({String? pin}) {
    try {
      return BlengBondSubmission(
        bond: BlengBond(_connection.beginCreateBond(pin: pin)),
      );
    } catch (error) {
      return BlengBondSubmission(
        failure: toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  BlengBondSubmission beginRemoveBond() {
    try {
      return BlengBondSubmission(
        bond: BlengBond(_connection.beginRemoveBond()),
      );
    } catch (error) {
      return BlengBondSubmission(
        failure: toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }
}

/// In-flight disconnect operation.
class BlengDisconnect {
  BlengDisconnect(this._disconnect);

  final ffi.CentralDisconnectInterface _disconnect;

  Future<BlengReceipt> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengReceipt(failure: invalidTimeout);
    }
    try {
      await _disconnect.wait(timeoutMs: timeoutMs);
      return const BlengReceipt();
    } catch (error) {
      return BlengReceipt(
        failure: toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _disconnect.cancel());
    } catch (error) {
      return BlengReceipt(
        failure: toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }
}

bool _alwaysAvailable() => true;
