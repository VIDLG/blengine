import 'dart:typed_data';

import 'package:flutter_bleng/flutter_bleng.dart';
import 'package:flutter_bleng/src/facade/scan.dart';
import 'package:flutter_bleng/src/generated/bleng_ffi.dart' as ffi;
import 'package:flutter_test/flutter_test.dart';

class _FakePeripheral implements ffi.CentralPeripheral {
  _FakePeripheral(this._key, [this._name]);

  final String _key;
  final String? _name;

  @override
  String key() => _key;

  @override
  String? localName() => _name;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeScan implements ffi.CentralScanInterface {
  _FakeScan(this._batches);

  final List<ffi.ForeignScanBatch> _batches;
  int pullCalls = 0;
  bool detached = false;

  @override
  Future<void> waitStarted({required int timeoutMs}) async {}

  @override
  Future<CancelOutcome> cancelStart() async => CancelOutcome.alreadyTerminal;

  @override
  bool isScanning() => !detached;

  @override
  Future<ffi.ForeignScanBatch> nextObservations({
    required int maxItems,
    required int timeoutMs,
  }) async {
    pullCalls += 1;
    return _batches.removeAt(0);
  }

  @override
  void detach() {
    detached = true;
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeNotifications implements ffi.CentralNotificationsInterface {
  _FakeNotifications(this._batches);

  final List<ffi.ForeignNotificationBatch> _batches;
  int pullCalls = 0;
  bool detached = false;

  @override
  Future<NotificationMode?> wait({required int timeoutMs}) async =>
      NotificationMode.notification;

  @override
  Future<CancelOutcome> cancel() async => CancelOutcome.alreadyTerminal;

  @override
  Future<ffi.ForeignNotificationBatch> nextObservations({
    required int maxValues,
    required int timeoutMs,
  }) async {
    pullCalls += 1;
    return _batches.removeAt(0);
  }

  @override
  void detach() {
    detached = true;
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  group('BlengScan batching and detach', () {
    test('drains buffered advertisements from one native batch before pulling again', () async {
      final ad1 = ffi.ForeignScanAdvertisement(
        peripheral: _FakePeripheral('k1', 'DK-A'),
        localName: 'DK-A',
        advertisedServices: <BluetoothUuid>[BluetoothUuid(value: '0000180d-0000-1000-8000-00805f9b34fb')],
        manufacturerData: <ManufacturerData>[
          ManufacturerData(companyId: 0x0059, payload: Uint8List.fromList(<int>[1, 2])),
        ],
        serviceData: const <ServiceData>[],
        rssi: -52,
        connectable: true,
      );
      final fake = _FakeScan(<ffi.ForeignScanBatch>[
        ffi.ForeignScanBatch(
          advertisements: <ffi.ForeignScanAdvertisement>[ad1],
          ended: ffi.ForeignScanEnd(reason: ffi.ForeignScanEndReason.requested),
        ),
      ]);

      final scan = BlengScan(fake);
      expect((await scan.waitUntilStarted(1000)).isOk, isTrue);

      final invalid = await scan.nextEvent(0);
      expect(invalid.failure?.code, 'invalid_timeout');
      expect(fake.pullCalls, 0);

      final first = await scan.nextEvent(1000);
      expect(first.advertisement?.localName, 'DK-A');
      expect(first.advertisement?.rssi, -52);
      expect(fake.pullCalls, 1);

      final second = await scan.nextEvent(1000);
      expect(second.ended?.reason, BlengEndReason.requested);
      expect(fake.pullCalls, 1);

      scan.detach();
      final afterDetach = await scan.nextEvent(1000);
      expect(afterDetach.failure?.code, 'delivery.detached');
      expect(fake.detached, isTrue);
    });

    test('reports ownerClosed without pulling once owner is unavailable', () async {
      var available = true;
      final fake = _FakeScan(<ffi.ForeignScanBatch>[]);
      final scan = BlengScan(fake, () => available);
      available = false;

      final next = await scan.nextEvent(1000);
      expect(next.ended?.reason, BlengEndReason.ownerClosed);
      expect(fake.pullCalls, 0);
    });
  });

  group('BlengSubscription batching and detach', () {
    test('drains buffered values then ended from one batch', () async {
      final fake = _FakeNotifications(<ffi.ForeignNotificationBatch>[
        ffi.ForeignNotificationBatch(
          values: <Uint8List>[
            Uint8List.fromList(<int>[0xAA, 0xBB]),
            Uint8List.fromList(<int>[0xCC]),
          ],
          ended: ffi.ForeignNotificationEndReason.disabled,
        ),
      ]);

      final sub = BlengSubscription(fake);
      final enabled = await sub.waitUntilEnabled(1000);
      expect(enabled.mode, NotificationMode.notification);

      final v1 = await sub.nextEvent(1000);
      expect(v1.value, Uint8List.fromList(<int>[0xAA, 0xBB]));
      final v2 = await sub.nextEvent(1000);
      expect(v2.value, Uint8List.fromList(<int>[0xCC]));
      final end = await sub.nextEvent(1000);
      expect(end.ended?.reason, BlengEndReason.requested);
      expect(fake.pullCalls, 1);

      sub.dispose();
      expect((await sub.nextEvent(1000)).failure?.code, 'delivery.detached');
    });
  });

  group('submitScan input validation', () {
    test('rejects out-of-range numeric ScanOptions fields before FFI lowering', () {
      final owner = ScanOwner(
        central: _ThrowingCentral(),
        isAvailable: () => true,
      );
      final invalidCases = <ScanOptions>[
        ScanOptions(
          serviceUuids: const <BluetoothUuid>[],
          allowDuplicates: false,
          companyId: -1,
        ),
        ScanOptions(
          serviceUuids: const <BluetoothUuid>[],
          allowDuplicates: false,
          minRssi: -40000,
        ),
        ScanOptions(
          serviceUuids: const <BluetoothUuid>[],
          allowDuplicates: false,
          android: AndroidScanOptions(reportDelayMs: -5),
        ),
      ];
      for (final options in invalidCases) {
        expect(
          () => submitScan(owner, options),
          throwsA(
            isA<BlengOperationException>()
                .having((e) => e.failure.domain, 'domain', FailureDomain.input)
                .having((e) => e.failure.code, 'code', 'invalid_scan_options'),
          ),
        );
      }
    });
  });
}

class _ThrowingCentral implements ffi.CentralInterface {
  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw StateError('native should not be called');
}
