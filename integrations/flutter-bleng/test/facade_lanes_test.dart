import 'dart:async';
import 'dart:typed_data';

import 'package:flutter_bleng/flutter_bleng.dart';
import 'package:flutter_bleng/src/facade/adapter.dart';
import 'package:flutter_bleng/src/facade/errors.dart';
import 'package:flutter_bleng/src/facade/scan.dart';
import 'package:flutter_bleng/src/generated/bleng_core.dart' as core;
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
        advertisedServices: <core.BluetoothUuid>[
          core.BluetoothUuid(value: '0000180d-0000-1000-8000-00805f9b34fb'),
        ],
        manufacturerData: <ManufacturerData>[
          ManufacturerData(companyId: 0x0059, payload: Uint8List.fromList(<int>[1, 2])),
        ],
        serviceData: const <core.ServiceData>[],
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
      await scan.waitUntilStarted(const Duration(seconds: 1));
      expect(scan.isScanning, isTrue);

      await expectLater(
        scan.nextEvent(Duration.zero),
        throwsA(
          isA<BlengOperationException>()
              .having((e) => e.failure.code, 'code', 'invalid_timeout'),
        ),
      );
      expect(fake.pullCalls, 0);

      final first = await scan.nextEvent(const Duration(seconds: 1));
      expect(first, isA<BlengScanAdvertisement>());
      final adv = first as BlengScanAdvertisement;
      expect(adv.localName, 'DK-A');
      expect(adv.peripheral.key, 'k1');
      expect(adv.peripheral.localName, 'DK-A');
      expect(adv.rssi, -52);
      expect(fake.pullCalls, 1);

      final second = await scan.nextEvent(const Duration(seconds: 1));
      expect(second, isA<BlengScanEnded>());
      expect((second as BlengScanEnded).end.reason, BlengEndReason.requested);
      expect(fake.pullCalls, 1);

      scan.detach();
      await expectLater(
        scan.nextEvent(const Duration(seconds: 1)),
        throwsA(
          isA<BlengOperationException>()
              .having((e) => e.failure.code, 'code', 'delivery.detached'),
        ),
      );
      expect(fake.detached, isTrue);
    });

    test('events() stream yields sealed events and closes on terminal', () async {
      final ad1 = ffi.ForeignScanAdvertisement(
        peripheral: _FakePeripheral('k2', 'DK-B'),
        localName: 'DK-B',
        advertisedServices: const <core.BluetoothUuid>[],
        manufacturerData: const <ManufacturerData>[],
        serviceData: const <core.ServiceData>[],
        rssi: -60,
        connectable: true,
      );
      final fake = _FakeScan(<ffi.ForeignScanBatch>[
        ffi.ForeignScanBatch(
          advertisements: <ffi.ForeignScanAdvertisement>[ad1],
          ended: ffi.ForeignScanEnd(reason: ffi.ForeignScanEndReason.requested),
        ),
      ]);

      final scan = BlengScan(fake);
      final received = await scan
          .events(pollTimeout: const Duration(seconds: 1))
          .toList();
      expect(received, hasLength(2));
      expect(received[0], isA<BlengScanAdvertisement>());
      expect((received[0] as BlengScanAdvertisement).localName, 'DK-B');
      expect(received[1], isA<BlengScanEnded>());
    });

    test('reports ownerClosed without pulling once owner is unavailable', () async {
      var available = true;
      final fake = _FakeScan(<ffi.ForeignScanBatch>[]);
      final scan = BlengScan(fake, () => available);
      available = false;

      final next = await scan.nextEvent(const Duration(seconds: 1));
      expect(next, isA<BlengScanEnded>());
      expect((next as BlengScanEnded).end.reason, BlengEndReason.ownerClosed);
      expect(fake.pullCalls, 0);
    });

    test('preserves buffered explicit scan terminal after owner closes', () async {
      var available = true;
      final fake = _FakeScan(<ffi.ForeignScanBatch>[
        ffi.ForeignScanBatch(
          advertisements: <ffi.ForeignScanAdvertisement>[
            ffi.ForeignScanAdvertisement(
              peripheral: _FakePeripheral('k-buf', 'DK-A'),
              localName: 'DK-A',
              advertisedServices: const <core.BluetoothUuid>[],
              manufacturerData: const <ManufacturerData>[],
              serviceData: const <core.ServiceData>[],
              rssi: -48,
              connectable: true,
            ),
          ],
          ended: ffi.ForeignScanEnd(
            reason: ffi.ForeignScanEndReason.overflow,
            failure: null,
          ),
        ),
      ]);
      final scan = BlengScan(fake, () => available);
      final first = await scan.nextEvent(const Duration(seconds: 1));
      expect(first, isA<BlengScanAdvertisement>());
      available = false;

      final terminal = await scan.nextEvent(const Duration(seconds: 1));
      expect(terminal, isA<BlengScanEnded>());
      expect(
        (terminal as BlengScanEnded).end.reason,
        BlengEndReason.overflowed,
      );
      // Repeated post-close pulls must retain the observed explicit terminal rather than
      // mutating it into a synthetic ownerClosed.
      final repeat = await scan.nextEvent(const Duration(seconds: 1));
      expect(repeat, isA<BlengScanEnded>());
      expect(
        (repeat as BlengScanEnded).end.reason,
        BlengEndReason.overflowed,
      );
      expect(fake.pullCalls, 1);
    });
  });

  group('BlengSubscription batching and detach', () {
    test('preserves buffered explicit subscription terminal after owner closes', () async {
      var available = true;
      final fake = _FakeNotifications(<ffi.ForeignNotificationBatch>[
        ffi.ForeignNotificationBatch(
          values: <Uint8List>[Uint8List.fromList(<int>[0x11])],
          ended: ffi.ForeignNotificationEndReason.overflow,
        ),
      ]);
      final sub = BlengSubscription(fake, () => available);
      final first = await sub.nextEvent(const Duration(seconds: 1));
      expect(first, isA<BlengSubscriptionValue>());
      available = false;

      final terminal = await sub.nextEvent(const Duration(seconds: 1));
      expect(terminal, isA<BlengSubscriptionEnded>());
      expect(
        (terminal as BlengSubscriptionEnded).end.reason,
        BlengEndReason.overflowed,
      );
      final repeat = await sub.nextEvent(const Duration(seconds: 1));
      expect(repeat, isA<BlengSubscriptionEnded>());
      expect(
        (repeat as BlengSubscriptionEnded).end.reason,
        BlengEndReason.overflowed,
      );
      expect(fake.pullCalls, 1);
    });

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
      final mode = await sub.waitUntilEnabled(const Duration(seconds: 1));
      expect(mode, NotificationMode.notification);
      expect(await sub.cancelEnable(), CancelOutcome.alreadyTerminal);

      final v1 = await sub.nextEvent(const Duration(seconds: 1));
      expect(
        (v1 as BlengSubscriptionValue).value,
        Uint8List.fromList(<int>[0xAA, 0xBB]),
      );
      final v2 = await sub.nextEvent(const Duration(seconds: 1));
      expect(
        (v2 as BlengSubscriptionValue).value,
        Uint8List.fromList(<int>[0xCC]),
      );
      final end = await sub.nextEvent(const Duration(seconds: 1));
      expect((end as BlengSubscriptionEnded).end.reason, BlengEndReason.requested);
      expect(fake.pullCalls, 1);

      sub.detach();
      await expectLater(
        sub.nextEvent(const Duration(seconds: 1)),
        throwsA(
          isA<BlengOperationException>()
              .having((e) => e.failure.code, 'code', 'delivery.detached'),
        ),
      );
    });
  });

  group('submitScan input validation', () {
    test('rejects out-of-range numeric ScanOptions fields before FFI lowering', () {
      final owner = LaneOwner(
        central: _ThrowingCentral(),
        isAvailable: () => true,
      );
      final invalidCases = <BlengScanOptions>[
        const BlengScanOptions(companyId: -1),
        const BlengScanOptions(minRssi: -40000),
        BlengScanOptions(android: AndroidScanOptions(reportDelayMs: -5)),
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

  group('SinglePullCursor detach-before-busy', () {
    test('returns detached instead of pull_busy while an earlier pull is pending', () async {
      final pending = Completer<int>();
      final cursor = SinglePullCursor<int, String, String>(
        busyMessage: 'busy',
        bridgeMessage: 'bridge',
        detachedEvent: () => 'detached',
        pullRaw: (_) => pending.future,
        decode: (value) => 'live:$value',
        detachNative: () {},
      );
      final first = cursor.nextEvent(const Duration(seconds: 5));
      cursor.detach();

      expect(await cursor.nextEvent(const Duration(seconds: 5)), 'detached');
      pending.complete(42);
      expect(await first, 'detached');
    });
  });
}

class _ThrowingCentral implements ffi.CentralInterface {
  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw StateError('native should not be called');
}
