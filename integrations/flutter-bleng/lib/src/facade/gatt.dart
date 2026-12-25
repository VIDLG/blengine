import 'dart:typed_data';

import '../generated/bleng_core.dart' as core;
import '../generated/bleng_ffi.dart' as ffi;
import 'errors.dart';

const String _gattBridgeMessage = 'Native GATT bridge failed.';
const int _notificationBatchSize = 64;

/// Whether a discovered GATT service is primary or secondary.
enum BlengServiceKind { primary, secondary }

/// One progress step emitted by [BlengBond.nextState].
sealed class BlengBondProgress {
  const BlengBondProgress();
}

/// Platform-reported bond state transition (`ended` is true on the final transition).
final class BlengBondStateProgress extends BlengBondProgress {
  const BlengBondStateProgress({required this.state, required this.ended});

  final core.BondState state;
  final bool ended;
}

/// Retained end of the bond progress lane after settlement.
final class BlengBondEndedProgress extends BlengBondProgress {
  const BlengBondEndedProgress();
}

/// One event yielded by [BlengSubscription].
sealed class BlengSubscriptionEvent {
  const BlengSubscriptionEvent();
}

/// A notification or indication payload delivered by the peer.
final class BlengSubscriptionValue extends BlengSubscriptionEvent {
  const BlengSubscriptionValue(this.value);

  final Uint8List value;
}

/// Terminal event on a notification/indication subscription lane.
final class BlengSubscriptionEnded extends BlengSubscriptionEvent {
  const BlengSubscriptionEnded(this.end);

  final BlengEnd end;
}

/// Discovered GATT topology bound to one connection generation.
class BlengGattSession {
  BlengGattSession(
    this._session, [
    this._isOwnerAvailable = _alwaysAvailable,
  ]);

  final ffi.CentralGattSessionInterface _session;
  final bool Function() _isOwnerAvailable;
  List<BlengGattService>? _services;

  /// Services discovered in this GATT session.
  List<BlengGattService> get services {
    final cached = _services;
    if (cached != null) {
      return cached;
    }
    try {
      final list = List<BlengGattService>.unmodifiable(
        _session.services().map(
          (service) => BlengGattService._(_session, service, _isOwnerAvailable),
        ),
      );
      _services = list;
      return list;
    } catch (_) {
      return const <BlengGattService>[];
    }
  }

  /// Waits up to [timeout] for this GATT discovery generation to become invalid.
  ///
  /// Invalidation is retained even if the link stays connected. A `bleng.timeout`
  /// leaves the session available for another wait.
  Future<void> awaitInvalidated([
    Duration timeout = defaultOperationTimeout,
  ]) async {
    final timeoutMs = durationToTimeoutMs(timeout);
    try {
      await _session.awaitInvalidated(timeoutMs: timeoutMs);
    } on BlengOperationException {
      rethrow;
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _gattBridgeMessage));
    }
  }

  /// Whether [other] refers to the same native GATT discovery generation.
  bool sameSession(BlengGattSession other) {
    final selfNative = _session;
    final otherNative = other._session;
    if (selfNative is ffi.CentralGattSession &&
        otherNative is ffi.CentralGattSession) {
      try {
        return selfNative.sameSession(other: otherNative);
      } catch (_) {
        return false;
      }
    }
    return identical(selfNative, otherNative);
  }
}

/// One discovered GATT service.
class BlengGattService {
  BlengGattService._(this._session, this._service, this._isOwnerAvailable);

  final ffi.CentralGattSessionInterface _session;
  final ffi.ForeignGattService _service;
  final bool Function() _isOwnerAvailable;

  String get uuid => _service.uuid.value;

  BlengServiceKind get kind =>
      _service.primary ? BlengServiceKind.primary : BlengServiceKind.secondary;

  List<BlengGattCharacteristic> get characteristics => _service.characteristics
      .map(
        (characteristic) => BlengGattCharacteristic._(
          _session,
          characteristic,
          _isOwnerAvailable,
        ),
      )
      .toList();
}

/// One discovered GATT characteristic.
class BlengGattCharacteristic {
  BlengGattCharacteristic._(
    this._session,
    this._characteristic,
    this._isOwnerAvailable,
  );

  final ffi.CentralGattSessionInterface _session;
  final ffi.ForeignGattCharacteristic _characteristic;
  final bool Function() _isOwnerAvailable;

