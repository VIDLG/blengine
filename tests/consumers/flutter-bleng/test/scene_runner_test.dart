import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_bleng/flutter_bleng.dart';
import 'package:flutter_bleng/src/facade/central.dart'
    show createBlengCentralForTesting;
import 'package:flutter_bleng/src/generated/bleng_core.dart'
    show BluetoothUuid, ScanOptions, ServiceData;
import 'package:flutter_bleng/src/generated/bleng_ffi.dart' as ffi;
import 'package:flutter_bleng_host/main.dart';
import 'package:flutter_bleng_host/scene/ids.dart';
import 'package:flutter_bleng_host/scene/run_status.dart';
import 'package:flutter_bleng_host/scene/scene_bridge.dart';
import 'package:flutter_bleng_host/scene/scene_harness_registry.dart';
import 'package:flutter_bleng_host/scene/scene_runner.dart';
import 'package:flutter_test/flutter_test.dart';

class _MemorySceneBridge implements SceneBridge {
  final Map<String, String> files = <String, String>{};
  void Function(String path)? onWrite;
  final writes = <String, String>{};
  final polls = <String>[];

  @override
  Future<String?> readText(String relativePath) async => files[relativePath];

  @override
  Future<void> writeText(String relativePath, String content) async {
    writes[relativePath] = content;
    onWrite?.call(relativePath);
    files[relativePath] = content;
  }

  @override
  Future<void> deletePath(String relativePath) async {
    files.remove(relativePath);
    files.removeWhere((k, _) => k.startsWith('$relativePath/'));
  }

  @override
  Future<bool> exists(String relativePath) async {
    polls.add(relativePath);
    return files.containsKey(relativePath) ||
        files.keys.any((k) => k.startsWith('$relativePath/'));
  }
}

class _NoopLifecycle implements BlengLifecycleBridge {
  @override
  Future<void> ensureReady() async {}
  @override
  Future<void> hold(int ownerId) async {}
  @override
  Future<void> retire(int? ownerId) async {}
}

