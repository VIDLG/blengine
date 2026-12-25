import '../generated/bleng_core.dart' as core;
import '../generated/bleng_ffi.dart' as ffi;
import 'errors.dart';
import 'gatt.dart';

const String _connectionBridgeMessage = 'Native connection bridge failed.';

/// Owner-scoped live BLE connection capability.
class BlengConnection {
  BlengConnection(
    this._connection, [
    this._isOwnerAvailable = _alwaysAvailable,
  ]);

  final ffi.CentralConnectionInterface _connection;
  final bool Function() _isOwnerAvailable;

  /// Cached local name of the connected peer, if known.
  String? get localName {
    try {
      return _connection.localName();
    } catch (_) {
      return null;
    }
  }

  /// Whether this connection capability currently observes an active link.
  bool get isConnected {
    try {
      return _connection.isConnected();
    } catch (_) {
      return false;
    }
  }

  /// Waits up to [timeout] for the retained end of this connection.
  Future<BlengEnd> awaitEnd([
    Duration timeout = defaultOperationTimeout,
  ]) async {
    final timeoutMs = durationToTimeoutMs(timeout);
    try {
      final end = await _connection.awaitEnd(timeoutMs: timeoutMs);
      return toConnectionEnd(end);
    } on BlengOperationException {
      rethrow;
    } catch (error) {
      throw BlengOperationException(
        toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  /// Whether [other] refers to the same native connection generation.
  bool sameConnection(BlengConnection other) {
    final selfNative = _connection;
    final otherNative = other._connection;
    if (selfNative is ffi.CentralConnection &&
        otherNative is ffi.CentralConnection) {
      try {
        return selfNative.sameConnection(other: otherNative);
      } catch (_) {
        return false;
      }
    }
    return identical(selfNative, otherNative);
  }

  /// Submits a disconnect operation.
  BlengOperation<void> beginDisconnect() {
    try {
      final op = _connection.beginDisconnect();
      return BlengOperation<void>(
        wait: (timeoutMs) => op.wait(timeoutMs: timeoutMs),
        cancel: op.cancel,
        bridgeMessage: _connectionBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(
        toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  /// Submits a GATT service/characteristic/descriptor discovery.
  BlengOperation<BlengGattSession> beginDiscoverGatt() {
    try {
      final op = _connection.beginDiscoverGatt();
      return BlengOperation<BlengGattSession>(
        wait: (timeoutMs) async {
          final session = await op.wait(timeoutMs: timeoutMs);
          return BlengGattSession(session, _isOwnerAvailable);
        },
        cancel: op.cancel,
        bridgeMessage: _connectionBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(
        toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  /// Submits a connected RSSI read.
  BlengOperation<int> beginReadRssi() {
    try {
      final op = _connection.beginReadRssi();
      return BlengOperation<int>(
        wait: (timeoutMs) => op.wait(timeoutMs: timeoutMs),
        cancel: op.cancel,
        bridgeMessage: _connectionBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(
        toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  /// Submits an ATT MTU snapshot query.
  BlengOperation<core.MtuInfo> beginQueryMtu() {
    try {
      final op = _connection.beginQueryMtu();
      return BlengOperation<core.MtuInfo>(
        wait: (timeoutMs) => op.wait(timeoutMs: timeoutMs),
        cancel: op.cancel,
        bridgeMessage: _connectionBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(
        toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  /// Submits an ATT MTU negotiation request (`23..517`).
  BlengOperation<core.MtuInfo> beginRequestMtu(int mtu) {
    final invalidMtu = validateMtu(mtu);
    if (invalidMtu != null) {
      throw BlengOperationException(invalidMtu);
    }
    try {
      final op = _connection.beginRequestMtu(mtu: mtu);
      return BlengOperation<core.MtuInfo>(
        wait: (timeoutMs) => op.wait(timeoutMs: timeoutMs),
        cancel: op.cancel,
        bridgeMessage: _connectionBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(
        toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  /// Submits a live connection TX/RX PHY query.
  BlengOperation<core.PhyInfo> beginQueryPhy() {
    try {
      final op = _connection.beginQueryPhy();
      return BlengOperation<core.PhyInfo>(
        wait: (timeoutMs) => op.wait(timeoutMs: timeoutMs),
        cancel: op.cancel,
        bridgeMessage: _connectionBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(
        toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  /// Submits a preferred TX/RX PHY negotiation request.
  BlengOperation<core.PhyInfo> beginRequestPhy(core.PhyPreference preference) {
    final invalidPhy = validatePhyPreference(preference);
    if (invalidPhy != null) {
      throw BlengOperationException(invalidPhy);
    }
    try {
      final op = _connection.beginRequestPhy(preference: preference);
      return BlengOperation<core.PhyInfo>(
        wait: (timeoutMs) => op.wait(timeoutMs: timeoutMs),
        cancel: op.cancel,
        bridgeMessage: _connectionBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(
        toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  /// Submits a connection priority hint.
  BlengOperation<void> beginSetConnectionPriority(
    core.ConnectionPriority priority,
  ) {
    try {
      final op = _connection.beginSetConnectionPriority(priority: priority);
      return BlengOperation<void>(
        wait: (timeoutMs) => op.wait(timeoutMs: timeoutMs),
        cancel: op.cancel,
        bridgeMessage: _connectionBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(
        toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  /// Submits a GATT cache refresh.
  BlengOperation<void> beginGattCacheRefresh() {
    try {
      final op = _connection.beginRefreshGattCache();
      return BlengOperation<void>(
        wait: (timeoutMs) => op.wait(timeoutMs: timeoutMs),
        cancel: op.cancel,
        bridgeMessage: _connectionBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(
        toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  /// Submits a bond creation request.
  BlengBond beginBond({String? pin}) {
    try {
      return BlengBond(_connection.beginCreateBond(pin: pin));
    } catch (error) {
      throw BlengOperationException(
        toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  /// Submits a bond removal request.
  BlengBond beginRemoveBond() {
    try {
      return BlengBond(_connection.beginRemoveBond());
    } catch (error) {
      throw BlengOperationException(
        toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }
}

bool _alwaysAvailable() => true;
