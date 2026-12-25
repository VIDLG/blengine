import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_bleng/flutter_bleng.dart';
import 'package:flutter_bleng_host/scene/dual_probe.dart';
import 'package:flutter_bleng_host/scene/scene_bridge.dart';
import 'package:flutter_bleng_host/scene/scene_harness_registry.dart';
import 'package:flutter_bleng_host/scene/scene_runner.dart';
import 'package:flutter_test/flutter_test.dart';

const _target = {
  'nameA': 'RF-Test-A',
  'nameB': 'RF-Test-B',
  'readUuid': '00002a19-0000-1000-8000-00805f9b34fb',
  'expectedHex': '524541445f31',
};

Map<String, Object?> _plan(bool overlap, {Object? target = _target}) {
  Map<String, Object?> phase(String name) => {
    'op': 'dualProbe',
    'phase': name,
    if (name == 'open') 'target': target,
  };
  Map<String, Object?> handoff(String name) => {
    'op': 'handoff',
    'action': name,
    'timeout_ms': 20000,
  };
  return {
    'scene': overlap ? 'dual-att-progress' : 'dual-link-survival',
    'run_id': 'run-17',
    'sequenced_handoffs': true,
    'steps': [
      phase('open'),
      if (overlap) ...[
        handoff('hold-arm'),
        phase('beginB'),
        handoff('hold-verify'),
      ],
      phase('readA'),
      if (overlap) ...[handoff('hold-release'), phase('finishB')],
      phase('leaveA'),
      phase('survivorB'),
      phase('close'),
    ],
  };
}

class _Bridge implements SceneBridge {
  _Bridge(this.calls);
  final List<String> calls;
  String? ack;
  bool failVerify = false;

  @override
  Future<void> writeText(String path, String content) async {
    expect(jsonDecode(content), {'run_id': 'run-17'});
    calls.add(path);
    if (failVerify && path.contains('hold-verify')) {
      throw StateError('fixture failed');
    }
    ack = path.replaceFirst('.req', '.ack');
  }

  @override
  Future<bool> exists(String path) async => path == ack;
  @override
  Future<void> deletePath(String path) async {
    if (path == ack) ack = null;
  }

  @override
  Future<String?> readText(String path) async => null;
}

BlengOperation<T> _operation<T>(
  T Function() result, {
  void Function()? cancel,
}) => BlengOperation<T>(
  wait: (_) async => result(),
  cancel: () async {
    cancel?.call();
    return CancelOutcome.alreadyTerminal;
  },
  bridgeMessage: 'fake operation failed',
);