  String get uuid => _characteristic.uuid.value;

  core.CharacteristicProperties get properties => _characteristic.properties;

  List<BlengGattDescriptor> get descriptors => _characteristic.descriptors
      .map(
        (descriptor) =>
            BlengGattDescriptor._(_session, _characteristic.id, descriptor),
      )
      .toList();

  /// Submits a characteristic read operation.
  BlengOperation<Uint8List> beginRead() {
    try {
      final op = _session.beginReadCharacteristic(
        characteristicId: _characteristic.id,
      );
      return BlengOperation<Uint8List>(
        wait: (timeoutMs) async =>
            Uint8List.fromList(await op.wait(timeoutMs: timeoutMs)),
        cancel: op.cancel,
        bridgeMessage: _gattBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _gattBridgeMessage));
    }
  }

  /// Submits a characteristic write operation.
  BlengOperation<void> beginWrite(Uint8List value, core.WriteType writeType) {
    try {
      final op = _session.beginWriteCharacteristic(
        characteristicId: _characteristic.id,
        value: Uint8List.fromList(value),
        writeType: writeType,
      );
      return BlengOperation<void>(
        wait: (timeoutMs) => op.wait(timeoutMs: timeoutMs),
        cancel: op.cancel,
        bridgeMessage: _gattBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _gattBridgeMessage));
    }
  }

  /// Submits a notification/indication subscription and returns its observation lane.
  ///
  /// Only Android API 33+ supports reads of this characteristic while notifications
  /// are stably enabled. During enable and disable, writes queue and reads fail.
  BlengSubscription beginSubscription([
    core.NotificationModeRequest mode =
        core.NotificationModeRequest.platformDefault,
  ]) {
    try {
      return BlengSubscription(
        _session.beginEnableNotifications(
          characteristicId: _characteristic.id,
          mode: mode,
        ),
        _isOwnerAvailable,
      );
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _gattBridgeMessage));
    }
  }
}

/// One discovered GATT descriptor.
class BlengGattDescriptor {
  BlengGattDescriptor._(
    this._session,
    this._characteristicId,
    this._descriptor,
  );

  final ffi.CentralGattSessionInterface _session;
  final int _characteristicId;
  final ffi.ForeignGattDescriptor _descriptor;

  String get uuid => _descriptor.uuid.value;

  /// Submits a descriptor read operation.
  BlengOperation<Uint8List> beginRead() {
    try {
      final op = _session.beginReadDescriptor(
        characteristicId: _characteristicId,
        descriptorId: _descriptor.id,
      );
      return BlengOperation<Uint8List>(
        wait: (timeoutMs) async =>
            Uint8List.fromList(await op.wait(timeoutMs: timeoutMs)),
        cancel: op.cancel,
        bridgeMessage: _gattBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _gattBridgeMessage));
    }
  }

  /// Submits a descriptor write operation.
  BlengOperation<void> beginWrite(Uint8List value) {
    try {
      final op = _session.beginWriteDescriptor(
        characteristicId: _characteristicId,
        descriptorId: _descriptor.id,
        value: Uint8List.fromList(value),
      );
      return BlengOperation<void>(
        wait: (timeoutMs) => op.wait(timeoutMs: timeoutMs),
        cancel: op.cancel,
        bridgeMessage: _gattBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _gattBridgeMessage));
    }
  }
}

/// Submitted bond creation or removal operation with progress observation.
class BlengBond extends BlengOperation<core.BondState> {
  BlengBond(ffi.CentralBondInterface bond)
      : _bond = bond,
        super(
          wait: (timeoutMs) => bond.wait(timeoutMs: timeoutMs),
          cancel: bond.cancel,
          bridgeMessage: _gattBridgeMessage,
        );

  final ffi.CentralBondInterface _bond;

  /// Pulls the next bond progress step within [timeout].
  Future<BlengBondProgress> nextState([
    Duration timeout = defaultOperationTimeout,
  ]) async {
    final timeoutMs = durationToTimeoutMs(timeout);
    try {
      final progress = await _bond.nextState(timeoutMs: timeoutMs);
      if (progress is ffi.StateForeignBondProgress) {
        return BlengBondStateProgress(
          state: progress.state,
          ended: progress.ended,
        );
      }
      if (progress is ffi.EndedForeignBondProgress) {
        return const BlengBondEndedProgress();
      }
      throw BlengOperationException(
        bridgeFailure(core.FailureDomain.delivery, _gattBridgeMessage),
      );
    } on BlengOperationException {
      rethrow;
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _gattBridgeMessage));
    }
  }
}

