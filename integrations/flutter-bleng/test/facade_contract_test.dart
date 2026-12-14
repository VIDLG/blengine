import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_bleng/flutter_bleng.dart';
import 'package:flutter_bleng/src/generated/bleng_ffi.dart' as ffi;
import 'package:flutter_test/flutter_test.dart';

typedef _Json = Map<String, Object?>;

List<T> _cases<T>(Object? values) => (values as List<Object?>).cast<T>();

class _Connection extends Fake implements ffi.CentralConnectionInterface {
  _Connection(this.operation);

  final _Mtu operation;
  final requests = <int>[];

  @override
  ffi.CentralMtu beginRequestMtu({required int mtu}) {
    requests.add(mtu);
    return operation;
  }
}

class _Mtu extends Fake implements ffi.CentralMtu {
  _Mtu(this.snapshot);

  final MtuInfo snapshot;
  final waits = <int>[];
  OperationFailure? nextFailure;
  Future<MtuInfo>? pending;
  late CancelOutcome outcome;
  int cancels = 0;

  @override
  Future<MtuInfo> wait({required int timeoutMs}) async {
    waits.add(timeoutMs);
    final failure = nextFailure;
    nextFailure = null;
    if (failure != null) throw ffi.OperationBlengFfiException(failure);
    if (pending != null) return pending!;
    return snapshot;
  }

  @override
  Future<CancelOutcome> cancel() async {
    cancels++;
    return outcome;
  }
}

class _Peripheral extends Fake implements ffi.CentralPeripheral {}

class _Scan extends Fake implements ffi.CentralScanInterface {
  _Scan(this.pull);

  final Future<ffi.ForeignScanBatch> Function(int index) pull;
  final budgets = <int>[];
  int detaches = 0;
  int stops = 0;

  @override
  Future<void> waitStarted({required int timeoutMs}) async {}

  @override
  Future<ffi.ForeignScanBatch> nextObservations({
    required int maxItems,
    required int timeoutMs,
  }) {
    budgets.add(timeoutMs);
    return pull(budgets.length - 1);
  }

  @override
  void detach() => detaches++;

  @override
  ffi.CentralScanStop beginStop() {
    stops++;
    throw StateError('Observation must not stop the scan');
  }
}

OperationFailure _failure(_Json value) {
  final details = value['platform'] as _Json?;
  return OperationFailure(
    domain: FailureDomain.values.byName(value['domain'] as String),
    code: value['code'] as String,
    message: value['message'] as String,
    platformDetails: details == null
        ? null
        : PlatformErrorDetails(
            platform: BlengPlatform.values.byName(
              details['platform'] as String,
            ),
            code: details['code'] as String?,
            name: details['name'] as String?,
            message: details['message'] as String?,
            status: details['status'] as int?,
            attCode: details['attCode'] as int?,
          ),
  );
}

Matcher _failureCode(_Json expected) => throwsA(
  isA<BlengOperationException>()
      .having((e) => e.failure.domain.name, 'domain', expected['domain'])
      .having((e) => e.failure.code, 'code', expected['code'])
      .having((e) => e.isTimeout, 'isTimeout', false),
);