class _FakePeripheral implements ffi.CentralPeripheral {
  @override
  String key() => 'peer-1';
  @override
  String? localName() => 'BLENG-DK';
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeScanStop implements ffi.CentralScanStop {
  @override
  Future<void> wait({required int timeoutMs}) async {}
  @override
  Future<CancelOutcome> cancel() async => CancelOutcome.alreadyTerminal;
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeScan implements ffi.CentralScan {
  bool _pulled = false;

  @override
  Future<void> waitStarted({required int timeoutMs}) async {}

  @override
  Future<ffi.ForeignScanBatch> nextObservations({
    required int maxItems,
    required int timeoutMs,
  }) async {
    if (!_pulled) {
      _pulled = true;
      return ffi.ForeignScanBatch(
        advertisements: <ffi.ForeignScanAdvertisement>[
          ffi.ForeignScanAdvertisement(
            peripheral: _FakePeripheral(),
            localName: 'BLENG-DK',
            advertisedServices: <BluetoothUuid>[
              BluetoothUuid(value: '0000180d-0000-1000-8000-00805f9b34fb'),
            ],
            manufacturerData: <ManufacturerData>[
              ManufacturerData(
                companyId: 0x0059,
                payload: Uint8List.fromList(<int>[0x01, 0x02]),
              ),
            ],
            serviceData: const <ServiceData>[],
            rssi: -48,
            connectable: true,
          ),
        ],
      );
    }
    return ffi.ForeignScanBatch(
      advertisements: const <ffi.ForeignScanAdvertisement>[],
      ended: ffi.ForeignScanEnd(reason: ffi.ForeignScanEndReason.requested),
    );
  }

  @override
  ffi.CentralScanStop beginStop() => _FakeScanStop();

  @override
  void detach() {}

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeCentral implements ffi.CentralInterface {
  @override
  int ownerId() => 101;

  @override
  Future<ffi.ForeignOwnerStart> start() async => ffi.ForeignOwnerStart(
    adapterSnapshot: AdapterSnapshot(
      state: AdapterState.poweredOn,
      scanAuthorization: AuthorizationState.authorized,
      connectionAuthorization: AuthorizationState.authorized,
      name: 'FakeHost',
    ),
  );

  @override
  ffi.CentralScan beginScan({required ScanOptions options}) => _FakeScan();

  @override
  Future<ffi.ForeignOwnerClose> shutdownReceipt() async =>
      ffi.ForeignOwnerClose(ownerClosed: true);

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  const claim = 'bleng-scene-claim.txt';
  const file = 'bleng-scene.json';
  String plan([String? id]) =>
      jsonEncode({'scene': 'scan', 'run_id': ?id, 'steps': []});

  for (final sequenced in [false, true]) {
    test(
      'gates survive command cleanup without polling, sequenced=$sequenced',
      () async {
        final bridge = _MemorySceneBridge();
        const gates = [
          'subscription-enabled',
          'connected',
          'subscription-disabled',
        ];
        final req = sequenced ? 'handoff/004-publish.req' : 'handoff/publish';
        final ack = sequenced
            ? 'handoff/004-publish.ack'
            : 'handoff/publish-applied';
        bridge.onWrite = (path) {
          if (path == req) bridge.files[ack] = 'ready\n';
        };
        final receipt = await executeHarnessPlan(
          {
            'scene': 'handoffs',
            'run_id': 'gates',
            'sequenced_handoffs': sequenced,
            'steps': [
              for (final action in [...gates, 'publish'])
                {'op': 'handoff', 'action': action, 'timeout_ms': 100},
            ],
          },
          bridge,
          SceneHarnessRegistry(),
          resetBeforeRun: false,
        );
        expect(receipt['verdict'], 'passed');
        expect(bridge.polls, [ack]);
        expect(bridge.files.keys, [
          for (final (i, action) in gates.indexed)
            sequenced ? 'handoff/00${i + 1}-$action.req' : 'handoff/$action',
        ]);
        for (final body in bridge.files.values) {
          expect(jsonDecode(body), {'run_id': 'gates'});
        }
        await executeHarnessPlan(
          {'scene': 'next'},
          bridge,
          SceneHarnessRegistry(),
          resetBeforeRun: false,
        );
        expect(bridge.files, isEmpty);
      },
    );
  }

  for (final action in [
    'peer-withdraw',
    'peer-return',
    'connected-extra',
    '../publish',
  ]) {
    test('rejects unsupported handoff $action before file IPC', () async {
      final bridge = _MemorySceneBridge();

      final receipt = await executeHarnessPlan(
        {
          'scene': 'invalid',
          'steps': [
            {'op': 'handoff', 'action': action, 'timeout_ms': 1},
          ],
        },
        bridge,
        SceneHarnessRegistry(),
        resetBeforeRun: false,
      );
      expect(receipt['verdict'], 'failed');
      expect(receipt['failure'], contains('unsupported mobile handoff'));
      expect(bridge.writes, isEmpty);
    });
  }

  test(
    'missing command ACK fails without removing the preceding gate',
    () async {
      final bridge = _MemorySceneBridge();
      final receipt = await executeHarnessPlan(
        {
          'scene': 'missing-ack',
          'sequenced_handoffs': true,
          'steps': [
            for (final action in ['connected', 'withdraw'])
              {'op': 'handoff', 'action': action, 'timeout_ms': 5},
          ],
        },
        bridge,
        SceneHarnessRegistry(),
        resetBeforeRun: false,
      );
      expect(receipt['verdict'], 'failed');
      expect(
        receipt['failure'],
        contains('waiting for handoff/002-withdraw.ack'),
      );
      expect(bridge.files.keys, ['handoff/001-connected.req']);
    },
  );

  test('background coalesces publish and activate into one command', () async {
    final bridge = _MemorySceneBridge();
    bridge.onWrite = (path) {
      bridge.files['handoff/001-background.ack'] = 'ready\n';
    };
    final receipt = await executeHarnessPlan(
      {
        'scene': 'background',
        'run_id': 'bg',
        'sequenced_handoffs': true,
        'steps': [
          {'op': 'background', 'for': 15},
          {'op': 'handoff', 'action': 'publish'},
          {'op': 'activate'},
        ],
      },
      bridge,
      SceneHarnessRegistry(),
      resetBeforeRun: false,
    );
    expect(receipt['verdict'], 'passed');
    expect(receipt['steps'], hasLength(3));
    expect(bridge.writes.keys, ['handoff/001-background.req']);
    expect(jsonDecode(bridge.writes.values.single), {
      'seconds': 15,
      'run_id': 'bg',
      'after_dwell': ['publish', 'activate'],
    });
    expect(bridge.polls, ['handoff/001-background.ack']);
    expect(bridge.files, isEmpty);
  });

  test('handoff step merges step payload with run_id', () async {
    final bridge = _MemorySceneBridge();
    bridge.onWrite = (path) {
      if (path == 'handoff/001-publish.req') {
        bridge.files['handoff/001-publish.ack'] = 'ready\n';
      }
    };
    final receipt = await executeHarnessPlan(
      {
        'scene': 'handoff-payload',
        'run_id': 'run-42',
        'sequenced_handoffs': true,
        'steps': [
          {
            'op': 'handoff',
            'action': 'publish',
            'payload': {'extra': 'value'},
          },
        ],
      },
      bridge,
      SceneHarnessRegistry(),
      resetBeforeRun: false,
    );
    expect(receipt['verdict'], 'passed');
    expect(jsonDecode(bridge.writes['handoff/001-publish.req']!), {
      'extra': 'value',
      'run_id': 'run-42',
    });
  });

  testWidgets('restart skips abandoned runs and preserves the next plan', (
    tester,
  ) async {
    final bridge = _MemorySceneBridge();
    final registry = SceneHarnessRegistry();
    final executed = <String?>[];
    registry.setResetHandler(() async {
      executed.add(bridge.files[claim]);
    });
    Future<void> poll() async {
      final stop = startSceneWatcher(bridge, registry);
      try {
        await tester.pump(const Duration(milliseconds: 100));
      } finally {
        stop();
      }
    }

    bridge.files[file] = plan('abandoned');
    bridge.files[claim] = 'abandoned';
    await poll();
    expect(executed, isEmpty);
    expect(bridge.files[receiptFileName('abandoned')], isNull);

    bridge.files[file] = plan('next');
    bridge.onWrite = (path) {
      if (path == receiptFileName('next')) {
        bridge.files[file] = plan('successor');
      }
    };
    await poll();
    expect(bridge.files[file], plan('successor'));
    await poll();
    expect(executed, ['next', 'successor']);
    expect(bridge.files[file], isNull);
    expect(
      jsonDecode(bridge.files[receiptFileName('successor')]!)['verdict'],
      'passed',
    );
    bridge.files[file] = plan('next');
    await poll();
    expect(executed, ['next', 'successor']);
    bridge.files[file] = plan();
    await poll();
    expect(bridge.files[receiptFileName()], isNotNull);
    expect(bridge.files[claim], 'successor');
  });

  testWidgets('claim failure reports plan-error before reset', (tester) async {
    final bridge = _MemorySceneBridge();
    final registry = SceneHarnessRegistry();
    registry.setResetHandler(() async => fail('unclaimed execution'));
    bridge.files[file] = plan('blocked');
    bridge.onWrite = (path) {
      if (path == claim) throw StateError('disk full');
    };
    final stop = startSceneWatcher(bridge, registry);
    addTearDown(stop);
    await tester.pump(const Duration(milliseconds: 100));
    stop();
    final receipt = jsonDecode(bridge.files[receiptFileName('blocked')]!);
    expect(receipt['verdict'], 'plan-error');
    expect(receipt['failure'], contains('disk full'));
  });

  testWidgets(
    'in-process SceneRunner executes declarative scan plan and emits schema-v1 receipt',
    (WidgetTester tester) async {
      final registry = SceneHarnessRegistry();
      final bridge = _MemorySceneBridge();

      await tester.pumpWidget(
        BlengWorkbenchApp(
          registry: registry,
          sceneBridge: bridge,
          startWatcher: false,
          createCentral: () => createBlengCentralForTesting(
            lifecycle: _NoopLifecycle(),
            centralFactory: () => _FakeCentral(),
          ),
        ),
      );

      final plan = <String, Object?>{
        'scene': 'scan-smoke',
        'run_id': 'run-001',
        'sequenced_handoffs': true,
        'steps': <Map<String, Object?>>[
          <String, Object?>{'op': 'tap', 'id': WorkbenchIds.startSession},
          <String, Object?>{
            'op': 'wait',
            'id': WorkbenchIds.runStatus,
            'status': <String, Object?>{'state': 'started'},
          },
          <String, Object?>{'op': 'tap', 'id': WorkbenchIds.startScan},
          <String, Object?>{
            'op': 'wait',
            'id': WorkbenchIds.runStatus,
            'status': <String, Object?>{'scan': 'running'},
          },
          <String, Object?>{'op': 'tap', 'id': WorkbenchIds.nextScanEvent},
          <String, Object?>{
            'op': 'wait',
            'id': WorkbenchIds.runStatus,
            'status': <String, Object?>{'scanTotal': '1'},
          },
          <String, Object?>{
            'op': 'read',
            'id': WorkbenchIds.runStatus,
            'as': 'after_scan',
          },
          <String, Object?>{'op': 'tap', 'id': WorkbenchIds.closeSession},
          <String, Object?>{
            'op': 'wait',
            'id': WorkbenchIds.runStatus,
            'status': <String, Object?>{'state': 'closed'},
          },
        ],
      };

      final receipt = await tester.runAsync(
        () => executeHarnessPlan(plan, bridge, registry, platformOS: 'macos'),
      );
      await tester.pump();

      expect(receipt, isNotNull);
      expect(receipt!['schema_version'], 1);
      expect(receipt['driver'], 'flutter-macos-scene-driver');
      expect(receipt['verdict'], 'passed');
      expect(receipt['failure'], isNull);

      final observations = receipt['observations'] as Map<String, String>;
      final parsed = parseStatusMap(observations['after_scan']!);
      expect(parsed.keys.toList(), runStatusKeys);
      expect(parsed['state'], 'started');
      expect(parsed['scan'], 'running');
      expect(parsed['scanTotal'], '1');
      expect(jsonEncode(receipt), contains('flutter-macos-scene-driver'));
    },
  );
}
