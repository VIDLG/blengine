import 'package:flutter_bleng/flutter_bleng.dart';
import 'package:flutter_bleng/src/facade/central.dart'
    show createBlengCentralForTesting;
import 'package:flutter_bleng/src/generated/bleng_ffi.dart' as ffi;
import 'package:flutter_test/flutter_test.dart';

class _RecordingLifecycle implements BlengLifecycleBridge {
  final List<String> calls = <String>[];
  bool failEnsureReady = false;
  bool failHold = false;
  bool failRetire = false;

  @override
  Future<void> ensureReady() async {
    calls.add('ensureReady');
    if (failEnsureReady) {
      throw const BlengOperationException(
        BlengFailureInfo(
          domain: FailureDomain.lifecycle,
          code: 'lifecycle.platform_unavailable',
          message: 'unavailable',
        ),
      );
    }
  }

  @override
  Future<void> hold(int ownerId) async {
    calls.add('hold:$ownerId');
    if (failHold) {
      throw const BlengOperationException(
        BlengFailureInfo(
          domain: FailureDomain.lifecycle,
          code: 'lifecycle.hold_failed',
          message: 'hold refused',
        ),
      );
    }
  }

  @override
  Future<void> retire(int? ownerId) async {
    calls.add('retire:$ownerId');
    if (failRetire) {
      throw const BlengOperationException(
        BlengFailureInfo(
          domain: FailureDomain.lifecycle,
          code: 'lifecycle.retire_failed',
          message: 'retire failed',
        ),
      );
    }
  }
}

class _FakeCentral implements ffi.CentralInterface {
  _FakeCentral({
    this.id = 42,
    this.startError,
    this.closeReceipts,
  });

  final int id;
  final Object? startError;
  final List<ffi.ForeignOwnerClose>? closeReceipts;
  int shutdownCalls = 0;

  @override
  int ownerId() => id;

  @override
  Future<ffi.ForeignOwnerStart> start() async {
    if (startError != null) {
      throw startError!;
    }
    return ffi.ForeignOwnerStart(
      adapterSnapshot: AdapterSnapshot(
        state: AdapterState.poweredOn,
        scanAuthorization: AuthorizationState.authorized,
        connectionAuthorization: AuthorizationState.authorized,
        name: 'FakeAdapter',
      ),
    );
  }

