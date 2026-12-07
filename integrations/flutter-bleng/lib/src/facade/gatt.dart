import 'dart:collection';
import 'dart:typed_data';

import '../generated/bleng_core.dart' as core;
import '../generated/bleng_ffi.dart' as ffi;
import 'errors.dart';

const String _gattBridgeMessage = 'Native GATT bridge failed.';
const int _notificationBatchSize = 64;

/// Whether a discovered GATT service is primary or secondary.
enum BlengServiceKind { primary, secondary }

class BlengGattDiscoverySubmission {
  const BlengGattDiscoverySubmission({this.discovery, this.failure});

  final BlengGattDiscovery? discovery;
  final BlengFailureInfo? failure;
}

class BlengGattDiscoveryResult {
  const BlengGattDiscoveryResult({this.session, this.failure});

  final BlengGattSession? session;
  final BlengFailureInfo? failure;
}

class BlengReadSubmission {
  const BlengReadSubmission({this.read, this.failure});

  final BlengRead? read;
  final BlengFailureInfo? failure;
}

class BlengReadResult {
  const BlengReadResult({this.value, this.failure});

  final Uint8List? value;
  final BlengFailureInfo? failure;
}

class BlengWriteSubmission {
  const BlengWriteSubmission({this.write, this.failure});

  final BlengWrite? write;
  final BlengFailureInfo? failure;
}

class BlengDescriptorReadSubmission {
  const BlengDescriptorReadSubmission({this.read, this.failure});

  final BlengDescriptorRead? read;
  final BlengFailureInfo? failure;
}

class BlengDescriptorReadResult {
  const BlengDescriptorReadResult({this.value, this.failure});

  final Uint8List? value;
  final BlengFailureInfo? failure;
}

class BlengDescriptorWriteSubmission {
  const BlengDescriptorWriteSubmission({this.write, this.failure});

  final BlengDescriptorWrite? write;
  final BlengFailureInfo? failure;
}

class BlengRssiSubmission {
  const BlengRssiSubmission({this.rssi, this.failure});

  final BlengRssi? rssi;
  final BlengFailureInfo? failure;
}

class BlengRssiResult {
  const BlengRssiResult({this.rssi, this.failure});

  final int? rssi;
  final BlengFailureInfo? failure;
}

class BlengMtuSubmission {
  const BlengMtuSubmission({this.mtu, this.failure});

  final BlengMtu? mtu;
  final BlengFailureInfo? failure;
}

class BlengMtuResult {
  const BlengMtuResult({this.info, this.failure});

  final core.MtuInfo? info;
  final BlengFailureInfo? failure;
}

class BlengPrioritySubmission {
  const BlengPrioritySubmission({this.priority, this.failure});

  final BlengPriority? priority;
  final BlengFailureInfo? failure;
}

class BlengGattCacheRefreshSubmission {
  const BlengGattCacheRefreshSubmission({this.refresh, this.failure});

  final BlengGattCacheRefresh? refresh;
  final BlengFailureInfo? failure;
}

class BlengBondSubmission {
  const BlengBondSubmission({this.bond, this.failure});

  final BlengBond? bond;
  final BlengFailureInfo? failure;
}

class BlengBondResult {
  const BlengBondResult({this.state, this.failure});

  final core.BondState? state;
  final BlengFailureInfo? failure;
}

class BlengBondProgressResult {
  const BlengBondProgressResult({this.state, this.ended, this.failure});

  final core.BondState? state;
  final bool? ended;
  final BlengFailureInfo? failure;
}

class BlengSubscriptionSubmission {
  const BlengSubscriptionSubmission({this.notifications, this.failure});

  final BlengSubscription? notifications;
  final BlengFailureInfo? failure;
}

class BlengSubscriptionResult {
  const BlengSubscriptionResult({this.mode, this.failure});

  final core.NotificationMode? mode;
  final BlengFailureInfo? failure;
}

class BlengSubscriptionNext {
  const BlengSubscriptionNext({this.value, this.ended, this.failure});

  final Uint8List? value;
  final BlengEnd? ended;
  final BlengFailureInfo? failure;
}

class BlengSubscriptionDisableSubmission {
  const BlengSubscriptionDisableSubmission({this.disable, this.failure});

  final BlengSubscriptionDisable? disable;
  final BlengFailureInfo? failure;
}

/// Discovered GATT topology bound to one connection generation.
class BlengGattSession {
  BlengGattSession(
    this._session, [
    this._isOwnerAvailable = _alwaysAvailable,
  ]);

  final ffi.CentralGattSessionInterface _session;
  final bool Function() _isOwnerAvailable;

