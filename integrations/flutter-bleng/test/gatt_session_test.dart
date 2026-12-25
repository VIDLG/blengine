import 'dart:async';

import 'package:flutter_bleng/flutter_bleng.dart';
import 'package:flutter_bleng/src/generated/bleng_core.dart' as core;
import 'package:flutter_bleng/src/generated/bleng_ffi.dart' as ffi;
import 'package:flutter_test/flutter_test.dart';

class _Session extends Fake implements ffi.CentralGattSessionInterface {
  final waits = <int>[];
  final invalidated = Completer<void>();
  Object? nextError;
  int servicesCalls = 0;

  @override
  List<ffi.ForeignGattService> services() {
    servicesCalls += 1;
    return <ffi.ForeignGattService>[
      ffi.ForeignGattService(
        id: 1,
        uuid: core.BluetoothUuid(value: '0000180d-0000-1000-8000-00805f9b34fb'),
        primary: true,
        characteristics: const <ffi.ForeignGattCharacteristic>[],
      ),
    ];
  }

  @override
  Future<void> awaitInvalidated({required int timeoutMs}) async {
    waits.add(timeoutMs);
    final error = nextError;
    nextError = null;
    if (error != null) throw error;
    return invalidated.future;
  }
}

void main() {
  test('awaitInvalidated rejects invalid durations before FFI', () async {
    final native = _Session();
    final session = BlengGattSession(native);
    for (final timeout in const [
      Duration.zero,
      Duration(milliseconds: -1),
      Duration(microseconds: 1500),
      Duration(hours: 24, milliseconds: 1),
    ]) {
      await expectLater(
        session.awaitInvalidated(timeout),
        throwsA(
          isA<BlengOperationException>()
              .having((e) => e.failure.domain, 'domain', FailureDomain.input)
              .having((e) => e.failure.code, 'code', 'invalid_timeout'),
        ),
      );
    }
    expect(native.waits, isEmpty);
  });

  test('awaitInvalidated observes pending and retained invalidation', () async {
    final native = _Session();
    final session = BlengGattSession(native);
    var completed = false;
    final pending = session.awaitInvalidated().then((_) => completed = true);
    await Future<void>.delayed(Duration.zero);
    expect(completed, isFalse);
    native.invalidated.complete();
    await pending;
    await session.awaitInvalidated(const Duration(hours: 24));
    expect(native.waits, [defaultOperationTimeout.inMilliseconds, 86400000]);
  });

  test('awaitInvalidated projects a timeout and allows another wait', () async {
    final native = _Session();
    final session = BlengGattSession(native);
    native.nextError = ffi.OperationBlengFfiException(
      OperationFailure(
        domain: FailureDomain.observation,
        code: 'bleng.timeout',
        message: 'Caller deadline',
      ),
    );
    await expectLater(
      session.awaitInvalidated(const Duration(milliseconds: 1)),
      throwsA(
        isA<BlengOperationException>()
            .having(
              (e) => e.failure.domain,
              'domain',
              FailureDomain.observation,
            )
            .having((e) => e.isTimeout, 'isTimeout', isTrue),
      ),
    );
    native.invalidated.complete();
    await session.awaitInvalidated(const Duration(milliseconds: 250));
    expect(native.waits, [1, 250]);
  });

  test('services caches immutable topology after first successful read', () {
    final native = _Session();
    final session = BlengGattSession(native);
    final first = session.services;
    final second = session.services;
    expect(identical(first, second), isTrue);
    expect(native.servicesCalls, 1);
    expect(() => first.clear(), throwsUnsupportedError);
  });

  test('awaitInvalidated maps unexpected GATT bridge errors', () async {
    final native = _Session()..nextError = StateError('bridge unavailable');
    await expectLater(
      BlengGattSession(native).awaitInvalidated(),
      throwsA(
        isA<BlengOperationException>()
            .having((e) => e.failure.domain, 'domain', FailureDomain.delivery)
            .having((e) => e.failure.code, 'code', 'bridge_failure')
            .having((e) => e.isTimeout, 'isTimeout', isFalse),
      ),
    );
  });
}