/// Active notification/indication subscription with batched pull cursor and [Stream] view.
class BlengSubscription {
  BlengSubscription(
    this._notifications, [
    bool Function() isOwnerAvailable = _alwaysAvailable,
  ]) {
    _cursor = BatchedPullCursor<
      ffi.ForeignNotificationBatch,
      BlengSubscriptionEvent,
      BlengSubscriptionEnded
    >(
      detachedMessage: 'notification observation was detached',
      busyMessage: 'another notification pull is pending',
      bridgeMessage: _gattBridgeMessage,
      isOwnerAvailable: isOwnerAvailable,
      ownerClosedEvent: () => const BlengSubscriptionEnded(
        BlengEnd(reason: BlengEndReason.ownerClosed),
      ),
      pullRawBatch: (timeoutMs) => _notifications.nextObservations(
        maxValues: _notificationBatchSize,
        timeoutMs: timeoutMs,
      ),
      decodeBatch: _toSubscriptionBatch,
      detachNative: _notifications.detach,
    );
  }

  final ffi.CentralNotificationsInterface _notifications;
  late final BatchedPullCursor<
    ffi.ForeignNotificationBatch,
    BlengSubscriptionEvent,
    BlengSubscriptionEnded
  >
  _cursor;

  /// Waits up to [timeout] for the platform to confirm subscription enablement.
  ///
  /// Returns the effective [core.NotificationMode] reported by the platform, if any.
  Future<core.NotificationMode?> waitUntilEnabled([
    Duration timeout = defaultOperationTimeout,
  ]) async {
    final timeoutMs = durationToTimeoutMs(timeout);
    try {
      return await _notifications.wait(timeoutMs: timeoutMs);
    } on BlengOperationException {
      rethrow;
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _gattBridgeMessage));
    }
  }

  /// Requests cancellation of an in-flight enable submission.
  Future<core.CancelOutcome> cancelEnable() async {
    try {
      return await _notifications.cancel();
    } on BlengOperationException {
      rethrow;
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _gattBridgeMessage));
    }
  }

  /// Pulls the next notification value or terminal event within [timeout].
  Future<BlengSubscriptionEvent> nextEvent([
    Duration timeout = defaultOperationTimeout,
  ]) =>
      _cursor.nextEvent(timeout);

  /// Exposes this subscription's observation cursor as a Dart [Stream].
  ///
  /// Cancelling the stream subscription detaches local observation only; call [beginDisable]
  /// to disable notifications on the remote peer.
  Stream<BlengSubscriptionEvent> events({
    Duration pollTimeout = defaultStreamPollTimeout,
  }) =>
      _cursor.events(pollTimeout: pollTimeout);

  /// Submits a remote subscription disable operation.
  BlengOperation<void> beginDisable() {
    try {
      final op = _notifications.beginDisable();
      return BlengOperation<void>(
        wait: (timeoutMs) => op.wait(timeoutMs: timeoutMs),
        cancel: op.cancel,
        bridgeMessage: _gattBridgeMessage,
      );
    } catch (error) {
      throw BlengOperationException(toFfiFailure(error, _gattBridgeMessage));
    }
  }

  /// Detaches local observation without disabling notifications on the remote peer.
  void detach() => _cursor.detach();
}

List<BlengSubscriptionEvent> _toSubscriptionBatch(
  ffi.ForeignNotificationBatch batch,
) {
  final items = <BlengSubscriptionEvent>[
    for (final bytes in batch.values)
      BlengSubscriptionValue(Uint8List.fromList(bytes)),
  ];
  if (batch.ended != null) {
    items.add(
      BlengSubscriptionEnded(
        BlengEnd(reason: notificationEndReasonOf(batch.ended!)),
      ),
    );
  }
  if (items.isEmpty) {
    throw BlengOperationException(
      bridgeFailure(core.FailureDomain.delivery, _gattBridgeMessage),
    );
  }
  return items;
}

bool _alwaysAvailable() => true;
