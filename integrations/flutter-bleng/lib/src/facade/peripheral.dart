import '../generated/bleng_ffi.dart' as ffi;
import 'connection.dart';
import 'errors.dart';

const String _connectionBridgeMessage = 'Native connection bridge failed.';

/// Submission result of [BlengPeripheral.beginConnect] or [BlengPeripheral.beginAutoConnect].
class BlengConnectSubmission {
  const BlengConnectSubmission({this.connect, this.failure});

  final BlengConnect? connect;
  final BlengFailureInfo? failure;
}

/// Terminal result of [BlengConnect.wait].
class BlengConnectResult {
  const BlengConnectResult({this.connection, this.failure});

  final BlengConnection? connection;
  final BlengFailureInfo? failure;
}

/// Owner-scoped peripheral capability discovered by scan or adopted from inventory.
class BlengPeripheral {
  BlengPeripheral(
    this._peripheral, [
    this._isOwnerAvailable = _alwaysAvailable,
  ]);

  final ffi.CentralPeripheralInterface _peripheral;
  final bool Function() _isOwnerAvailable;

  String key() {
    try {
      return _peripheral.key();
    } catch (_) {
      return '';
    }
  }

  String? localName() {
    try {
      return _peripheral.localName();
    } catch (_) {
      return null;
    }
  }

  bool samePeripheral(BlengPeripheral other) {
    final selfNative = _peripheral;
    final otherNative = other._peripheral;
    if (selfNative is ffi.CentralPeripheral &&
        otherNative is ffi.CentralPeripheral) {
      return selfNative.samePeripheral(other: otherNative);
    }
    return identical(selfNative, otherNative);
  }

  BlengConnectSubmission beginConnect() => _submit(false);

  BlengConnectSubmission beginAutoConnect() => _submit(true);

  BlengConnectSubmission _submit(bool autoConnect) {
    try {
      return BlengConnectSubmission(
        connect: BlengConnect(
          _peripheral.beginConnect(autoConnect: autoConnect),
          _isOwnerAvailable,
        ),
      );
    } catch (error) {
      return BlengConnectSubmission(
        failure: toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }
}

/// In-flight connection attempt with bounded wait and independent cancellation.
class BlengConnect {
  BlengConnect(this._connect, [this._isOwnerAvailable = _alwaysAvailable]);

  final ffi.CentralConnectInterface _connect;
  final bool Function() _isOwnerAvailable;

  Future<BlengConnectResult> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengConnectResult(failure: invalidTimeout);
    }
    try {
      final connection = await _connect.wait(timeoutMs: timeoutMs);
      return BlengConnectResult(
        connection: BlengConnection(connection, _isOwnerAvailable),
      );
    } catch (error) {
      return BlengConnectResult(
        failure: toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _connect.cancel());
    } catch (error) {
      return BlengReceipt(
        failure: toFfiFailure(error, _connectionBridgeMessage),
      );
    }
  }
}

bool _alwaysAvailable() => true;