void main() {
  final file = File('../../testkits/facade-contract.json');
  final contract = jsonDecode(file.readAsStringSync()) as _Json;
  final timeout = contract['timeoutMs'] as _Json;
  final mtu = contract['mtu'] as _Json;
  final snapshot = mtu['snapshot'] as _Json;
  late _Mtu native;
  late _Connection link;
  late BlengConnection connection;

  setUp(() {
    native = _Mtu(
      MtuInfo(
        mtu: snapshot['mtu'] as int?,
        maximumWriteWithResponse: snapshot['maximumWriteWithResponse'] as int?,
        maximumWriteWithoutResponse:
            snapshot['maximumWriteWithoutResponse'] as int?,
      ),
    );
    link = _Connection(native);
    connection = BlengConnection(link);
  });

  for (final value in _cases<int>(mtu['valid'])) {
    test('submits MTU $value and returns the negotiated snapshot', () async {
      final op = connection.beginRequestMtu(value);
      expect(link.requests, [value]);
      final result = await op.wait();
      expect(native.waits, [timeout['default']]);
      expect({
        'mtu': result.mtu,
        'maximumWriteWithResponse': result.maximumWriteWithResponse,
        'maximumWriteWithoutResponse': result.maximumWriteWithoutResponse,
      }, snapshot);
    });
  }

  for (final value in _cases<int>(mtu['invalid'])) {
    test('rejects MTU $value before native', () {
      expect(
        () => connection.beginRequestMtu(value),
        _failureCode(mtu['failure'] as _Json),
      );
      expect(link.requests, isEmpty);
    });
  }

  for (final ms in _cases<int>(timeout['valid'])) {
    test('forwards $ms ms', () async {
      final op = connection.beginRequestMtu(247);
      expect(await op.wait(Duration(milliseconds: ms)), native.snapshot);
      expect(native.waits, [ms]);
    });
  }

  for (final ms in _cases<num>(timeout['invalid'])) {
    test('rejects $ms ms without consuming the wait', () async {
      final op = connection.beginRequestMtu(247);
      final budget = Duration(microseconds: (ms * 1000).round());
      await expectLater(
        op.wait(budget),
        _failureCode(timeout['failure'] as _Json),
      );
      expect(native.waits, isEmpty);
      expect(await op.wait(const Duration(milliseconds: 10)), native.snapshot);
      expect(native.waits, [10]);
      expect(native.cancels, 0);
    });
  }

  for (final row in _cases<_Json>(contract['waitFailures'])) {
    final failure = row['failure'] as _Json;
    final isTimeout = row['isTimeout'] as bool;
    test('projects ${failure['message']}', () async {
      native.nextFailure = _failure(failure);
      final op = connection.beginRequestMtu(247);
      await expectLater(
        op.wait(const Duration(milliseconds: 1)),
        throwsA(
          isA<BlengOperationException>()
              .having((e) => e.failure.toJson(), 'failure', failure)
              .having((e) => e.isTimeout, 'isTimeout', isTimeout),
        ),
      );
      if (isTimeout) {
        expect(
          await op.wait(const Duration(milliseconds: 10)),
          native.snapshot,
        );
      }
      expect(native.waits, [1, if (isTimeout) 10]);
      expect(native.cancels, 0);
    });
  }

  for (final row in _cases<_Json>(contract['pendingWait'])) {
    final receipt = row['receipt'] as String;
    final failure = row['terminalFailure'] as _Json?;
    test('keeps the pending wait independent of $receipt', () async {
      final terminal = Completer<MtuInfo>();
      native.pending = terminal.future;
      native.outcome = CancelOutcome.values.byName(receipt);
      final op = connection.beginRequestMtu(247);
      var settled = false;
      final pending = op.wait(const Duration(milliseconds: 100)).whenComplete(
        () {
          settled = true;
        },
      );
      expect((await op.cancel()).name, receipt);
      expect(settled, isFalse);
      expect(native.waits, [100]);
      if (failure == null) {
        terminal.complete(native.snapshot);
        expect(await pending, native.snapshot);
      } else {
        terminal.completeError(
          ffi.OperationBlengFfiException(_failure(failure)),
        );
        await expectLater(pending, _projected(failure));
      }
      final spent = (contract['afterTerminal'] as _Json)['ffi'] as _Json;
      native.nextFailure = _failure(spent);
      await expectLater(
        op.wait(const Duration(milliseconds: 200)),
        _projected(spent),
      );
      expect(native.waits, [100, 200]);
      expect(native.cancels, 1);
      expect(link.requests, [247]);
    });
  }

  _scanCases(contract['scan'] as _Json);
  _notificationCases(contract['notifications'] as _Json);

  for (final outcome in _cases<String>(contract['cancelOutcomes'])) {
    test('returns cancel receipt $outcome without waiting', () async {
      native.outcome = CancelOutcome.values.byName(outcome);
      final op = connection.beginRequestMtu(247);
      expect((await op.cancel()).name, outcome);
      expect(native.cancels, 1);
      expect(native.waits, isEmpty);
    });
  }
}

