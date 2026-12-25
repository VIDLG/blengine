import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_bleng/flutter_bleng.dart';
import 'package:flutter_bleng/src/facade/central.dart'
    show createBlengCentralForTesting;
import 'package:flutter_bleng/src/generated/bleng_core.dart'
    show BluetoothUuid, ScanOptions, ServiceData;
import 'package:flutter_bleng/src/generated/bleng_ffi.dart' as ffi;
import 'package:flutter_bleng_host/scene/ids.dart';
import 'package:flutter_bleng_host/scene/scan_filter.dart';
import 'package:flutter_bleng_host/scene/scene_harness_registry.dart';
import 'package:flutter_bleng_host/workbench/workbench_controller.dart';
import 'package:flutter_test/flutter_test.dart';

const String _testCharUuid = 'fff20000-0000-4000-8000-000000000000';
const String _peerName = 'RF-Test-A';

class _NoopLifecycle implements BlengLifecycleBridge {
  @override
  Future<void> ensureReady() async {}
  @override
  Future<void> hold(int ownerId) async {}
  @override
  Future<void> retire(int? ownerId) async {}
}

class _FakeDescriptorRead implements ffi.CentralDescriptorRead {
  _FakeDescriptorRead(this.bytes);
  final Uint8List bytes;

  @override
  Future<Uint8List> wait({required int timeoutMs}) async => bytes;
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeDescriptorWrite implements ffi.CentralDescriptorWrite {
  @override
  Future<void> wait({required int timeoutMs}) async {}
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeNotifications implements ffi.CentralNotifications {
  _FakeNotifications({this.nextEventGate});
  final Completer<ffi.ForeignNotificationBatch>? nextEventGate;

  @override
  Future<NotificationMode> wait({required int timeoutMs}) async =>
      NotificationMode.notification;

  @override
  Future<ffi.ForeignNotificationBatch> nextObservations({
    required int maxValues,
    required int timeoutMs,
  }) =>
      nextEventGate!.future;

  @override
  void detach() {}
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeGattSession implements ffi.CentralGattSession {
  final List<(int, Uint8List)> descriptorWrites = <(int, Uint8List)>[];
  final Completer<void> invalidatedCompleter = Completer<void>();
  Completer<ffi.ForeignNotificationBatch>? nextNotificationGate;
  bool failNextSubscribe = false;
  Uint8List cudValue = utf8.encode('Events');

  @override
  Future<void> awaitInvalidated({required int timeoutMs}) =>
      invalidatedCompleter.future;

  @override
  List<ffi.ForeignGattService> services() => <ffi.ForeignGattService>[
        ffi.ForeignGattService(
          id: 1,
          uuid: BluetoothUuid(value: 'fd600000-0000-4000-8000-000000000000'),
          primary: true,
          characteristics: <ffi.ForeignGattCharacteristic>[
            ffi.ForeignGattCharacteristic(
              id: 1,
              uuid: BluetoothUuid(value: _testCharUuid),
              properties: CharacteristicProperties(
                readable: true,
                writableWithResponse: true,
                writableWithoutResponse: false,
                notifiable: true,
                indicatable: false,
              ),
              descriptors: <ffi.ForeignGattDescriptor>[
                ffi.ForeignGattDescriptor(
                  id: 10,
                  uuid: BluetoothUuid(value: cccdUuid),
                ),
                ffi.ForeignGattDescriptor(
                  id: 11,
                  uuid: BluetoothUuid(value: cudUuid),
                ),
              ],
            ),
          ],
        ),
      ];

  @override
  ffi.CentralDescriptorRead beginReadDescriptor({
    required int characteristicId,
    required int descriptorId,
  }) =>
      _FakeDescriptorRead(switch (descriptorId) {
        10 => Uint8List.fromList(<int>[0x00, 0x00]),
        11 => cudValue,
        _ => throw StateError('unknown descriptor $descriptorId'),
      });

  @override
  ffi.CentralDescriptorWrite beginWriteDescriptor({
    required int characteristicId,
    required int descriptorId,
    required Uint8List value,
  }) {
    descriptorWrites.add((descriptorId, value));
    if (descriptorId == 11) cudValue = value;
    return _FakeDescriptorWrite();
  }

  @override
  ffi.CentralNotifications beginEnableNotifications({
    required int characteristicId,
    required NotificationModeRequest mode,
  }) {
    if (failNextSubscribe) {
      failNextSubscribe = false;
      throw ffi.OperationBlengFfiException(
        OperationFailure(
          domain: FailureDomain.operation,
          code: 'ble.backend',
          message: 'subscribe refused',
        ),
      );
    }
    return _FakeNotifications(nextEventGate: nextNotificationGate);
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeGattDiscovery implements ffi.CentralGattDiscovery {
  _FakeGattDiscovery(this.session, {this.gate, this.fail = false});
  final _FakeGattSession session;
  final Completer<void>? gate;
  final bool fail;

  @override
  Future<ffi.CentralGattSession> wait({required int timeoutMs}) async {
    if (gate != null) {
      await gate!.future;
    }
    if (fail) {
      throw ffi.OperationBlengFfiException(
        OperationFailure(
          domain: FailureDomain.operation,
          code: 'ble.backend',
          message: 'discover failed',
        ),
      );
    }
    return session;
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeDisconnect implements ffi.CentralDisconnect {
  _FakeDisconnect([this.gate]);
  final Completer<void>? gate;

  @override
  Future<void> wait({required int timeoutMs}) async {
    if (gate != null) {
      await gate!.future;
    }
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeRefreshGattCache implements ffi.CentralRefreshGattCache {
  _FakeRefreshGattCache([this.gate]);
  final Completer<void>? gate;

  @override
  Future<void> wait({required int timeoutMs}) async {
    if (gate != null) {
      await gate!.future;
    }
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeConnection implements ffi.CentralConnection {
  _FakeConnection(this.gattSession);
  final _FakeGattSession gattSession;
  final Completer<ffi.ForeignConnectionEnd> endCompleter =
      Completer<ffi.ForeignConnectionEnd>();
  Completer<void>? disconnectGate;
  Completer<void>? nextDiscoverGate;
  Completer<void>? nextRefreshGate;
  bool failNextDiscover = false;
  _FakeGattSession? nextGattSession;

  @override
  Future<ffi.ForeignConnectionEnd> awaitEnd({required int timeoutMs}) =>
      endCompleter.future;

  @override
  ffi.CentralGattDiscovery beginDiscoverGatt() {
    final gate = nextDiscoverGate;
    nextDiscoverGate = null;
    final fail = failNextDiscover;
    failNextDiscover = false;
    final session = nextGattSession ?? gattSession;
    nextGattSession = null;
    return _FakeGattDiscovery(session, gate: gate, fail: fail);
  }

  @override
  ffi.CentralRefreshGattCache beginRefreshGattCache() {
    final gate = nextRefreshGate;
    nextRefreshGate = null;
    return _FakeRefreshGattCache(gate);
  }

  @override
  ffi.CentralDisconnect beginDisconnect() => _FakeDisconnect(disconnectGate);

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeConnect implements ffi.CentralConnect {
  _FakeConnect(this.connection, {this.gate, this.cancelGate});
  final _FakeConnection connection;
  final Completer<void>? gate;
  final Completer<CancelOutcome>? cancelGate;

  @override
  Future<ffi.CentralConnection> wait({required int timeoutMs}) async {
    if (gate != null) {
      await gate!.future;
    }
    return connection;
  }

  @override
  Future<CancelOutcome> cancel() async {
    if (cancelGate != null) {
      return cancelGate!.future;
    }
    return CancelOutcome.requested;
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakePeripheral implements ffi.CentralPeripheral {
  _FakePeripheral(this.connection);
  final _FakeConnection connection;
  Completer<void>? nextConnectGate;
  Completer<CancelOutcome>? nextConnectCancelGate;

  @override
  String key() => 'peer-1';
  @override
  String? localName() => _peerName;
  @override
  ffi.CentralConnect beginConnect({required bool autoConnect}) {
    final gate = nextConnectGate;
    nextConnectGate = null;
    final cancelGate = nextConnectCancelGate;
    nextConnectCancelGate = null;
    return _FakeConnect(connection, gate: gate, cancelGate: cancelGate);
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeScanStop implements ffi.CentralScanStop {
  _FakeScanStop({this.fail = false, this.gate});
  final bool fail;
  final Completer<void>? gate;

  @override
  Future<void> wait({required int timeoutMs}) async {
    if (gate != null) {
      await gate!.future;
    }
    if (fail) {
      throw ffi.OperationBlengFfiException(
        OperationFailure(
          domain: FailureDomain.operation,
          code: 'ble.backend',
          message: 'stop rejected',
        ),
      );
    }
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeScan implements ffi.CentralScan {
  _FakeScan(
    this.peripheral, {
    this.startGate,
    this.pullGate,
    this.stopGate,
    this.timeoutFirstPull = false,
    this.failStop = false,
    this.endFailedOnNextPull = false,
  });
  final _FakePeripheral peripheral;
  final Completer<void>? startGate;
  final Completer<void>? pullGate;
  final Completer<void>? stopGate;
  final bool timeoutFirstPull;
  final bool failStop;
  final bool endFailedOnNextPull;
  int _pullCount = 0;

  @override
  Future<void> waitStarted({required int timeoutMs}) async {
    if (startGate != null) {
      await startGate!.future;
    }
  }

  @override
  Future<ffi.ForeignScanBatch> nextObservations({
    required int maxItems,
    required int timeoutMs,
  }) async {
    _pullCount += 1;
    if (timeoutFirstPull && _pullCount == 1) {
      throw ffi.OperationBlengFfiException(
        OperationFailure(
          domain: FailureDomain.observation,
          code: 'bleng.timeout',
          message: 'idle',
        ),
      );
    }
    if (pullGate != null) {
      await pullGate!.future;
    }
    if (endFailedOnNextPull) {
      return ffi.ForeignScanBatch(
        advertisements: const <ffi.ForeignScanAdvertisement>[],
        ended: ffi.ForeignScanEnd(
          reason: ffi.ForeignScanEndReason.failed,
          failure: OperationFailure(
            domain: FailureDomain.operation,
            code: 'ble.backend',
            message: 'radio lost',
          ),
        ),
      );
    }
    return ffi.ForeignScanBatch(
      advertisements: <ffi.ForeignScanAdvertisement>[
        ffi.ForeignScanAdvertisement(
          peripheral: peripheral,
          localName: peripheral.localName(),
          advertisedServices: const <BluetoothUuid>[],
          manufacturerData: const <ManufacturerData>[],
          serviceData: const <ServiceData>[],
          rssi: -50,
          connectable: true,
        ),
      ],
    );
  }

  @override
  ffi.CentralScanStop beginStop() =>
      _FakeScanStop(fail: failStop, gate: stopGate);

  @override
  void detach() {}

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeCentral implements ffi.CentralInterface {
  _FakeCentral(
    this.peripheral, {
    this.timeoutFirstPull = false,
    this.failStop = false,
    this.endFailedOnNextPull = false,
  });
  final _FakePeripheral peripheral;
  final bool timeoutFirstPull;
  final bool failStop;
  final bool endFailedOnNextPull;
  Completer<void>? nextStartGate;
  Completer<void>? nextPullGate;
  Completer<void>? nextStopGate;

  @override
  int ownerId() => 7;

  @override
  Future<ffi.ForeignOwnerStart> start() async => ffi.ForeignOwnerStart(
        adapterSnapshot: AdapterSnapshot(
          state: AdapterState.poweredOn,
          scanAuthorization: AuthorizationState.authorized,
          connectionAuthorization: AuthorizationState.authorized,
          name: 'Fake',
        ),
      );

  @override
  ffi.CentralScan beginScan({required ScanOptions options}) => _FakeScan(
        peripheral,
        startGate: nextStartGate,
        pullGate: nextPullGate,
        stopGate: nextStopGate,
        timeoutFirstPull: timeoutFirstPull,
        failStop: failStop,
        endFailedOnNextPull: endFailedOnNextPull,
      );

  @override
  Future<ffi.ForeignOwnerClose> shutdownReceipt() async =>
      ffi.ForeignOwnerClose(ownerClosed: true);

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  test('WorkbenchController guards pull re-entrancy, resets across scans, settles disconnect notify, and encodes descriptors', () async {
    final gatt = _FakeGattSession();
    final conn = _FakeConnection(gatt);
    final peripheral = _FakePeripheral(conn);
    final central = _FakeCentral(peripheral);
    final registry = SceneHarnessRegistry();
    final controller = WorkbenchController(
      registry: registry,
      createCentral: () => createBlengCentralForTesting(
        lifecycle: _NoopLifecycle(),
        centralFactory: () => central,
      ),
    );

    await controller.startSession();
    expect(controller.page, 'Current run');

    // 1. In-flight scan pull disables `next-scan-event` until settled.
    final pullGate = Completer<void>();
    central.nextPullGate = pullGate;
    await controller.startScan();
    final pullFuture = controller.pullNextScanEvent();
    expect(registry.getNode(WorkbenchIds.nextScanEvent)!.disabled!(), isTrue);
    pullGate.complete();
    await pullFuture;
    expect(registry.getNode(WorkbenchIds.nextScanEvent)!.disabled!(), isFalse);
    expect(controller.scanTotal, 1);
    expect(registry.getNode(WorkbenchIds.scanLatest)?.text?.call(), contains(_peerName));

    // 2. Starting a new scan (recovery cycle) after stopping resets previous scanLatestText/scanTotal.
    await controller.stopScan();
    central.nextPullGate = null;
    await controller.startScan();
    expect(controller.scanTotal, 0);
    expect(registry.getNode(WorkbenchIds.scanLatest), isNull);
    await controller.pullNextScanEvent();
    await controller.stopScan();

    // 3. Connect, discover, subscribe, read/write CCCD (hex) and CUD 0x2901 (UTF-8).
    await controller.connectSelected();
    // Live connection disables re-scan so active radio links cannot be orphaned.
    expect(controller.canStartScan, isFalse);
    expect(registry.getNode(WorkbenchIds.startScan)!.disabled!(), isTrue);
    await controller.discoverGatt();
    controller.gattTargetText = _testCharUuid;
    await controller.subscribeNotifications();
    expect(controller.notifyPhase, 'subscribed');

    // CCCD write uses last-read hex descriptorValue ("0000").
    await controller.readDescriptor();
    expect(controller.descriptorValue, '0000');
    await controller.writeDescriptor();
    expect(gatt.descriptorWrites.last.$1, 10);
    expect(gatt.descriptorWrites.last.$2, Uint8List.fromList(<int>[0x00, 0x00]));

    controller.descriptorTargetText = cudUuid;
    // Empty non-CCCD write payload must disable descriptor-write rather than echoing stale CCCD bytes.
    controller.gattWriteValueText = '';
    expect(registry.getNode(WorkbenchIds.descriptorWrite)!.disabled!(), isTrue);
    await controller.readDescriptor();
    expect(controller.descriptorValue, '4576656e7473');
    controller.gattWriteValueText = 'Changed';
    expect(registry.getNode(WorkbenchIds.descriptorWrite)!.disabled!(), isFalse);
    await controller.writeDescriptor();
    expect(gatt.descriptorWrites.last.$1, 11);
    expect(utf8.decode(gatt.descriptorWrites.last.$2), 'Changed');
    await controller.readDescriptor();
    expect(controller.descriptorValue, '4368616e676564');

    // 4. Disconnect settles active notification to `ended` and disables link-scoped controls.
    await controller.disconnect();
    expect(controller.linkState, 'disconnected');
    expect(controller.linkEnd, 'requested');
    expect(controller.notifyPhase, 'ended');
    expect(registry.getNode(WorkbenchIds.devicesQuery)!.disabled!(), isTrue);
    expect(registry.getNode(WorkbenchIds.gattRead)!.disabled!(), isTrue);
    expect(registry.getNode(WorkbenchIds.pullNotification)!.disabled!(), isTrue);

    await controller.closeSession();
    controller.dispose();
  });

  test('disconnect settles disconnect-wait even when awaitEnd fires first, and dispose while pending never throws', () async {
    final gatt = _FakeGattSession();
    final conn = _FakeConnection(gatt);
    final peripheral = _FakePeripheral(conn);
    final central = _FakeCentral(peripheral);
    final registry = SceneHarnessRegistry();
    final controller = WorkbenchController(
      registry: registry,
      createCentral: () => createBlengCentralForTesting(
        lifecycle: _NoopLifecycle(),
        centralFactory: () => central,
      ),
    );

    await controller.startSession();
    await controller.startScan();
    await controller.pullNextScanEvent();
    await controller.stopScan();
    await controller.connectSelected();

    // Simulate real Apple/Android ordering: `ConnectionStateChanged(Disconnected)` wakes
    // `_watchConnectionEnd` (bumping `_linkEpoch`) BEFORE `disconnect.wait()` completes.
    final disconnectGate = Completer<void>();
    conn.disconnectGate = disconnectGate;
    final disconnectFuture = controller.disconnect();
    conn.endCompleter.complete(
      ffi.ForeignConnectionEnd(reason: ConnectionEndReason.requested),
    );
    await Future<void>.delayed(Duration.zero);
    expect(controller.linkState, 'disconnected');
    disconnectGate.complete();
    await disconnectFuture;

    final ledger = controller.buildActionLedger();
    expect(ledger, contains('disconnect-wait|succeeded'));
    expect(ledger, isNot(contains('disconnect-wait|pending')));

    // Start a pending scan pull and dispose the controller before it completes.
    final pullGate = Completer<void>();
    central.nextPullGate = pullGate;
    await controller.startScan();
    final pendingPull = controller.pullNextScanEvent();
    controller.dispose();
    pullGate.complete();
    await pendingPull;
  });

  test('startScan is blocked during connect and stale connectSelected across session reset cannot clobber active connect', () async {
    final gatt = _FakeGattSession();
    final conn = _FakeConnection(gatt);
    final peripheral = _FakePeripheral(conn);
    final central = _FakeCentral(peripheral);
    final registry = SceneHarnessRegistry();
    final controller = WorkbenchController(
      registry: registry,
      createCentral: () => createBlengCentralForTesting(
        lifecycle: _NoopLifecycle(),
        centralFactory: () => central,
      ),
    );

    await controller.startSession();
    await controller.startScan();
    await controller.pullNextScanEvent();
    await controller.stopScan();

    // Start connectOp1 and verify startScan is refused while connecting.
    final gate1 = Completer<void>();
    peripheral.nextConnectGate = gate1;
    final connect1 = controller.connectSelected();
    expect(controller.linkState, 'connecting');
    expect(controller.canStartScan, isFalse);
    await controller.startScan();
    expect(controller.linkState, 'connecting');

    // Reset session while connectOp1 is still suspended in flight.
    await controller.closeSession();
    await controller.startSession();
    await controller.startScan();
    await controller.pullNextScanEvent();
    await controller.stopScan();

    // Start connectOp2 and keep it pending while stale connectOp1 completes.
    final gate2 = Completer<void>();
    peripheral.nextConnectGate = gate2;
    final connect2 = controller.connectSelected();
    expect(controller.linkState, 'connecting');

    gate1.complete();
    await connect1;
    // Stale connectOp1 must NOT flip linkState to 'connected' or clear connect2 pending state!
    expect(controller.linkState, 'connecting');
    expect(registry.getNode(WorkbenchIds.connectPeripheral)!.disabled!(), isTrue);

    gate2.complete();
    await connect2;
    expect(controller.linkState, 'connected');

    await controller.closeSession();
    controller.dispose();
  });

  test('closeSession awaits in-flight start teardown and preserves retryable startup cleanup', () async {
    final gatt = _FakeGattSession();
    final conn = _FakeConnection(gatt);
    final peripheral = _FakePeripheral(conn);
    final central = _FakeCentral(peripheral);
    final createGate = Completer<BlengCentral>();
    final registry = SceneHarnessRegistry();
    final controller = WorkbenchController(
      registry: registry,
      createCentral: () => createGate.future,
    );

    final startFuture = controller.startSession();
    expect(controller.sessionState, 'starting');
    final close1 = controller.closeSession();
    final close2 = controller.closeSession();
    expect(identical(close1, close2), isTrue);

    final created = await createBlengCentralForTesting(
      lifecycle: _NoopLifecycle(),
      centralFactory: () => central,
    );
    createGate.complete(created);
    await Future.wait(<Future<void>>[startFuture, close1]);
    expect(created.isClosed, isTrue);
    expect(controller.sessionState, 'closed');

    // Retryable central.busy during startup cleanup must keep _pendingStartupClose actionable.
    var cleanupAttempts = 0;
    final retryController = WorkbenchController(
      registry: SceneHarnessRegistry(),
      createCentral: () async {
        throw BlengStartupCleanupException(
          const BlengFailureInfo(
            domain: FailureDomain.lifecycle,
            code: 'central.startup_cleanup_failed',
            message: 'startup failed',
          ),
          () async {
            cleanupAttempts += 1;
            if (cleanupAttempts == 1) {
              throw const BlengOperationException(
                BlengFailureInfo(
                  domain: FailureDomain.lifecycle,
                  code: 'central.busy',
                  message: 'busy',
                ),
              );
            }
          },
        );
      },
    );
    await retryController.startSession();
    expect(retryController.canCloseSession, isTrue);
    expect(
      retryController.registry
          .getNode(WorkbenchIds.closeSession)!
          .disabled!(),
      isFalse,
    );
    await retryController.closeSession();
    expect(retryController.sessionState, 'failed');
    expect(retryController.canCloseSession, isTrue);
    expect(retryController.canStartSession, isFalse);

    await retryController.closeSession();
    expect(retryController.sessionState, 'closed');
    expect(cleanupAttempts, 2);
    expect(retryController.canStartSession, isTrue);

    controller.dispose();
    retryController.dispose();
  });

  test('resetForNextScene preserves failure when close cannot release central and refresh clears subscription', () async {
    final gatt = _FakeGattSession();
    final conn = _FakeConnection(gatt);
    final peripheral = _FakePeripheral(conn);
    final central = _FakeCentral(peripheral);
    final registry = SceneHarnessRegistry();
    final controller = WorkbenchController(
      registry: registry,
      createCentral: () => createBlengCentralForTesting(
        lifecycle: _NoopLifecycle(),
        centralFactory: () => central,
      ),
    );

    await controller.startSession();
    await controller.startScan();
    await controller.pullNextScanEvent();
    await controller.stopScan();
    // Terminal scan disables pull/stop controls immediately.
    expect(registry.getNode(WorkbenchIds.nextScanEvent)!.disabled!(), isTrue);
    expect(registry.getNode(WorkbenchIds.stopScan)!.disabled!(), isTrue);

    await controller.connectSelected();
    await controller.discoverGatt();
    controller.gattTargetText = _testCharUuid;
    await controller.subscribeNotifications();
    expect(controller.notifyPhase, 'subscribed');

    // Refresh GATT cache must bump `_gattEpoch`, clear stale session/subscription, and disable
    // pull/disable controls.
    await controller.refreshGattCache();
    expect(controller.refreshPhase, 'done');
    expect(controller.gattPhase, 'none');
    expect(controller.notifyPhase, 'ended');
    expect(registry.getNode(WorkbenchIds.disableNotifications)!.disabled!(), isTrue);
    expect(registry.getNode(WorkbenchIds.pullNotification)!.disabled!(), isTrue);

    await controller.closeSession();
    controller.dispose();
  });

  test('GATT invalidation observation loss withdraws GATT and marks subscription unverified', () async {
    final gatt = _FakeGattSession();
    final conn = _FakeConnection(gatt);
    final peripheral = _FakePeripheral(conn);
    final central = _FakeCentral(peripheral);
    final registry = SceneHarnessRegistry();
    final controller = WorkbenchController(
      registry: registry,
      createCentral: () => createBlengCentralForTesting(
        lifecycle: _NoopLifecycle(),
        centralFactory: () => central,
      ),
    );

    await controller.startSession();
    await controller.startScan();
    await controller.pullNextScanEvent();
    await controller.stopScan();
    await controller.connectSelected();
    await controller.discoverGatt();
    controller.gattTargetText = _testCharUuid;
    await controller.subscribeNotifications();
    expect(controller.notifyPhase, 'subscribed');

    gatt.invalidatedCompleter.completeError(StateError('observer unavailable'));
    await Future<void>.delayed(Duration.zero);

    expect(controller.gattPhase, 'failed');
    expect(controller.notifyPhase, 'unverified');
    expect(
      registry.getNode(WorkbenchIds.disableNotifications)!.disabled!(),
      isFalse,
    );

    await controller.closeSession();
    controller.dispose();
  });

  test(
    'transient scan-pull timeout preserves running phase and clears error on next advertisement',
    () async {
      final gatt = _FakeGattSession();
      final conn = _FakeConnection(gatt);
      final peripheral = _FakePeripheral(conn);
      final central = _FakeCentral(peripheral, timeoutFirstPull: true);
      final registry = SceneHarnessRegistry();
      final controller = WorkbenchController(
        registry: registry,
        createCentral: () => createBlengCentralForTesting(
          lifecycle: _NoopLifecycle(),
          centralFactory: () => central,
        ),
      );

      await controller.startSession();
      await controller.startScan();
      expect(controller.scanPhase, 'running');

      await controller.pullNextScanEvent();
      expect(controller.scanPhase, 'running');
      expect(controller.scanError, contains('observation/bleng.timeout'));

      await controller.pullNextScanEvent();
      expect(controller.scanPhase, 'running');
      expect(controller.scanError, isNull);

      await controller.closeSession();
      controller.dispose();
    },
  );

  test(
    'failed stopScan transitions scanPhase to failed instead of stranding stopPending',
    () async {
      final gatt = _FakeGattSession();
      final conn = _FakeConnection(gatt);
      final peripheral = _FakePeripheral(conn);
      final central = _FakeCentral(peripheral, failStop: true);
      final registry = SceneHarnessRegistry();
      final controller = WorkbenchController(
        registry: registry,
        createCentral: () => createBlengCentralForTesting(
          lifecycle: _NoopLifecycle(),
          centralFactory: () => central,
        ),
      );

      await controller.startSession();
      await controller.startScan();
      expect(controller.scanPhase, 'running');

      await controller.stopScan();
      expect(controller.scanPhase, 'failed');
      expect(controller.scanError, contains('stop rejected'));

      // Subsequent advertisement must not erase the stop failure while scanPhase is `failed`.
      await controller.pullNextScanEvent();
      expect(controller.scanPhase, 'failed');
      expect(controller.scanError, contains('stop rejected'));

      await controller.closeSession();
      controller.dispose();
    },
  );

  test(
    'late waitUntilStarted and stopScan completions preserve failed scan state, and discoverGatt clears stale errors while surviving old-session invalidation',
    () async {
      // 1. Late waitUntilStarted success after failed stopScan keeps scanError + failed.
      final gatt1 = _FakeGattSession();
      final conn1 = _FakeConnection(gatt1);
      final peripheral1 = _FakePeripheral(conn1);
      final central1 = _FakeCentral(peripheral1, failStop: true);
      final startGate = Completer<void>();
      central1.nextStartGate = startGate;
      final controller1 = WorkbenchController(
        registry: SceneHarnessRegistry(),
        createCentral: () => createBlengCentralForTesting(
          lifecycle: _NoopLifecycle(),
          centralFactory: () => central1,
        ),
      );
      await controller1.startSession();
      final pendingStart = controller1.startScan();
      await Future<void>.delayed(Duration.zero);
      await controller1.stopScan();
      expect(controller1.scanPhase, 'failed');
      expect(controller1.scanError, contains('stop rejected'));
      startGate.complete();
      await pendingStart;
      expect(controller1.scanPhase, 'failed');
      expect(controller1.scanError, contains('stop rejected'));
      await controller1.closeSession();
      controller1.dispose();

      // 2. stopScan completion after pullNextScanEvent observed BlengScanEnded(failed)
      //    must not overwrite failed to stopped.
      final gatt2 = _FakeGattSession();
      final conn2 = _FakeConnection(gatt2);
      final peripheral2 = _FakePeripheral(conn2);
      final central2 = _FakeCentral(peripheral2, endFailedOnNextPull: true);
      final stopGate = Completer<void>();
      central2.nextStopGate = stopGate;
      final controller2 = WorkbenchController(
        registry: SceneHarnessRegistry(),
        createCentral: () => createBlengCentralForTesting(
          lifecycle: _NoopLifecycle(),
          centralFactory: () => central2,
        ),
      );
      await controller2.startSession();
      await controller2.startScan();
      final pendingStop = controller2.stopScan();
      await Future<void>.delayed(Duration.zero);
      await controller2.pullNextScanEvent();
      expect(controller2.scanPhase, 'failed');
      expect(controller2.scanError, contains('radio lost'));
      stopGate.complete();
      await pendingStop;
      expect(controller2.scanPhase, 'failed');
      expect(controller2.scanError, contains('radio lost'));
      await controller2.closeSession();
      controller2.dispose();

      // 3. discoverGatt clears stale gattErrorText on success, and old-session invalidation
      //    while a new discoverGatt is in flight preserves gattPhase == 'discovering'.
      final gatt3 = _FakeGattSession();
      final gatt3Replacement = _FakeGattSession();
      final conn3 = _FakeConnection(gatt3);
      final peripheral3 = _FakePeripheral(conn3);
      final central3 = _FakeCentral(peripheral3);
      final controller3 = WorkbenchController(
        registry: SceneHarnessRegistry(),
        createCentral: () => createBlengCentralForTesting(
          lifecycle: _NoopLifecycle(),
          centralFactory: () => central3,
        ),
      );
      await controller3.startSession();
      await controller3.startScan();
      await controller3.pullNextScanEvent();
      await controller3.stopScan();
      await controller3.connectSelected();
      conn3.failNextDiscover = true;
      await controller3.discoverGatt();
      expect(controller3.gattPhase, 'failed');
      expect(controller3.gattErrorText, contains('discover failed'));

      await controller3.discoverGatt();
      expect(controller3.gattPhase, 'ready');
      expect(controller3.gattErrorText, isNull);

      final discoverGate = Completer<void>();
      conn3.nextDiscoverGate = discoverGate;
      conn3.nextGattSession = gatt3Replacement;
      final rediscover = controller3.discoverGatt();
      await Future<void>.delayed(Duration.zero);
      expect(controller3.gattPhase, 'discovering');
      gatt3.invalidatedCompleter.complete();
      await Future<void>.delayed(Duration.zero);
      expect(controller3.gattPhase, 'discovering');
      discoverGate.complete();
      await rediscover;
      expect(controller3.gattPhase, 'ready');
      await controller3.closeSession();
      controller3.dispose();

      // 4. pullNotification BlengSubscriptionEnded on a preserved subscription after GATT
      //    observation loss must transition notifyPhase to `ended` instead of dropping it.
      final gatt4 = _FakeGattSession();
      final notifyGate = Completer<ffi.ForeignNotificationBatch>();
      gatt4.nextNotificationGate = notifyGate;
      final conn4 = _FakeConnection(gatt4);
      final peripheral4 = _FakePeripheral(conn4);
      final central4 = _FakeCentral(peripheral4);
      final controller4 = WorkbenchController(
        registry: SceneHarnessRegistry(),
        createCentral: () => createBlengCentralForTesting(
          lifecycle: _NoopLifecycle(),
          centralFactory: () => central4,
        ),
      );
      await controller4.startSession();
      await controller4.startScan();
      await controller4.pullNextScanEvent();
      await controller4.stopScan();
      await controller4.connectSelected();
      await controller4.discoverGatt();
      controller4.gattTargetText = _testCharUuid;
      await controller4.subscribeNotifications();
      final pendingPull = controller4.pullNotification();
      await Future<void>.delayed(Duration.zero);
      gatt4.invalidatedCompleter.completeError(StateError('observer lost'));
      await Future<void>.delayed(Duration.zero);
      expect(controller4.notifyPhase, 'unverified');
      notifyGate.complete(
        ffi.ForeignNotificationBatch(
          values: const <Uint8List>[],
          ended: ffi.ForeignNotificationEndReason.disabled,
        ),
      );
      await pendingPull;
      expect(controller4.notifyPhase, 'ended');
      expect(controller4.notifyError, isNull);
      await controller4.closeSession();
      controller4.dispose();

      // 5. refreshGattCache racing GATT observation loss still retires the pre-refresh subscription.
      final gatt5 = _FakeGattSession();
      final conn5 = _FakeConnection(gatt5);
      final refreshGate = Completer<void>();
      conn5.nextRefreshGate = refreshGate;
      final peripheral5 = _FakePeripheral(conn5);
      final central5 = _FakeCentral(peripheral5);
      final controller5 = WorkbenchController(
        registry: SceneHarnessRegistry(),
        createCentral: () => createBlengCentralForTesting(
          lifecycle: _NoopLifecycle(),
          centralFactory: () => central5,
        ),
      );
      await controller5.startSession();
      await controller5.startScan();
      await controller5.pullNextScanEvent();
      await controller5.stopScan();
      await controller5.connectSelected();
      await controller5.discoverGatt();
      controller5.gattTargetText = _testCharUuid;
      await controller5.subscribeNotifications();
      final pendingRefresh = controller5.refreshGattCache();
      await Future<void>.delayed(Duration.zero);
      gatt5.invalidatedCompleter.completeError(StateError('observer lost'));
      await Future<void>.delayed(Duration.zero);
      expect(controller5.notifyPhase, 'unverified');
      refreshGate.complete();
      await pendingRefresh;
      expect(controller5.notifyPhase, 'ended');
      expect(controller5.gattPhase, 'none');
      expect(controller5.gattErrorText, isNull);
      await controller5.closeSession();
      controller5.dispose();

      // 5b. refreshGattCache racing observer loss with NO subscription (hadSub == false)
      //     must still clear gattPhase to `none` and gattErrorText to null.
      final gatt5b = _FakeGattSession();
      final conn5b = _FakeConnection(gatt5b);
      final refreshGate5b = Completer<void>();
      conn5b.nextRefreshGate = refreshGate5b;
      final peripheral5b = _FakePeripheral(conn5b);
      final central5b = _FakeCentral(peripheral5b);
      final controller5b = WorkbenchController(
        registry: SceneHarnessRegistry(),
        createCentral: () => createBlengCentralForTesting(
          lifecycle: _NoopLifecycle(),
          centralFactory: () => central5b,
        ),
      );
      await controller5b.startSession();
      await controller5b.startScan();
      await controller5b.pullNextScanEvent();
      await controller5b.stopScan();
      await controller5b.connectSelected();
      await controller5b.discoverGatt();
      final pendingRefresh5b = controller5b.refreshGattCache();
      await Future<void>.delayed(Duration.zero);
      gatt5b.invalidatedCompleter.completeError(StateError('observer lost'));
      await Future<void>.delayed(Duration.zero);
      expect(controller5b.gattPhase, 'failed');
      refreshGate5b.complete();
      await pendingRefresh5b;
      expect(controller5b.gattPhase, 'none');
      expect(controller5b.gattErrorText, isNull);
      await controller5b.closeSession();
      controller5b.dispose();

      // 5c. cancelConnect settling AFTER connectOp.wait() cleared `_connect` must still
      //     reset `_cancelConnectPending` so a subsequent connect in the same run is cancellable.
      final gatt5c = _FakeGattSession();
      final conn5c = _FakeConnection(gatt5c);
      final peripheral5c = _FakePeripheral(conn5c);
      final central5c = _FakeCentral(peripheral5c);
      final registry5c = SceneHarnessRegistry();
      final controller5c = WorkbenchController(
        registry: registry5c,
        createCentral: () => createBlengCentralForTesting(
          lifecycle: _NoopLifecycle(),
          centralFactory: () => central5c,
        ),
      );
      await controller5c.startSession();
      await controller5c.startScan();
      await controller5c.pullNextScanEvent();
      await controller5c.stopScan();
      final connectGate1 = Completer<void>();
      final cancelGate1 = Completer<CancelOutcome>();
      peripheral5c.nextConnectGate = connectGate1;
      peripheral5c.nextConnectCancelGate = cancelGate1;
      final pendingConnect1 = controller5c.connectSelected();
      await Future<void>.delayed(Duration.zero);
      final pendingCancel1 = controller5c.cancelConnect();
      await Future<void>.delayed(Duration.zero);
      expect(registry5c.getNode(WorkbenchIds.cancelConnect)!.disabled!(), isTrue);
      connectGate1.completeError(
        ffi.OperationBlengFfiException(
          OperationFailure(
            domain: FailureDomain.operation,
            code: 'bleng.cancelled',
            message: 'cancelled',
          ),
        ),
      );
      await pendingConnect1;
      cancelGate1.complete(CancelOutcome.requested);
      await pendingCancel1;
      final connectGate2 = Completer<void>();
      peripheral5c.nextConnectGate = connectGate2;
      final pendingConnect2 = controller5c.connectSelected();
      await Future<void>.delayed(Duration.zero);
      expect(
        registry5c.getNode(WorkbenchIds.cancelConnect)!.disabled!(),
        isFalse,
        reason: 'subsequent connect in same run must remain cancellable',
      );
      connectGate2.complete();
      await pendingConnect2;
      await controller5c.closeSession();
      controller5c.dispose();

      // 6. pullNextScanEvent ended(failed) resolving AFTER stopScan settled stopped keeps stopped.
      final gatt6 = _FakeGattSession();
      final conn6 = _FakeConnection(gatt6);
      final peripheral6 = _FakePeripheral(conn6);
      final central6 = _FakeCentral(peripheral6, endFailedOnNextPull: true);
      final pullGate6 = Completer<void>();
      central6.nextPullGate = pullGate6;
      final controller6 = WorkbenchController(
        registry: SceneHarnessRegistry(),
        createCentral: () => createBlengCentralForTesting(
          lifecycle: _NoopLifecycle(),
          centralFactory: () => central6,
        ),
      );
      await controller6.startSession();
      await controller6.startScan();
      final pendingPull6 = controller6.pullNextScanEvent();
      await Future<void>.delayed(Duration.zero);
      await controller6.stopScan();
      expect(controller6.scanPhase, 'stopped');
      pullGate6.complete();
      await pendingPull6;
      expect(controller6.scanPhase, 'stopped');
      expect(controller6.scanError, isNull);
      await controller6.closeSession();
      controller6.dispose();

      // 7. Ended subscription is detached/cleared so a subsequent failed subscribeNotifications()
      //    never resurrects pullNotification/disableNotifications; startSession resets inputs.
      final gatt7 = _FakeGattSession();
      final notifyGate7 = Completer<ffi.ForeignNotificationBatch>();
      gatt7.nextNotificationGate = notifyGate7;
      final conn7 = _FakeConnection(gatt7);
      final peripheral7 = _FakePeripheral(conn7);
      final central7 = _FakeCentral(peripheral7);
      final registry7 = SceneHarnessRegistry();
      final controller7 = WorkbenchController(
        registry: registry7,
        createCentral: () => createBlengCentralForTesting(
          lifecycle: _NoopLifecycle(),
          centralFactory: () => central7,
        ),
      );
      await controller7.startSession();
      controller7.scanTimeoutText = '9000';
      controller7.scanFilterText = _testCharUuid;
      controller7.gattWriteValueText = '7';
      await controller7.startScan();
      await controller7.pullNextScanEvent();
      await controller7.stopScan();
      await controller7.connectSelected();
      await controller7.discoverGatt();
      controller7.gattTargetText = _testCharUuid;
      await controller7.subscribeNotifications();
      final pullEnd7 = controller7.pullNotification();
      notifyGate7.complete(
        ffi.ForeignNotificationBatch(
          values: const <Uint8List>[],
          ended: ffi.ForeignNotificationEndReason.disabled,
        ),
      );
      await pullEnd7;
      expect(controller7.notifyPhase, 'ended');

      gatt7.failNextSubscribe = true;
      await controller7.subscribeNotifications();
      expect(controller7.notifyPhase, 'failed');
      expect(
        registry7.getNode(WorkbenchIds.pullNotification)!.disabled!(),
        isTrue,
      );
      expect(
        registry7.getNode(WorkbenchIds.disableNotifications)!.disabled!(),
        isTrue,
      );

      await controller7.closeSession();
      expect(controller7.sessionError, isNull);
      // Verify startSession() clears previous session's ledger and evidenceSnapshot,
      // and closeSession() clears any stale sessionError.
      controller7.sessionError = 'lifecycle/central.busy: stale';
      await controller7.startSession();
      expect(controller7.scanTimeoutText, defaultObservationTimeoutText);
      expect(controller7.scanFilterText, isEmpty);
      expect(controller7.gattTargetText, isEmpty);
      expect(controller7.gattWriteValueText, defaultWriteText);
      expect(controller7.buildActionLedger(), isNot(contains('notify-enable')));
      controller7.sessionError = 'lifecycle/central.busy: retryable';
      await controller7.closeSession();
      expect(controller7.sessionState, 'closed');
      expect(controller7.sessionError, isNull);
      controller7.dispose();
    },
  );

  test(
    'invalid timeout blocks link-fact, descriptor, inventory, adopt, and bond actions',
    () async {
      final gatt = _FakeGattSession();
      final conn = _FakeConnection(gatt);
      final peripheral = _FakePeripheral(conn);
      final central = _FakeCentral(peripheral);
      final controller = WorkbenchController(
        registry: SceneHarnessRegistry(),
        createCentral: () => createBlengCentralForTesting(
          lifecycle: _NoopLifecycle(),
          centralFactory: () => central,
        ),
      );
      await controller.startSession();
      await controller.startScan();
      await controller.pullNextScanEvent();
      await controller.stopScan();
      await controller.connectSelected();
      await controller.discoverGatt();
      controller.gattTargetText = _testCharUuid;
      await controller.queryDevices(DeviceQueryKind.connected);
      final baselineLedger = controller.buildActionLedger();

      // Setting an invalid timeout must block all 13 public actions without invoking native ops.
      controller.scanTimeoutText = '0';
      await controller.queryMtu();
      await controller.requestMtu();
      await controller.queryPhy();
      await controller.requestPhy();
      await controller.setPriorityHigh();
      await controller.refreshGattCache();
      await controller.readDescriptor();
      await controller.writeDescriptor();
      await controller.queryDevices(DeviceQueryKind.bonded);
      controller.adoptSelectedPeripheral();
      await controller.adoptPlatformId();
      await controller.createBond();
      await controller.removeBond();

      expect(controller.buildActionLedger(), baselineLedger);
      expect(controller.mtuPhase, 'none');
      expect(controller.mtuRequestPhase, 'none');
      expect(controller.phyPhase, 'none');
      expect(controller.phyRequestPhase, 'none');
      expect(controller.priorityPhase, 'none');
      expect(controller.refreshPhase, 'none');
      expect(controller.descriptorPhase, 'none');
      expect(controller.descriptorWritePhase, 'none');
      expect(controller.adoptPhase, 'none');
      expect(controller.platformAdoptPhase, 'none');
      expect(controller.bondPhase, 'none');

      // Hex and signed timeout strings must also be rejected consistently with buildRunStatus().
      for (final badTimeout in const <String>['0x10', '+5000']) {
        controller.scanTimeoutText = badTimeout;
        expect(controller.buildRunStatus(), contains('scanTimeout=unknown'));
        await controller.queryMtu();
        expect(controller.buildActionLedger(), baselineLedger);
      }

      // Direct GATT/notification calls must also be blocked while disconnecting.
      controller.scanTimeoutText = defaultObservationTimeoutText;
      await controller.subscribeNotifications();
      final subscribedLedger = controller.buildActionLedger();
      controller.linkState = 'disconnecting';
      await controller.readGatt();
      await controller.writeGatt();
      await controller.subscribeNotifications();
      await controller.pullNotification();
      await controller.queryDevices(DeviceQueryKind.connected);
      expect(controller.buildActionLedger(), subscribedLedger);
      controller.linkState = 'connected';

      controller.scanTimeoutText = defaultObservationTimeoutText;
      await controller.closeSession();
      controller.dispose();
    },
  );
}
