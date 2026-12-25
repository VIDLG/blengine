import '../generated/bleng_ffi.dart' as ffi;
import 'connection.dart';
import 'errors.dart';

const String _connectionBridgeMessage = 'Native connection bridge failed.';

/// Owner-scoped peripheral capability discovered by scan or adopted from inventory.
class BlengPeripheral {
  BlengPeripheral(
    this._peripheral, [
    this._isOwnerAvailable = _alwaysAvailable,
  ]);

  final ffi.CentralPeripheralInterface _peripheral;
  final bool Function() _isOwnerAvailable;

  /// Stable owner-scoped peripheral key.
  String get key {
    try {
      return _peripheral.key();
    } catch (_) {
      return '';
    }
  }

  /// Advertised or cached local name, if reported.
  String? get localName {
    try {
      return _peripheral.localName();
    } catch (_) {
      return null;
    }
  }

  /// Whether [other] refers to the same native peripheral identity.
  bool samePeripheral(BlengPeripheral other) {
    final selfNative = _peripheral;
    final otherNative = other._peripheral;
    if (selfNative is ffi.CentralPeripheral &&
        otherNative is ffi.CentralPeripheral) {
      try {
        return selfNative.samePeripheral(other: otherNative);
      } catch (_) {
        return false;
      }
    }
    return identical(selfNative, otherNative);
  }

  /// Submits a direct connection attempt.
  BlengOperation<BlengConnection> beginConnect() => _submit(false);

  /// Submits a standing auto-connect attempt (fails with `not_supported` where unsupported).
  BlengOperation<BlengConnection> beginAutoConnect() => _submit(true);

  BlengOperation<BlengConnection> _submit(bool autoConnect) {
    try {
      final connect = _peripheral.beginConnect(autoConnect: autoConnect);
      return BlengOperation<BlengConnection>(
        wait: (timeoutMs) async {
          final connection = await connect.wait(timeoutMs: timeoutMs);
          return BlengConnection(connection, _isOwnerAvailable);
        },
        cancel: connect.cancel,
        bridgeMessage: _connectionBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(
        toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }
}

bool _alwaysAvailable() => true;
