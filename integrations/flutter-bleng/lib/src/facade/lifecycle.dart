import 'package:flutter/services.dart';

import '../generated/bleng_core.dart' as core;
import 'errors.dart';

/// Platform lifecycle hook for native bootstrap and process-level owner retention.
///
/// Production Flutter apps use [MethodChannelBlengLifecycleBridge], which delegates exclusively to
/// `BlengFlutterPlugin` on `dev.blengine.flutter/lifecycle` (zero BLE commands cross the channel).
/// Unit tests and headless harnesses may inject an alternate implementation.
abstract class BlengLifecycleBridge {
  /// Ensures native platform prerequisites are initialized (e.g. `BlengSeam.initialize(Context)`
  /// on Android) before constructing `Central`.
  Future<void> ensureReady();

  /// Retains an independent process-level native handle for [ownerId] so engine detachment
  /// retires the Rust central cleanly.
  Future<void> hold(int ownerId);

  /// Releases the process-level native hold for [ownerId] (or all holds when `null`).
  Future<void> retire(int? ownerId);
}

/// Default Flutter MethodChannel bridge to `BlengFlutterPlugin`.
class MethodChannelBlengLifecycleBridge implements BlengLifecycleBridge {
  const MethodChannelBlengLifecycleBridge([
    this._channel = const MethodChannel(channelName),
  ]);

  static const String channelName = 'dev.blengine.flutter/lifecycle';

  final MethodChannel _channel;

  @override
  Future<void> ensureReady() async {
    try {
      final ready = await _channel.invokeMethod<bool>('ensureReady');
      if (ready != true) {
        throw const BlengOperationException(
          BlengFailureInfo(
            domain: core.FailureDomain.lifecycle,
            code: 'lifecycle.platform_unavailable',
            message: 'Native BLEngine lifecycle plugin reported platform unavailable.',
          ),
        );
      }
    } on BlengOperationException {
      rethrow;
    } catch (error) {
      throw BlengOperationException(
        bridgeFailure(
          core.FailureDomain.lifecycle,
          'Native BLEngine lifecycle bootstrap failed: $error',
        ),
      );
    }
  }

  @override
  Future<void> hold(int ownerId) async {
    if (ownerId <= 0) {
      throw const BlengOperationException(
        BlengFailureInfo(
          domain: core.FailureDomain.lifecycle,
          code: 'lifecycle.invalid_owner_id',
          message: 'Native BLEngine owner id must be positive.',
        ),
      );
    }
    try {
      final held = await _channel.invokeMethod<bool>(
        'hold',
        <String, Object?>{'ownerId': ownerId.toString()},
      );
      if (held != true) {
        throw const BlengOperationException(
          BlengFailureInfo(
            domain: core.FailureDomain.lifecycle,
            code: 'lifecycle.hold_failed',
            message: 'Native BLEngine lifecycle plugin refused to retain central owner.',
          ),
        );
      }
    } on BlengOperationException {
      rethrow;
    } catch (error) {
      throw BlengOperationException(
        bridgeFailure(
          core.FailureDomain.lifecycle,
          'Native BLEngine hold failed: $error',
        ),
      );
    }
  }

  @override
  Future<void> retire(int? ownerId) async {
    try {
      await _channel.invokeMethod<void>(
        'retire',
        <String, Object?>{'ownerId': ownerId == null ? '' : ownerId.toString()},
      );
    } catch (error) {
      throw BlengOperationException(
        bridgeFailure(
          core.FailureDomain.lifecycle,
          'Native BLEngine retire failed: $error',
        ),
      );
    }
  }
}
