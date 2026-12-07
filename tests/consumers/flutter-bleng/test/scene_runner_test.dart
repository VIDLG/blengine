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

  @override
  Future<String?> readText(String relativePath) async => files[relativePath];

  @override
  Future<void> writeText(String relativePath, String content) async {
    files[relativePath] = content;
  }

  @override
  Future<void> deletePath(String relativePath) async {
    files.remove(relativePath);
    files.removeWhere((k, _) => k.startsWith('$relativePath/'));
  }

  @override
  Future<bool> exists(String relativePath) async =>
      files.containsKey(relativePath) ||
      files.keys.any((k) => k.startsWith('$relativePath/'));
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
  testWidgets('in-process SceneRunner executes declarative scan plan and emits schema-v1 receipt',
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
      () => executeHarnessPlan(
        plan,
        bridge,
        registry,
        platformOS: 'macos',
      ),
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
  });
}
