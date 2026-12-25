import 'dart:convert';
import 'dart:io';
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
      return true;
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

  testWidgets('malformed plan without steps writes plan-error receipt instead of hanging', (
    tester,
  ) async {
    final bridge = _MemorySceneBridge();
    final registry = SceneHarnessRegistry();
    bridge.files[file] = jsonEncode({'scene': 'broken', 'run_id': 'bad-steps'});
    final stop = startSceneWatcher(bridge, registry);
    addTearDown(stop);
    await tester.pump(const Duration(milliseconds: 100));
    stop();
    final receipt = jsonDecode(bridge.files[receiptFileName('bad-steps')]!);
    expect(receipt['verdict'], 'plan-error');
    expect(receipt['failure'], contains('steps'));
    expect(bridge.files[file], isNull);
  });

  testWidgets('non-string or unsafe run_id writes plan-error receipt and deletes plan', (
    tester,
  ) async {
    for (final rawRunId in <Object?>[42, '../escape', 'dir/file']) {
      final bridge = _MemorySceneBridge();
      final registry = SceneHarnessRegistry();
      bridge.files[file] = jsonEncode({'scene': 'broken', 'run_id': rawRunId, 'steps': []});
      final stop = startSceneWatcher(bridge, registry);
      await tester.pump(const Duration(milliseconds: 100));
      stop();
      final receipt = jsonDecode(bridge.files[receiptFileName()]!);
      expect(receipt['verdict'], 'plan-error');
      expect(bridge.files[file], isNull);
    }
  });

  test('DirectorySceneBridge rejects path traversal, absolute paths, and symlinks', () async {
    final tmp = await Directory.systemTemp.createTemp('bleng_scene_bridge_test_');
    final outside = await Directory.systemTemp.createTemp('bleng_scene_outside_');
    addTearDown(() async {
      await tmp.delete(recursive: true);
      await outside.delete(recursive: true);
    });
    final outsideFile = File('${outside.path}/secret.txt');
    await outsideFile.writeAsString('secret');
    await Link('${tmp.path}/symfile.txt').create(outsideFile.path);
    await Link('${tmp.path}/symdir').create(outside.path);

    final bridge = DirectorySceneBridge(tmp);
    for (final bad in const [
      '../escape',
      'a/../../b',
      '/etc/passwd',
      '',
      '.',
      '..',
      'symfile.txt',
      'symdir/secret.txt',
      'symdir/newfile.txt',
    ]) {
      expect(() => bridge.readText(bad), throwsArgumentError);
      expect(() => bridge.writeText(bad, 'x'), throwsArgumentError);
      expect(() => bridge.deletePath(bad), throwsArgumentError);
      expect(() => bridge.exists(bad), throwsArgumentError);
    }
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

  test(
    'fails closed before executing steps when resetSurface cannot release pinned owner',
    () async {
      final bridge = _MemorySceneBridge();
      final registry = SceneHarnessRegistry();
      var stepCalled = false;
      registry.setResetHandler(() async => false);
      registry.registerNode(
        WorkbenchIds.startSession,
        HarnessNode(
          disabled: () => false,
          press: () => stepCalled = true,
        ),
      );
      final receipt = await executeHarnessPlan(
        <String, Object?>{
          'scene': 'pinned-owner-fail-closed',
          'steps': <Object?>[
            <String, Object?>{'op': 'tap', 'id': WorkbenchIds.startSession},
          ],
        },
        bridge,
        registry,
        resetBeforeRun: true,
      );
      expect(receipt['verdict'], 'failed');
      expect(receipt['failure'], contains('previous native owner is still open'));
      expect(stepCalled, isFalse);
    },
  );

  for (final badRunId in const <String>['.', 'run1.', '.run1']) {
    testWidgets(
      'rejects leading or trailing dot run_id $badRunId as plan-error',
      (tester) async {
        final bridge = _MemorySceneBridge();
        final registry = SceneHarnessRegistry();
        bridge.files[file] = jsonEncode(<String, Object?>{
          'scene': 'dot-run-id',
          'run_id': badRunId,
          'steps': <Object?>[],
        });
        final stop = startSceneWatcher(bridge, registry);
        addTearDown(stop);
        await tester.pump(const Duration(milliseconds: 100));
        stop();
        expect(bridge.files[file], isNull);
        final receipt = jsonDecode(bridge.files[receiptFileName()]!);
        expect(receipt['verdict'], 'plan-error');
        expect(receipt['failure'], contains('run_id'));
      },
    );
  }

  test('DirectorySceneBridge rejects embedded NUL bytes and never deletes rootDir', () async {
    final tmp = await Directory.systemTemp.createTemp('bleng_scene_bridge_nul_');
    addTearDown(() async {
      if (await tmp.exists()) {
        await tmp.delete(recursive: true);
      }
    });
    final sentinel = File('${tmp.path}/keep.txt');
    await sentinel.writeAsString('safe');
    final bridge = DirectorySceneBridge(tmp);

    for (final bad in const <String>['\u0000', '.\u0000', 'file\u0000.json']) {
      await expectLater(
        () => bridge.deletePath(bad),
        throwsArgumentError,
      );
      await expectLater(
        () => bridge.writeText(bad, 'data'),
        throwsArgumentError,
      );
    }
    expect(await tmp.exists(), isTrue);
    expect(await sentinel.exists(), isTrue);
  });

  testWidgets('malformed plan reusing sealed run_id does not overwrite receipt and unscoped deletes plan before receipt', (tester) async {
    final bridge = _MemorySceneBridge();
    final registry = SceneHarnessRegistry();
    bridge.files[receiptFileName('sealed-1')] = jsonEncode({'verdict': 'passed', 'scene': 'ok'});
    bridge.files[file] = jsonEncode({'scene': 123, 'run_id': 'sealed-1', 'steps': [null]});
    final stop1 = startSceneWatcher(bridge, registry);
    addTearDown(stop1);
    await tester.pump(const Duration(milliseconds: 100));
    stop1();
    expect(bridge.files[file], isNull);
    expect(jsonDecode(bridge.files[receiptFileName('sealed-1')]!)['verdict'], 'passed');

    // Unscoped malformed steps must delete bleng-scene.json BEFORE writing bleng-scene-receipt.json.
    final bridge2 = _MemorySceneBridge();
    var planDeletedBeforeReceipt = false;
    bridge2.onWrite = (path) {
      if (path == receiptFileName()) {
        planDeletedBeforeReceipt = !bridge2.files.containsKey(file);
      }
    };
    bridge2.files[file] = jsonEncode({'scene': 'broken', 'steps': [null]});
    final stop2 = startSceneWatcher(bridge2, registry);
    addTearDown(stop2);
    await tester.pump(const Duration(milliseconds: 100));
    stop2();
    expect(planDeletedBeforeReceipt, isTrue);

    // Non-string step op and overflowing step_timeout_ms / timeout must not bypass resetSurface
    // or crash executeHarnessPlan.
    var resetCalled = false;
    final registry3 = SceneHarnessRegistry()
      ..setResetHandler(() async {
        resetCalled = true;
        return true;
      });
    final badOpReceipt = await executeHarnessPlan(
      <String, Object?>{
        'scene': 'bad-op',
        'step_timeout_ms': double.infinity,
        'steps': <Object?>[
          <String, Object?>{'op': 123, 'timeout': 1e306},
        ],
      },
      _MemorySceneBridge(),
      registry3,
      resetBeforeRun: false,
    );
    expect(badOpReceipt['verdict'], 'failed');
    expect(resetCalled, isTrue);

    // Transient planError writeText failure must NOT permanently remember runId and drop receipt.
    final bridge4 = _MemorySceneBridge();
    var writeAttempts = 0;
    bridge4.onWrite = (path) {
      if (path == receiptFileName('retry-1')) {
        writeAttempts += 1;
        if (writeAttempts == 1) {
          bridge4.files.remove(path);
          throw StateError('transient write error');
        }
      }
    };
    bridge4.files[file] = jsonEncode({'scene': 123, 'run_id': 'retry-1', 'steps': []});
    final stop4 = startSceneWatcher(bridge4, SceneHarnessRegistry());
    addTearDown(stop4);
    await tester.pump(const Duration(milliseconds: 100));
    await tester.pump(const Duration(milliseconds: 100));
    stop4();
    expect(writeAttempts, 2);
    expect(jsonDecode(bridge4.files[receiptFileName('retry-1')]!)['verdict'], 'plan-error');
  });

  test('normalizes int64-wrapping timeout and overflowing/fractional for & maxTaps safely', () async {
    // 1. Huge integer timeout (would wrap negative or small in int64 * 1000) does NOT fail at 1ms.
    final registry1 = SceneHarnessRegistry();
    var ready = false;
    registry1.registerNode(
      'flag',
      HarnessNode(text: () => ready ? 'ok' : 'pending'),
    );
    Future<void>.delayed(const Duration(milliseconds: 60), () {
      ready = true;
    });
    final r1 = await executeHarnessPlan(
      <String, Object?>{
        'scene': 'huge-int-timeout',
        'steps': <Object?>[
          <String, Object?>{
            'op': 'wait',
            'id': 'flag',
            'label': 'ok',
            'timeout': 10000000000000000,
          },
        ],
      },
      _MemorySceneBridge(),
      registry1,
      resetBeforeRun: false,
    );
    expect(r1['verdict'], 'passed');

    // 2. still with `for: 1e20` must NOT wrap holdDeadline negative and falsely pass in 0ms.
    final registry2 = SceneHarnessRegistry();
    var stillOk = true;
    registry2.registerNode(
      'steady',
      HarnessNode(text: () => stillOk ? 'held' : 'broken'),
    );
    Future<void>.delayed(const Duration(milliseconds: 60), () {
      stillOk = false;
    });
    final r2 = await executeHarnessPlan(
      <String, Object?>{
        'scene': 'huge-still-for',
        'steps': <Object?>[
          <String, Object?>{
            'op': 'still',
            'id': 'steady',
            'label': 'held',
            'for': 1e20,
          },
        ],
      },
      _MemorySceneBridge(),
      registry2,
      resetBeforeRun: false,
    );
    expect(r2['verdict'], 'failed');
    expect(r2['failure'], contains('broke condition'));

    // 3. background with `for: double.infinity` and tapUntil with `maxTaps: 0.1` / `double.infinity`
    //    must not throw UnsupportedError or truncate maxTaps to 0.
    final bridge3 = _MemorySceneBridge();
    String? bgReq;
    bridge3.onWrite = (path) {
      if (path == 'handoff/001-background.req') {
        bgReq = bridge3.writes[path];
        bridge3.files['handoff/001-background.ack'] = 'ok\n';
      }
    };
    var taps = 0;
    final registry3 = SceneHarnessRegistry();
    registry3.registerNode(
      'btn',
      HarnessNode(press: () => taps += 1),
    );
    registry3.registerNode(
      'done',
      HarnessNode(text: () => taps >= 1 ? 'yes' : 'no'),
    );
    final r3 = await executeHarnessPlan(
      <String, Object?>{
        'scene': 'edge-numeric',
        'sequenced_handoffs': true,
        'steps': <Object?>[
          <String, Object?>{'op': 'background', 'for': double.infinity},
          <String, Object?>{
            'op': 'tapUntil',
            'id': 'btn',
            'maxTaps': 0.1,
            'until': <String, Object?>{'id': 'done', 'label': 'yes'},
          },
        ],
      },
      bridge3,
      registry3,
      resetBeforeRun: false,
    );
    expect(r3['verdict'], 'passed');
    expect(jsonDecode(bgReq!)['seconds'], 3.0);
    expect(taps, 1);
    // Receipt returned by executeHarnessPlan must serialize cleanly even when input had Infinity.
    expect(() => jsonEncode(r3), returnsNormally);
  });

  testWidgets('watcher serializes receipts cleanly for valid JSON plans containing 1e500', (tester) async {
    final bridge = _MemorySceneBridge();
    final registry = SceneHarnessRegistry()
      ..registerNode('flag', HarnessNode(text: () => 'ok'));
    bridge.onWrite = (path) {
      if (path == 'handoff/001-background.req') {
        bridge.files['handoff/001-background.ack'] = 'ok\n';
      }
    };
    bridge.files[file] =
        '{"scene":"inf-json","run_id":"inf-1","sequenced_handoffs":true,'
        '"steps":[{"op":"background","for":1e500},'
        '{"op":"wait","id":"flag","label":"ok","timeout_ms":1e500}]}';
    final stop = startSceneWatcher(bridge, registry);
    addTearDown(stop);
    await tester.pump(const Duration(milliseconds: 100));
    stop();
    final receipt = jsonDecode(bridge.files[receiptFileName('inf-1')]!);
    expect(receipt['verdict'], 'passed');
    expect((receipt['steps'] as List).length, 2);
  });

  test('rejects missing/null/non-finite status expectations and non-finite string fields', () async {
    // Non-finite or null status expectations on missing keys must NOT falsely pass, and
    // non-finite values in string fields (e.g. `advance: 1e500`) must still fail with TypeError
    // while producing a clean JSON-encodable failed receipt.
    final registry2 = SceneHarnessRegistry()
      ..registerNode('run-status', HarnessNode(text: () => 'state=started'))
      ..registerNode('flag', HarnessNode(text: () => 'ok'))
      ..registerNode('btn', HarnessNode(press: () {}));
    for (final expected in const <Object?>[null, double.infinity]) {
      final statusReceipt = await executeHarnessPlan(
        <String, Object?>{
          'scene': 'null-status',
          'steps': <Object?>[
            <String, Object?>{
              'op': 'wait',
              'id': 'run-status',
              'timeout_ms': 60,
              'status': <String, Object?>{'missingKey': expected},
            },
          ],
        },
        _MemorySceneBridge(),
        registry2,
        resetBeforeRun: false,
      );
      expect(statusReceipt['verdict'], 'failed');
      expect(() => jsonEncode(statusReceipt), returnsNormally);
    }

    final badAdvanceReceipt = await executeHarnessPlan(
      <String, Object?>{
        'scene': 'bad-advance',
        'steps': <Object?>[
          <String, Object?>{
            'op': 'tapUntil',
            'id': 'btn',
            'advance': double.infinity,
            'until': <String, Object?>{'id': 'flag', 'label': 'ok'},
          },
        ],
      },
      _MemorySceneBridge(),
      registry2,
      resetBeforeRun: false,
    );
    expect(badAdvanceReceipt['verdict'], 'failed');
    expect(() => jsonEncode(badAdvanceReceipt), returnsNormally);

    for (final badPredicate in const <Map<String, Object?>>[
      {'label': double.infinity},
      {'label': null},
      {'labelContains': 42},
      {'status': 'state=closed'},
      {'status': null},
      {'enabled': 'false'},
      {'exists': 'false'},
    ]) {
      final badCondReceipt = await executeHarnessPlan(
        <String, Object?>{
          'scene': 'bad-condition',
          'steps': <Object?>[
            <String, Object?>{'op': 'wait', 'id': 'run-status', ...badPredicate},
          ],
        },
        _MemorySceneBridge(),
        registry2,
        resetBeforeRun: false,
      );
      expect(badCondReceipt['verdict'], 'failed', reason: '$badPredicate');
      expect(() => jsonEncode(badCondReceipt), returnsNormally);
    }
  });
}