Matcher _projected(_Json expected) => throwsA(
  isA<BlengOperationException>().having(
    (e) => e.failure.toJson(),
    'failure',
    expected,
  ),
);

class _Notifications extends Fake implements ffi.CentralNotificationsInterface {
  final calls = <(int, int)>[];
  late Future<ffi.ForeignNotificationBatch> Function(int limit) pull;
  int detaches = 0;
  int disables = 0;

  @override
  Future<NotificationMode?> wait({required int timeoutMs}) async =>
      NotificationMode.notification;

  @override
  Future<ffi.ForeignNotificationBatch> nextObservations({
    required int maxValues,
    required int timeoutMs,
  }) {
    calls.add((maxValues, timeoutMs));
    return pull(maxValues);
  }

  @override
  void detach() => detaches++;

  @override
  ffi.CentralNotificationDisable beginDisable() {
    disables++;
    throw StateError('Detaching must not disable notifications');
  }
}

void _notificationCases(_Json spec) {
  final limit = spec['limit'] as int;
  final ms = spec['pollMs'] as int;
  final poll = Duration(milliseconds: ms);
  final payload = _cases<int>(spec['payload']);
  const end = ffi.ForeignNotificationEndReason.gattInvalidated;
  late _Notifications native;
  late BlengSubscription lane;

  Future<Uint8List> read() async =>
      (await lane.nextEvent(poll) as BlengSubscriptionValue).value;

  group('notification batches', () {
    setUp(() async {
      native = _Notifications();
      lane = BlengSubscription(native);
      await lane.waitUntilEnabled();
    });

    for (final row in _cases<_Json>(spec['bursts'])) {
      final count = row['values'] as int;
      test('drains $count values before the end', () async {
        final expected = List.generate(count, (i) => i);
        final queue = expected.map((i) => Uint8List.fromList([i])).toList();
        native.pull = (max) async {
          final values = queue.take(max).toList();
          queue.removeRange(0, values.length);
          return ffi.ForeignNotificationBatch(
            values: values,
            ended: values.length < max ? end : null,
          );
        };
        final seen = <Object?>[];
        await for (final event in lane.events(pollTimeout: poll)) {
          seen.add(switch (event) {
            BlengSubscriptionValue() => event.value.single,
            BlengSubscriptionEnded() => event.end.reason.name,
          });
          if (seen.length > count + 1) fail('Unexpected extra notification');
        }
        expect(seen, [...expected, spec['end']]);
        final sizes = _cases<int>(row['sizes']);
        expect(native.calls, List.filled(sizes.length, (limit, ms)));
        expect(native.detaches, 0);
      });
    }

    test(
      'isolates repeated byte windows and preserves the unread tail',
      () async {
        final bytes = Uint8List.fromList([77, ...payload, 88]);
        final view = Uint8List.sublistView(bytes, 1, 1 + payload.length);
        native.pull = (_) async =>
            ffi.ForeignNotificationBatch(values: [view, view, Uint8List(0)]);
        final first = await read();
        expect(first, payload);
        first.fillRange(0, first.length, 1);
        expect(view, payload);
        view.fillRange(0, view.length, 2);
        await expectLater(
          lane.nextEvent(Duration.zero),
          throwsA(
            isA<BlengOperationException>().having(
              (e) => e.failure.code,
              'code',
              'invalid_timeout',
            ),
          ),
        );
        expect(await read(), payload);
        expect(await read(), isEmpty);
        expect(native.calls, [(limit, ms)]);
      },
    );

    test('retries idle between full and partial batches', () async {
      native.pull = (max) async {
        if (native.calls.length == 1) {
          return ffi.ForeignNotificationBatch(
            values: List.generate(max, (i) => Uint8List.fromList([i])),
          );
        }
        if (native.calls.length == 2) {
          throw ffi.OperationBlengFfiException(_failure(spec['idle'] as _Json));
        }
        return ffi.ForeignNotificationBatch(
          values: [
            Uint8List.fromList([limit]),
          ],
          ended: end,
        );
      };
      final events = await lane.events(pollTimeout: poll).toList();
      expect(
        events.whereType<BlengSubscriptionValue>().map((e) => e.value.single),
        List.generate(limit + 1, (i) => i),
      );
      expect(events.last, isA<BlengSubscriptionEnded>());
      expect(native.calls, List.filled(3, (limit, ms)));
    });

    test('rejects a second pull before the first batch arrives', () async {
      final reply = Completer<ffi.ForeignNotificationBatch>();
      native.pull = (_) async {
        if (native.calls.length == 1) return reply.future;
        return ffi.ForeignNotificationBatch(
          values: [
            Uint8List.fromList([3]),
          ],
        );
      };
      final first = read();
      final other = lane.nextEvent(poll);
      reply.complete(
        ffi.ForeignNotificationBatch(
          values: [
            Uint8List.fromList([1]),
            Uint8List.fromList([2]),
          ],
        ),
      );
      await expectLater(other, _failureCode(spec['busy'] as _Json));
      expect((await first).single, 1);
      expect((await read()).single, 2);
      expect((await read()).single, 3);
      expect(native.calls, [(limit, ms), (limit, ms)]);
    });

    for (final pending in [false, true]) {
      test('detach drops the tail and terminal (pending: $pending)', () async {
        final reply = Completer<ffi.ForeignNotificationBatch>();
        native.pull = (_) => reply.future;
        final batch = ffi.ForeignNotificationBatch(
          values: [
            Uint8List.fromList([1]),
            Uint8List.fromList([2]),
          ],
          ended: end,
        );
        final first = lane.nextEvent(poll);
        final detached = _failureCode(spec['detached'] as _Json);
        if (pending) {
          lane.detach();
          reply.complete(batch);
          await expectLater(first, detached);
        } else {
          reply.complete(batch);
          expect((await first as BlengSubscriptionValue).value.single, 1);
          lane.detach();
        }
        await expectLater(lane.nextEvent(poll), detached);
        expect(native.calls, [(limit, ms)]);
        expect(native.detaches, 1);
        expect(native.disables, 0);
      });
    }

    test('distinguishes a broken empty batch from an overflow end', () async {
      native.pull = (_) async => ffi.ForeignNotificationBatch(values: []);
      await expectLater(read(), _failureCode(spec['emptyBatch'] as _Json));
      native.pull = (_) async => ffi.ForeignNotificationBatch(
        values: [],
        ended: ffi.ForeignNotificationEndReason.overflow,
      );
      final event = await lane.nextEvent(poll) as BlengSubscriptionEnded;
      expect(event.end.reason.name, (spec['overflow'] as _Json)['ffi']);
    });
  });
}