  List<BlengGattService> services() {
    try {
      return _session
          .services()
          .map((service) => BlengGattService._(_session, service, _isOwnerAvailable))
          .toList();
    } catch (_) {
      return const <BlengGattService>[];
    }
  }

  bool sameSession(BlengGattSession other) {
    final selfNative = _session;
    final otherNative = other._session;
    if (selfNative is ffi.CentralGattSession &&
        otherNative is ffi.CentralGattSession) {
      return selfNative.sameSession(other: otherNative);
    }
    return identical(selfNative, otherNative);
  }
}

class BlengGattService {
  BlengGattService._(this._session, this._service, this._isOwnerAvailable);

  final ffi.CentralGattSessionInterface _session;
  final ffi.ForeignGattService _service;
  final bool Function() _isOwnerAvailable;

  String uuid() => _service.uuid.value;

  BlengServiceKind kind() =>
      _service.primary ? BlengServiceKind.primary : BlengServiceKind.secondary;

  List<BlengGattCharacteristic> characteristics() => _service.characteristics
      .map(
        (characteristic) =>
            BlengGattCharacteristic._(_session, characteristic, _isOwnerAvailable),
      )
      .toList();
}

class BlengGattCharacteristic {
  BlengGattCharacteristic._(
    this._session,
    this._characteristic,
    this._isOwnerAvailable,
  );

  final ffi.CentralGattSessionInterface _session;
  final ffi.ForeignGattCharacteristic _characteristic;
  final bool Function() _isOwnerAvailable;

  String uuid() => _characteristic.uuid.value;

  core.CharacteristicProperties properties() => _characteristic.properties;

  List<BlengGattDescriptor> descriptors() => _characteristic.descriptors
      .map(
        (descriptor) =>
            BlengGattDescriptor._(_session, _characteristic.id, descriptor),
      )
      .toList();

  BlengReadSubmission beginRead() {
    try {
      return BlengReadSubmission(
        read: BlengRead(
          _session.beginReadCharacteristic(characteristicId: _characteristic.id),
        ),
      );
    } catch (error) {
      return BlengReadSubmission(
        failure: toFfiFailure(error, _gattBridgeMessage),
      );
    }
  }

  BlengWriteSubmission beginWrite(Uint8List value, core.WriteType writeType) {
    try {
      return BlengWriteSubmission(
        write: BlengWrite(
          _session.beginWriteCharacteristic(
            characteristicId: _characteristic.id,
            value: Uint8List.fromList(value),
            writeType: writeType,
          ),
        ),
      );
    } catch (error) {
      return BlengWriteSubmission(
        failure: toFfiFailure(error, _gattBridgeMessage),
      );
    }
  }

  BlengSubscriptionSubmission beginSubscription([
    core.NotificationModeRequest mode =
        core.NotificationModeRequest.platformDefault,
  ]) {
    try {
      return BlengSubscriptionSubmission(
        notifications: BlengSubscription(
          _session.beginEnableNotifications(
            characteristicId: _characteristic.id,
            mode: mode,
          ),
          _isOwnerAvailable,
        ),
      );
    } catch (error) {
      return BlengSubscriptionSubmission(
        failure: toFfiFailure(error, _gattBridgeMessage),
      );
    }
  }
}

class BlengGattDescriptor {
  BlengGattDescriptor._(
    this._session,
    this._characteristicId,
    this._descriptor,
  );

  final ffi.CentralGattSessionInterface _session;
  final int _characteristicId;
  final ffi.ForeignGattDescriptor _descriptor;

  String uuid() => _descriptor.uuid.value;

  BlengDescriptorReadSubmission beginRead() {
    try {
      return BlengDescriptorReadSubmission(
        read: BlengDescriptorRead(
          _session.beginReadDescriptor(
            characteristicId: _characteristicId,
            descriptorId: _descriptor.id,
          ),
        ),
      );
    } catch (error) {
      return BlengDescriptorReadSubmission(
        failure: toFfiFailure(error, _gattBridgeMessage),
      );
    }
  }

  BlengDescriptorWriteSubmission beginWrite(Uint8List value) {
    try {
      return BlengDescriptorWriteSubmission(
        write: BlengDescriptorWrite(
          _session.beginWriteDescriptor(
            characteristicId: _characteristicId,
            descriptorId: _descriptor.id,
            value: Uint8List.fromList(value),
          ),
        ),
      );
    } catch (error) {
      return BlengDescriptorWriteSubmission(
        failure: toFfiFailure(error, _gattBridgeMessage),
      );
    }
  }
}

class BlengGattDiscovery {
  BlengGattDiscovery(
    this._discovery, [
    this._isOwnerAvailable = _alwaysAvailable,
  ]);

