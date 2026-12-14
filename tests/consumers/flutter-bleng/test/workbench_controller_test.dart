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
  @override
  Future<NotificationMode> wait({required int timeoutMs}) async =>
      NotificationMode.notification;
  @override
  void detach() {}
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeGattSession implements ffi.CentralGattSession {
  final List<(int, Uint8List)> descriptorWrites = <(int, Uint8List)>[];
  Uint8List cudValue = utf8.encode('Events');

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
  }) =>
      _FakeNotifications();

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeGattDiscovery implements ffi.CentralGattDiscovery {
  _FakeGattDiscovery(this.session);
  final _FakeGattSession session;

  @override
  Future<ffi.CentralGattSession> wait({required int timeoutMs}) async =>
      session;
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeDisconnect implements ffi.CentralDisconnect {
  @override
  Future<void> wait({required int timeoutMs}) async {}
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeConnection implements ffi.CentralConnection {
  _FakeConnection(this.gattSession);
  final _FakeGattSession gattSession;
  final Completer<ffi.ForeignConnectionEnd> endCompleter =
      Completer<ffi.ForeignConnectionEnd>();

  @override
  Future<ffi.ForeignConnectionEnd> awaitEnd({required int timeoutMs}) =>
      endCompleter.future;

  @override
  ffi.CentralGattDiscovery beginDiscoverGatt() =>
      _FakeGattDiscovery(gattSession);

  @override
  ffi.CentralDisconnect beginDisconnect() => _FakeDisconnect();

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeConnect implements ffi.CentralConnect {
  _FakeConnect(this.connection);
  final _FakeConnection connection;

  @override
  Future<ffi.CentralConnection> wait({required int timeoutMs}) async =>
      connection;
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakePeripheral implements ffi.CentralPeripheral {
  _FakePeripheral(this.connection);
  final _FakeConnection connection;

  @override
  String key() => 'peer-1';
  @override
  String? localName() => _peerName;
  @override
  ffi.CentralConnect beginConnect({required bool autoConnect}) =>
      _FakeConnect(connection);
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeScanStop implements ffi.CentralScanStop {
  @override
  Future<void> wait({required int timeoutMs}) async {}
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeScan implements ffi.CentralScan {
  _FakeScan(this.peripheral, {this.pullGate});
  final _FakePeripheral peripheral;
  final Completer<void>? pullGate;

  @override
  Future<void> waitStarted({required int timeoutMs}) async {}

  @override
  Future<ffi.ForeignScanBatch> nextObservations({
    required int maxItems,
    required int timeoutMs,
  }) async {
    if (pullGate != null) {
      await pullGate!.future;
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
  ffi.CentralScanStop beginStop() => _FakeScanStop();

  @override
  void detach() {}

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeCentral implements ffi.CentralInterface {
  _FakeCentral(this.peripheral);
  final _FakePeripheral peripheral;
  Completer<void>? nextPullGate;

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
  ffi.CentralScan beginScan({required ScanOptions options}) =>
      _FakeScan(peripheral, pullGate: nextPullGate);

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

    // 2. Starting a new scan (recovery cycle) resets previous scanLatestText/scanTotal.
    central.nextPullGate = null;
    await controller.startScan();
    expect(controller.scanTotal, 0);
    expect(registry.getNode(WorkbenchIds.scanLatest), isNull);
    await controller.pullNextScanEvent();
    await controller.stopScan();

    // 3. Connect, discover, subscribe, read/write CCCD (hex) and CUD 0x2901 (UTF-8).
    await controller.connectSelected();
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
}