  @override
  Future<ffi.ForeignOwnerClose> shutdownReceipt() async {
    shutdownCalls += 1;
    final receipts = closeReceipts;
    if (receipts != null && receipts.isNotEmpty) {
      final index = shutdownCalls - 1 < receipts.length
          ? shutdownCalls - 1
          : receipts.length - 1;
      return receipts[index];
    }
    return ffi.ForeignOwnerClose(ownerClosed: true);
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  group('createBlengCentral and BlengCentral lifecycle', () {
    test('bootstraps, holds before start, initializes, and closes idempotently', () async {
      final lifecycle = _RecordingLifecycle();
      final fake = _FakeCentral(id: 7);

      final central = await createBlengCentralForTesting(
        lifecycle: lifecycle,
        centralFactory: () => fake,
      );

      expect(lifecycle.calls, <String>['ensureReady', 'hold:7']);
      expect(central.adapter.state, AdapterState.poweredOn);
      expect(central.adapter.name, 'FakeAdapter');
      expect(central.isClosed, isFalse);

      await central.close();
      await central.close();
      expect(central.isClosed, isTrue);
      expect(fake.shutdownCalls, 1);
      expect(lifecycle.calls, <String>['ensureReady', 'hold:7', 'retire:7']);

      final closed = isA<BlengOperationException>().having(
        (e) => e.failure.code,
        'code',
        'central.closed',
      );
      expect(() => central.beginScan(), throwsA(closed));
      expect(() => central.beginAdapterObservation(), throwsA(closed));
      expect(
        () => central.beginDeviceQuery(DeviceQueryKind.connected),
        throwsA(closed),
      );
      expect(() => central.adoptPeripheral('p1'), throwsA(closed));
      expect(() => central.beginAdoptPlatform('id1'), throwsA(closed));
      expect(() => central.beginCompanionPresence(), throwsA(closed));
    });

    test('rolls back cleanly when start fails', () async {
      final lifecycle = _RecordingLifecycle();
      final fake = _FakeCentral(
        id: 11,
        startError: ffi.PlatformCentralFfiException('Bluetooth unauthorized'),
      );

      await expectLater(
        createBlengCentralForTesting(
          lifecycle: lifecycle,
          centralFactory: () => fake,
        ),
        throwsA(
          isA<BlengOperationException>()
              .having((e) => e.failure.code, 'code', 'central.platform_failure')
              .having((e) => e is BlengStartupCleanupException, 'isCleanup', isFalse),
        ),
      );
      expect(fake.shutdownCalls, 1);
      expect(lifecycle.calls, <String>['ensureReady', 'hold:11', 'retire:11']);
    });

    test('rolls back cleanly without spurious retire when hold itself fails', () async {
      final lifecycle = _RecordingLifecycle()
        ..failHold = true
        ..failRetire = true;
      final fake = _FakeCentral(id: 23);

      await expectLater(
        createBlengCentralForTesting(
          lifecycle: lifecycle,
          centralFactory: () => fake,
        ),
        throwsA(
          isA<BlengOperationException>()
              .having((e) => e.failure.code, 'code', 'lifecycle.hold_failed')
              .having((e) => e is BlengStartupCleanupException, 'isCleanup', isFalse),
        ),
      );
      expect(fake.shutdownCalls, 1);
      expect(lifecycle.calls, <String>['ensureReady', 'hold:23']);
    });

    test('surfaces BlengStartupCleanupException with retryable close when rollback fails', () async {
      final lifecycle = _RecordingLifecycle();
      final fake = _FakeCentral(
        id: 19,
        startError: ffi.PlatformCentralFfiException('start failed'),
        closeReceipts: <ffi.ForeignOwnerClose>[
          ffi.ForeignOwnerClose(
            ownerClosed: false,
            failure: OperationFailure(
              domain: FailureDomain.lifecycle,
              code: 'central.busy',
              message: 'still draining',
            ),
          ),
          ffi.ForeignOwnerClose(ownerClosed: true),
        ],
      );

      BlengStartupCleanupException? caught;
      try {
        await createBlengCentralForTesting(
          lifecycle: lifecycle,
          centralFactory: () => fake,
        );
      } on BlengStartupCleanupException catch (error) {
        caught = error;
      }

      expect(caught, isNotNull);
      expect(caught!.failure.code, 'central.platform_failure');
      expect(lifecycle.calls, <String>['ensureReady', 'hold:19']);

      await caught.close();
      expect(lifecycle.calls, <String>['ensureReady', 'hold:19', 'retire:19']);
      // Repeat close() on the same cleanup handle is idempotent and does not re-retire.
      await caught.close();
      expect(fake.shutdownCalls, 2);
      expect(lifecycle.calls, <String>['ensureReady', 'hold:19', 'retire:19']);
    });

    test('failing startup cleanup retry clears inFlight cleanly without unhandled async error', () async {
      final lifecycle = _RecordingLifecycle();
      final busyReceipt = ffi.ForeignOwnerClose(
        ownerClosed: false,
        failure: OperationFailure(
          domain: FailureDomain.lifecycle,
          code: 'central.busy',
          message: 'still busy',
        ),
      );
      final fake = _FakeCentral(
        id: 25,
        startError: ffi.PlatformCentralFfiException('start failed'),
        closeReceipts: <ffi.ForeignOwnerClose>[
          busyReceipt,
          busyReceipt,
          ffi.ForeignOwnerClose(ownerClosed: true),
        ],
      );

      BlengStartupCleanupException? caught;
      try {
        await createBlengCentralForTesting(
          lifecycle: lifecycle,
          centralFactory: () => fake,
        );
      } on BlengStartupCleanupException catch (error) {
        caught = error;
      }
      expect(caught, isNotNull);

      await expectLater(
        caught!.close(),
        throwsA(
          isA<BlengOperationException>()
              .having((e) => e.failure.code, 'code', 'central.busy'),
        ),
      );
      await caught.close();
      expect(fake.shutdownCalls, 3);
      expect(lifecycle.calls, <String>['ensureReady', 'hold:25', 'retire:25']);
    });

    test('retains terminal cleanup failure across repeated close() calls', () async {
      final lifecycle = _RecordingLifecycle();
      final fake = _FakeCentral(
        id: 29,
        closeReceipts: <ffi.ForeignOwnerClose>[
          ffi.ForeignOwnerClose(
            ownerClosed: true,
            failure: OperationFailure(
              domain: FailureDomain.lifecycle,
              code: 'central.retirement_cleanup_failed',
              message: 'dispose failed',
            ),
          ),
        ],
      );

      final central = await createBlengCentralForTesting(
        lifecycle: lifecycle,
        centralFactory: () => fake,
      );
      final cleanupErr = isA<BlengOperationException>().having(
        (e) => e.failure.code,
        'code',
        'central.retirement_cleanup_failed',
      );
      await expectLater(central.close(), throwsA(cleanupErr));
      expect(central.isClosed, isTrue);
      await expectLater(central.close(), throwsA(cleanupErr));
      expect(fake.shutdownCalls, 1);
    });
  });
}