  final ffi.CentralGattDiscoveryInterface _discovery;
  final bool Function() _isOwnerAvailable;

  Future<BlengGattDiscoveryResult> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengGattDiscoveryResult(failure: invalidTimeout);
    }
    try {
      final session = await _discovery.wait(timeoutMs: timeoutMs);
      return BlengGattDiscoveryResult(
        session: BlengGattSession(session, _isOwnerAvailable),
      );
    } catch (error) {
      return BlengGattDiscoveryResult(
        failure: toFfiFailure(error, _gattBridgeMessage),
      );
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _discovery.cancel());
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }
}

class BlengRead {
  BlengRead(this._read);

  final ffi.CentralReadInterface _read;

  Future<BlengReadResult> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengReadResult(failure: invalidTimeout);
    }
    try {
      final bytes = await _read.wait(timeoutMs: timeoutMs);
      return BlengReadResult(value: Uint8List.fromList(bytes));
    } catch (error) {
      return BlengReadResult(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _read.cancel());
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }
}

class BlengWrite {
  BlengWrite(this._write);

  final ffi.CentralWriteInterface _write;

  Future<BlengReceipt> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengReceipt(failure: invalidTimeout);
    }
    try {
      await _write.wait(timeoutMs: timeoutMs);
      return const BlengReceipt();
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _write.cancel());
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }
}

class BlengDescriptorRead {
  BlengDescriptorRead(this._read);

  final ffi.CentralDescriptorReadInterface _read;

  Future<BlengDescriptorReadResult> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengDescriptorReadResult(failure: invalidTimeout);
    }
    try {
      final bytes = await _read.wait(timeoutMs: timeoutMs);
      return BlengDescriptorReadResult(value: Uint8List.fromList(bytes));
    } catch (error) {
      return BlengDescriptorReadResult(
        failure: toFfiFailure(error, _gattBridgeMessage),
      );
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _read.cancel());
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }
}

class BlengDescriptorWrite {
  BlengDescriptorWrite(this._write);

  final ffi.CentralDescriptorWriteInterface _write;

  Future<BlengReceipt> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengReceipt(failure: invalidTimeout);
    }
    try {
      await _write.wait(timeoutMs: timeoutMs);
      return const BlengReceipt();
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _write.cancel());
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }
}

class BlengRssi {
  BlengRssi(this._rssi);

  final ffi.CentralRssiInterface _rssi;

  Future<BlengRssiResult> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengRssiResult(failure: invalidTimeout);
    }
    try {
      return BlengRssiResult(rssi: await _rssi.wait(timeoutMs: timeoutMs));
    } catch (error) {
      return BlengRssiResult(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _rssi.cancel());
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }
}

class BlengMtu {
  BlengMtu(this._mtu);

  final ffi.CentralMtuInterface _mtu;

  Future<BlengMtuResult> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengMtuResult(failure: invalidTimeout);
    }
    try {
      return BlengMtuResult(info: await _mtu.wait(timeoutMs: timeoutMs));
    } catch (error) {
      return BlengMtuResult(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _mtu.cancel());
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }
}

class BlengPriority {
  BlengPriority(this._priority);

  final ffi.CentralConnectionPriorityInterface _priority;

  Future<BlengReceipt> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengReceipt(failure: invalidTimeout);
    }
    try {
      await _priority.wait(timeoutMs: timeoutMs);
      return const BlengReceipt();
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _priority.cancel());
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }
}

class BlengGattCacheRefresh {
  BlengGattCacheRefresh(this._refresh);

  final ffi.CentralRefreshGattCacheInterface _refresh;

  Future<BlengReceipt> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengReceipt(failure: invalidTimeout);
    }
    try {
      await _refresh.wait(timeoutMs: timeoutMs);
      return const BlengReceipt();
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _refresh.cancel());
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }
}

class BlengBond {
  BlengBond(this._bond);

  final ffi.CentralBondInterface _bond;

  Future<BlengBondResult> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengBondResult(failure: invalidTimeout);
    }
    try {
      return BlengBondResult(state: await _bond.wait(timeoutMs: timeoutMs));
    } catch (error) {
      return BlengBondResult(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _bond.cancel());
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }

  Future<BlengBondProgressResult> nextState(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengBondProgressResult(failure: invalidTimeout);
    }
    try {
      final progress = await _bond.nextState(timeoutMs: timeoutMs);
      if (progress is ffi.StateForeignBondProgress) {
        return BlengBondProgressResult(
          state: progress.state,
          ended: progress.ended,
        );
      }
      if (progress is ffi.EndedForeignBondProgress) {
        return const BlengBondProgressResult(ended: true);
      }
      return BlengBondProgressResult(
        failure: bridgeFailure(core.FailureDomain.delivery, _gattBridgeMessage),
      );
    } catch (error) {
      return BlengBondProgressResult(
        failure: toFfiFailure(error, _gattBridgeMessage),
      );
    }
  }
}