// One capability chain per peer so the log identifies which session was used.
class _Peer
    implements
        BlengPeripheral,
        BlengConnection,
        BlengGattSession,
        BlengGattService,
        BlengGattCharacteristic {
  _Peer(this.key, this.calls, this.uuid);
  @override
  String key;
  final List<String> calls;
  int reads = 0;
  Uint8List value = ascii.encode('READ_1');

  @override
  bool samePeripheral(BlengPeripheral other) => identical(this, other);
  @override
  bool sameConnection(BlengConnection other) => identical(this, other);
  @override
  bool isConnected = false;
  @override
  BlengOperation<BlengConnection> beginConnect() => _operation(() {
    calls.add('connect $key');
    isConnected = true;
    return this;
  });

  @override
  BlengOperation<BlengGattSession> beginDiscoverGatt() => _operation(() {
    calls.add('discover $key');
    return this;
  });

  @override
  List<BlengGattService> get services => [this];
  @override
  List<BlengGattCharacteristic> get characteristics => [this];
  @override
  final String uuid;

  @override
  BlengOperation<Uint8List> beginRead() {
    final id = '$key/${++reads}';
    calls.add('begin $id');
    return _operation(() {
      calls.add('wait $id');
      return value;
    }, cancel: () => calls.add('cancel $id'));
  }

  @override
  BlengOperation<void> beginDisconnect() => _operation(() {
    calls.add('disconnect $key');
    isConnected = false;
  });

  @override
  Future<BlengEnd> awaitEnd([
    Duration timeout = defaultOperationTimeout,
  ]) async {
    expect(isConnected, isFalse);
    return const BlengEnd(reason: BlengEndReason.requested);
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Central implements BlengCentral, BlengScan {
  _Central([this.target = _target]);
  final Map<String, String> target;
  final calls = <String>[];
  late final bridge = _Bridge(calls);
  late final a = _Peer('17', calls, target['readUuid']!.toUpperCase());
  late final b = _Peer('42', calls, target['readUuid']!.toUpperCase());
  bool failClose = false;
  @override
  bool isClosed = false;

  Future<Map<String, Object?>> run(Map<String, Object?> plan) =>
      executeHarnessPlan(
        plan,
        bridge,
        SceneHarnessRegistry(),
        createCentral: () async {
          calls.add('open');
          return this;
        },
      );

  @override
  BlengScan beginScan([BlengScanOptions options = const BlengScanOptions()]) =>
      this;
  @override
  Future<void> waitUntilStarted([
    Duration timeout = defaultOperationTimeout,
  ]) async {}

  late final ads = [
    ('${target['nameA']}-other', b),
    (target['nameB']!, b),
    (target['nameA']!, a),
  ];
  @override
  Future<BlengScanEvent> nextEvent([
    Duration timeout = defaultOperationTimeout,
  ]) async {
    final (name, peer) = ads.removeAt(0);
    return BlengScanAdvertisement(
      peripheral: peer,
      localName: name,
      advertisedServices: const [],
      manufacturerData: const [],
      serviceData: const [],
    );
  }

  @override
  BlengOperation<void> beginStop() => _operation(() => calls.add('stop'));
  @override
  void detach() {}
  @override
  Future<void> close() async {
    calls.add('close');
    isClosed = true;
    if (failClose) throw StateError('resource-zero failed');
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  for (final overlap in [false, true]) {
    final plan = _plan(overlap);
    test(
      '${plan['scene']} keeps links and receipts scoped to one owner',
      () async {
        final central = _Central();
        final receipt = await central.run(plan);
        expect(receipt['verdict'], 'passed', reason: '${receipt['failure']}');
        expect(receipt['run_id'], plan['run_id']);
        expect(receipt['scene'], plan['scene']);
        expect(central.calls, [
          'open',
          'stop',
          'connect 17',
          'connect 42',
          'discover 42',
          if (overlap) ...[
            'handoff/001-hold-arm.req',
            'begin 42/1',
            'handoff/002-hold-verify.req',
          ],
          'discover 17',
          'begin 17/1',
          'wait 17/1',
          if (overlap) ...['handoff/003-hold-release.req', 'wait 42/1'],
          'disconnect 17',
          if (overlap) ...[
            'begin 42/2',
            'wait 42/2',
          ] else ...[
            'begin 42/1',
            'wait 42/1',
          ],
          'disconnect 42',
          'close',
        ]);
        final steps = plan['steps'] as List<Map<String, Object?>>;
        final records = receipt['steps'] as List<Map<String, Object?>>;
        expect(records, hasLength(steps.length));
        for (final (i, step) in steps.indexed) {
          final record = records[i];
          expect(record['index'], i);
          expect(record['op'], step['op']);
          expect(record['ok'], isTrue);
          final phase = step['phase'];
          expect(record['observed'], {
            if (phase == null) 'handoff': step['action'] else 'phase': phase,
            if (phase == 'open') ...{'a': '17', 'b': '42'},
            if (phase == 'leaveA') 'link': '17',
            if (['readA', 'finishB', 'survivorB'].contains(phase)) ...{
              'link': phase == 'readA' ? '17' : '42',
              'hex': _target['expectedHex'],
            },
            if (phase == 'close') 'zero': true,
          });
        }
      },
    );
  }

  test('unrelated exact names and custom bytes work on both links', () async {
    const target = {
      'nameA': 'North',
      'nameB': 'South',
      'readUuid': 'AABBCCDD-0011-2233-4455-66778899AABB',
      'expectedHex': '00AF',
    };
    final central = _Central(target);
    central.a.value = central.b.value = Uint8List.fromList([0, 0xaf]);
    final receipt = await central.run(_plan(true, target: target));
    expect(receipt['verdict'], 'passed', reason: '${receipt['failure']}');
    expect(central.ads, isEmpty);
    final records = receipt['steps'] as List<Map<String, Object?>>;
    final reads = records.map((record) => record['observed'] as Map);
    expect(reads.map((item) => item['hex']).whereType<String>(), [
      '00af',
      '00af',
      '00af',
    ]);
  });

  test(
    'malformed or misplaced targets fail before opening the owner',
    () async {
      final central = _Central();
      Future<void> reject(Map<String, Object?> plan) async {
        final receipt = await central.run(plan);
        expect(receipt['verdict'], 'failed');
        expect(receipt['failure'], contains('target'));
      }

      for (final target in <Object?>[
        null,
        'bad',
        [],
        {..._target}..remove('nameB'),
        {..._target, 'extra': true},
        {..._target, 'nameA': ''},
        {..._target, 'nameB': ' '},
        {..._target, 'nameB': 42},
        {..._target, 'nameB': _target['nameA']},
        {..._target, 'nameB': ' ${_target['nameA']} '},
        {..._target, 'readUuid': '2a19'},
        {..._target, 'readUuid': 'z${_target['readUuid']!.substring(1)}'},
        for (final hex in ['', 'a', 'gg', 'aa bb', '0xff', 12])
          {..._target, 'expectedHex': hex},
      ]) {
        await reject(_plan(true, target: target));
      }
      final missing = _plan(false);
      (missing['steps'] as List<Map<String, Object?>>).first.remove('target');
      await reject(missing);
      for (final index in [1, 2, 9]) {
        final plan = _plan(true);
        (plan['steps'] as List<Map<String, Object?>>)[index]['target'] =
            _target;
        await reject(plan);
      }
      expect(central.calls, isEmpty);
    },
  );

  test(
    'failed verification cancels the held read and closes the owner',
    () async {
      final central = _Central();
      central.bridge.failVerify = true;
      final receipt = await central.run(_plan(true));
      expect(receipt['failure'], contains('fixture failed'));
      expect(central.calls, isNot(contains('discover 17')));
      expect(central.calls.sublist(central.calls.length - 4), [
        'cancel 42/1',
        'disconnect 17',
        'disconnect 42',
        'close',
      ]);
    },
  );

  test('invalid read fails the phase and still retires the owner', () async {
    final central = _Central();
    central.a.value = ascii.encode('bad');
    final receipt = await central.run(_plan(true));
    expect(receipt['verdict'], 'failed');
    expect(receipt['failure'], contains('readA'));
    expect(central.calls.last, 'close');
  });

  test('closed owner with failed cleanup cannot report zero', () async {
    final central = _Central()..failClose = true;
    final receipt = await central.run(_plan(false));
    expect(receipt['verdict'], 'failed');
    final last = (receipt['steps'] as List<Map<String, Object?>>).last;
    expect(last['ok'], isFalse);
    expect(last['observed'], {'phase': 'close'});
    expect(last['failure'], contains('resource-zero failed'));
    expect(central.calls.where((call) => call == 'close'), hasLength(1));
  });

  test('blank or duplicate native keys fail before connection', () async {
    for (final key in [' ', '17', ' 17 ']) {
      final central = _Central();
      central.b.key = key;
      final receipt = await central.run(_plan(false));
      expect(receipt['verdict'], 'failed');
      expect(central.calls, ['open', 'stop', 'close']);
    }
  });

  test('a missing hold boundary fails before opening the owner', () async {
    final central = _Central();
    final plan = _plan(true);
    (plan['steps'] as List).removeAt(3);
    final receipt = await central.run(plan);
    expect(receipt['verdict'], 'failed');
    expect(central.calls, isEmpty);
  });

  test('late _createCentral resolution after timeout is closed cleanly on cleanup', () async {
    final central = _Central();
    final completer = Completer<BlengCentral>();
    final probe = DualProbe(() => completer.future);
    final plan = _plan(false);
    final steps = (plan['steps'] as List).cast<Map<String, Object?>>();
    expect(probe.prepare(plan, steps), isNull);

    await expectLater(
      probe.run('open', 5),
      throwsA(isA<TimeoutException>()),
    );
    completer.complete(central);
    await probe.cleanup();
    expect(central.isClosed, isTrue);
    expect(central.calls, ['close']);
  });

  test('failing late _createCentral cleanup after timeout surfaces from cleanup()', () async {
    final central = _Central()..failClose = true;
    final completer = Completer<BlengCentral>();
    final probe = DualProbe(() => completer.future);
    final plan = _plan(false);
    final steps = (plan['steps'] as List).cast<Map<String, Object?>>();
    expect(probe.prepare(plan, steps), isNull);

    await expectLater(
      probe.run('open', 5),
      throwsA(isA<TimeoutException>()),
    );
    completer.complete(central);
    await expectLater(
      probe.cleanup(),
      throwsA(isA<StateError>()),
    );
    expect(central.calls, ['close']);
  });
}