void _scanCases(_Json scan) {
  final ms = scan['pollMs'] as int;
  final poll = Duration(milliseconds: ms);
  final ended = ffi.ForeignScanBatch(
    advertisements: const [],
    ended: ffi.ForeignScanEnd(reason: ffi.ForeignScanEndReason.requested),
  );
  for (final row in _cases<_Json>(scan['streams'])) {
    final pulls = _cases<String>(row['pulls']);
    final breakEarly = row['breakEarly'] as bool;
    test('scan iterates $pulls', () async {
      final inFlight = Completer<ffi.ForeignScanBatch>();
      final native = _Scan((index) async {
        // The asynchronous controller can already have one pull pending at break.
        if (breakEarly && index == pulls.length) return inFlight.future;
        final step = pulls[index];
        if (step == 'ended') return ended;
        if (step == 'advertisement') {
          return ffi.ForeignScanBatch(
            advertisements: [
              ffi.ForeignScanAdvertisement(
                peripheral: _Peripheral(),
                advertisedServices: const [],
                manufacturerData: const [],
                serviceData: const [],
              ),
            ],
          );
        }
        throw ffi.OperationBlengFfiException(_failure(scan[step] as _Json));
      });
      final lane = BlengScan(native);
      await lane.waitUntilStarted();
      final seen = <String>[];
      await for (final event in lane.events(pollTimeout: poll)) {
        seen.add(switch (event) {
          BlengScanAdvertisement() => 'advertisement',
          BlengScanEnded() => event.end.reason.name,
        });
        if (breakEarly) break;
      }
      final count = native.budgets.length;
      if (breakEarly) {
        inFlight.complete(ended);
        await expectLater(
          lane.nextEvent(),
          throwsA(
            isA<BlengOperationException>().having(
              (e) => e.failure.code,
              'code',
              (scan['detached'] as _Json)['code'],
            ),
          ),
        );
      }
      expect(seen, row['seen']);
      expect(
        count,
        inInclusiveRange(pulls.length, pulls.length + (breakEarly ? 1 : 0)),
      );
      expect(native.budgets, List.filled(count, ms));
      expect(native.detaches, row['detaches']);
      expect(native.stops, 0);
    });
  }

  test('scan rejects overlap and preserves its original batch', () async {
    final batch = scan['batch'] as _Json;
    final names = _cases<String>(batch['names']);
    final reply = Completer<ffi.ForeignScanBatch>();
    final native = _Scan((index) async => index == 0 ? reply.future : ended);
    final lane = BlengScan(native);
    await lane.waitUntilStarted();
    final first = lane.nextEvent(poll);
    final other = lane.nextEvent(poll);
    reply.complete(
      ffi.ForeignScanBatch(
        advertisements: [
          for (final name in names)
            ffi.ForeignScanAdvertisement(
              peripheral: _Peripheral(),
              localName: name,
              advertisedServices: const [],
              manufacturerData: const [],
              serviceData: const [],
            ),
        ],
        ended: ended.ended,
      ),
    );
    await expectLater(other, _failureCode(scan['busy'] as _Json));
    expect((await first as BlengScanAdvertisement).localName, names.first);
    await expectLater(
      lane.nextEvent(Duration.zero),
      throwsA(isA<BlengOperationException>()),
    );
    expect(
      (await lane.nextEvent() as BlengScanAdvertisement).localName,
      names.last,
    );
    expect(
      (await lane.nextEvent() as BlengScanEnded).end.reason.name,
      batch['end'],
    );
    expect(native.budgets, [ms]);
  });

  test('scan drops delayed replies before decoding after detach', () async {
    final reply = Completer<ffi.ForeignScanBatch>();
    final native = _Scan((_) => reply.future);
    final lane = BlengScan(native);
    await lane.waitUntilStarted();
    final first = lane.nextEvent(poll);
    lane.detach();
    await expectLater(lane.events().toList(), completion(isEmpty));
    reply.complete(ffi.ForeignScanBatch(advertisements: const []));
    await expectLater(first, _failureCode(scan['detached'] as _Json));
    expect(native.detaches, 1);
    expect(native.stops, 0);
  });

  test('cancelling a competing listener immediately spares the pull', () async {
    final reply = Completer<ffi.ForeignScanBatch>();
    final native = _Scan((_) => reply.future);
    final lane = BlengScan(native);
    await lane.waitUntilStarted();
    final pending = lane.nextEvent(poll);
    final other = lane.events(pollTimeout: poll).listen(null);
    await other.cancel().timeout(const Duration(seconds: 1));
    expect(native.detaches, 0);
    expect(native.budgets, [ms]);
    reply.complete(ended);
    expect(await pending, isA<BlengScanEnded>());
  });

  test('refused iterator leaves the pending pull attached', () async {
    final busy = scan['busy'] as _Json;
    final first = Completer<ffi.ForeignScanBatch>();
    final native = _Scan((index) async {
      if (index == 0) return first.future;
      throw ffi.OperationBlengFfiException(_failure(busy));
    });
    final lane = BlengScan(native);
    await lane.waitUntilStarted();
    final pending = lane.nextEvent(poll);
    await expectLater(
      lane.events(pollTimeout: poll).toList(),
      _failureCode(busy),
    );
    expect(native.budgets, [ms]);
    first.completeError(
      ffi.OperationBlengFfiException(_failure(scan['idle'] as _Json)),
    );
    await expectLater(pending, _projected(scan['idle'] as _Json));
    await expectLater(
      lane.events(pollTimeout: poll).toList(),
      _projected(busy),
    );
    expect(native.detaches, 0);
    expect(native.budgets, [ms, ms]);
  });
}