class BlengSubscription {
  BlengSubscription(
    this._notifications, [
    this._isOwnerAvailable = _alwaysAvailable,
  ]);

  final ffi.CentralNotificationsInterface _notifications;
  final bool Function() _isOwnerAvailable;

  final Queue<BlengSubscriptionNext> _buffered = Queue<BlengSubscriptionNext>();
  bool _detached = false;
  int _generation = 0;

  Future<BlengSubscriptionResult> waitUntilEnabled(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengSubscriptionResult(failure: invalidTimeout);
    }
    try {
      final actualMode = await _notifications.wait(timeoutMs: timeoutMs);
      return BlengSubscriptionResult(mode: actualMode);
    } catch (error) {
      return BlengSubscriptionResult(
        failure: toFfiFailure(error, _gattBridgeMessage),
      );
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _notifications.cancel());
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }

  Future<BlengSubscriptionNext> nextEvent(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengSubscriptionNext(failure: invalidTimeout);
    }
    if (_detached) {
      return const BlengSubscriptionNext(
        failure: BlengFailureInfo(
          domain: core.FailureDomain.delivery,
          code: 'delivery.detached',
          message: 'notification observation was detached',
        ),
      );
    }
    if (!_isOwnerAvailable()) {
      _buffered.clear();
      return const BlengSubscriptionNext(
        ended: BlengEnd(reason: BlengEndReason.ownerClosed),
      );
    }
    if (_buffered.isNotEmpty) {
      return _buffered.removeFirst();
    }
    final generation = _generation;
    try {
      final batch = await _notifications.nextObservations(
        maxValues: _notificationBatchSize,
        timeoutMs: timeoutMs,
      );
      final items = _toSubscriptionBatch(batch);
      if (_detached || _generation != generation) {
        return const BlengSubscriptionNext(
          failure: BlengFailureInfo(
            domain: core.FailureDomain.delivery,
            code: 'delivery.detached',
            message: 'notification observation was detached',
          ),
        );
      }
      if (!_isOwnerAvailable()) {
        _buffered.clear();
        return const BlengSubscriptionNext(
          ended: BlengEnd(reason: BlengEndReason.ownerClosed),
        );
      }
      final first = items.first;
      for (var i = 1; i < items.length; i++) {
        _buffered.addLast(items[i]);
      }
      return first;
    } catch (error) {
      return BlengSubscriptionNext(
        failure: toFfiFailure(error, _gattBridgeMessage),
      );
    }
  }

  BlengSubscriptionDisableSubmission beginDisable() {
    try {
      return BlengSubscriptionDisableSubmission(
        disable: BlengSubscriptionDisable(_notifications.beginDisable()),
      );
    } catch (error) {
      return BlengSubscriptionDisableSubmission(
        failure: toFfiFailure(error, _gattBridgeMessage),
      );
    }
  }

  void detach() {
    _detached = true;
    _generation += 1;
    _buffered.clear();
    try {
      _notifications.detach();
    } catch (_) {
      // Detach is observation-only; there is no native teardown to report.
    }
  }

  void dispose() => detach();
}

class BlengSubscriptionDisable {
  BlengSubscriptionDisable(this._disable);

  final ffi.CentralNotificationDisableInterface _disable;

  Future<BlengReceipt> wait(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengReceipt(failure: invalidTimeout);
    }
    try {
      await _disable.wait(timeoutMs: timeoutMs);
      return const BlengReceipt();
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }

  Future<BlengReceipt> cancel() async {
    try {
      return toCancelReceipt(await _disable.cancel());
    } catch (error) {
      return BlengReceipt(failure: toFfiFailure(error, _gattBridgeMessage));
    }
  }
}

List<BlengSubscriptionNext> _toSubscriptionBatch(
  ffi.ForeignNotificationBatch batch,
) {
  final items = <BlengSubscriptionNext>[
    for (final bytes in batch.values)
      BlengSubscriptionNext(value: Uint8List.fromList(bytes)),
  ];
  if (batch.ended != null) {
    items.add(
      BlengSubscriptionNext(
        ended: BlengEnd(reason: notificationEndReasonOf(batch.ended!)),
      ),
    );
  }
  if (items.isEmpty) {
    return <BlengSubscriptionNext>[
      BlengSubscriptionNext(
        failure: bridgeFailure(core.FailureDomain.delivery, _gattBridgeMessage),
      ),
    ];
  }
  return items;
}

bool _alwaysAvailable() => true;
