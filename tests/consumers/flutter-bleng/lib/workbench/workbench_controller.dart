import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:flutter_bleng/flutter_bleng.dart';

import '../scene/action_ledger.dart';
import '../scene/ids.dart';
import '../scene/run_status.dart';
import '../scene/scan_filter.dart';
import '../scene/scene_harness_registry.dart';

class _OutstandingRead {
  _OutstandingRead(this.capability);

  final BlengOperation<Uint8List> capability;
  bool cancelRequested = false;
}

/// Full BLEngine workbench controller driving `flutter_bleng` and projecting the
/// exact 38-key `run-status`, `action-ledger`, and dynamic observation nodes
/// expected by all 18 managed RF scenes in `tools/rf/plans.py`.
class WorkbenchController extends ChangeNotifier {
  WorkbenchController({
    required this.registry,
    Future<BlengCentral> Function()? createCentral,
  }) : _createCentral = createCentral ?? (() => createBlengCentral()) {
    registry.setResetHandler(resetForNextScene);
    _registerStaticNodes();
    _syncDynamicNodes();
  }

  final SceneHarnessRegistry registry;
  final Future<BlengCentral> Function() _createCentral;

  static const Map<String, String> _pageNames = <String, String>{
    'tests': 'Tests',
    'current': 'Current run',
    'probe': 'Probe',
    'evidence': 'Evidence',
  };

  // Session state
  String sessionState = 'idle';
  String page = 'Tests';
  String? sessionError;
  AdapterSnapshot? adapterSnapshot;
  BlengCentral? _central;

  // Inputs
  String scanTimeoutText = defaultObservationTimeoutText;
  String scanFilterText = '';
  String gattTargetText = '';
  String gattWriteValueText = defaultWriteText;
  String descriptorTargetText = cccdUuid;

  // Scan state
  BlengScan? _scan;
  BlengOperation<void>? _scanStop;
  bool _scanPullPending = false;
  String scanPhase = runStatusNone;
  int scanTotal = 0;
  String? scanError;
  String? scanEnded;
  BlengScanAdvertisement? latestAd;
  String? scanLatestText;
  BlengPeripheral? _selectedPeripheral;

  // Connection state
  BlengOperation<BlengConnection>? _connect;
  BlengConnection? _connection;
  String linkState = runStatusNone;
  String linkEnd = runStatusNone;
  String autoPhase = runStatusNone;
  bool _autoPending = false;

  // GATT & link-facts state
  BlengGattSession? _gattSession;
  String gattPhase = runStatusNone;
  String gattReadPhase = runStatusNone;
  final List<_OutstandingRead> _reads = <_OutstandingRead>[];
  int gattReadTotal = 0;
  String? gattResultText;
  String? gattErrorText;
  String? gattCancelText;
  bool _gattPending = false;
  bool _cancelReadPending = false;

  String mtuPhase = runStatusNone;
  String? mtuValue;
  int mtuQueryTotal = 0;
  String mtuRequestPhase = runStatusNone;
  String phyPhase = runStatusNone;
  String? phyValue;
  int phyQueryTotal = 0;
  String phyRequestPhase = runStatusNone;
  String priorityPhase = runStatusNone;
  String refreshPhase = runStatusNone;
  String? rssiText;
  String? rssiError;

  // Descriptor state
  String descriptorPhase = runStatusNone;
  String? descriptorValue;
  String descriptorWritePhase = runStatusNone;
  int descriptorReadTotal = 0;

  // Notification state
  BlengSubscription? _subscription;
  bool _notifyPending = false;
  String notifyPhase = runStatusNone;
  String? notifyMode;
  int notifyTotal = 0;
  String? notifyLatestText;
  String? notifyError;
  bool _unverifiedNotification = false;

  // Inventory / adoption / bond state
  String devicesPhase = runStatusNone;
  int? devicesCount;
  bool? devicesPeer;
  String? devicesKind;
  List<String> _deviceKeys = const <String>[];
  Map<String, String> _devicePlatformIds = const <String, String>{};
  String adoptPhase = runStatusNone;
  String platformAdoptPhase = runStatusNone;
  bool? platformAdoptMatches;
  String bondPhase = runStatusNone;

  // Action ledger
  int _ledgerSeq = 0;
  int _ledgerOmitted = 0;
  final List<ActionLedgerEntry> _ledger = <ActionLedgerEntry>[];

  void _emit() {
    _syncDynamicNodes();
    notifyListeners();
  }

  int _beginAction(String action) {
    _ledgerSeq += 1;
    _ledger.add(
      ActionLedgerEntry(
        sequence: _ledgerSeq,
        action: action,
        result: 'pending',
      ),
    );
    if (_ledger.length > evidenceLimit) {
      _ledger.removeAt(0);
      _ledgerOmitted += 1;
    }
    _emit();
    return _ledgerSeq;
  }

  void _settleAction(int sequence, String result, [String? error]) {
    for (var i = _ledger.length - 1; i >= 0; i--) {
      if (_ledger[i].sequence == sequence) {
        _ledger[i] = ActionLedgerEntry(
          sequence: sequence,
          action: _ledger[i].action,
          result: result,
          error: error,
        );
        break;
      }
    }
    _emit();
  }

  Duration _parsedTimeout() =>
      Duration(milliseconds: int.tryParse(scanTimeoutText.trim()) ?? 5000);

  List<BlengGattCharacteristic> _allCharacteristics() {
    final session = _gattSession;
    if (session == null) return const <BlengGattCharacteristic>[];
    final out = <BlengGattCharacteristic>[];
    for (final service in session.services) {
      out.addAll(service.characteristics);
    }
    return out;
  }

  ({String status, BlengGattCharacteristic? entry}) _resolveGattTarget() {
    final target = gattTargetText.trim().toLowerCase();
    if (target.isEmpty) {
      return (status: runStatusNone, entry: null);
    }
    if (!canonicalUuidPattern.hasMatch(target)) {
      return (status: 'invalid', entry: null);
    }
    final matches = _allCharacteristics()
        .where((c) => c.uuid.toLowerCase() == target)
        .toList();
    if (matches.isEmpty) {
      return (status: runStatusNone, entry: null);
    }
    if (matches.length > 1) {
      return (status: 'ambiguous', entry: null);
    }
    return (status: 'one', entry: matches.first);
  }

  BlengGattDescriptor? _matchedDescriptor() {
    final entry = _resolveGattTarget().entry;
    if (entry == null) return null;
    final target = descriptorTargetText.trim().toLowerCase();
    if (target.isEmpty) return null;
    for (final desc in entry.descriptors) {
      if (desc.uuid.toLowerCase() == target) {
        return desc;
      }
    }
    return null;
  }

  String _gattPropsSummary(BlengGattCharacteristic? ch) {
    if (ch == null) return runStatusNone;
    final p = ch.properties;
    final parts = <String>[
      if (p.readable) 'read',
      if (p.writableWithResponse) 'write',
      if (p.writableWithoutResponse) 'writeNoResponse',
      if (p.notifiable) 'notify',
      if (p.indicatable) 'indicate',
    ];
    return parts.isEmpty ? runStatusNone : parts.join(',');
  }

  String _formatAdvertisementSummary(BlengScanAdvertisement ad) {
    String limited(List<String> values, int limit) {
      final shown = values
          .take(limit)
          .map((v) => v.length > 160 ? v.substring(0, 160) : v)
          .join(', ');
      final body = shown.isEmpty ? 'none' : shown;
      final extra = values.length > limit
          ? ' (+${values.length - limit} omitted)'
          : '';
      return '$body$extra';
    }

    final mfg = ad.manufacturerData;
    final manufacturers = mfg
        .take(4)
        .map(
          (item) =>
              'company=${item.companyId}: ${formatBinaryBytes(item.payload)}',
        )
        .join(', ');
    final svc = ad.serviceData;
    final serviceData = svc
        .take(4)
        .map((item) {
          final uuid = item.serviceUuid;
          final trimmed = uuid.length > 160 ? uuid.substring(0, 160) : uuid;
          return 'service=$trimmed: ${formatBinaryBytes(item.payload)}';
        })
        .join(', ');
    final nameStr = ad.localName == null
        ? 'not reported'
        : jsonEncode(
            ad.localName!.length > 160
                ? ad.localName!.substring(0, 160)
                : ad.localName!,
          );
    final rssiStr = ad.rssi?.toString() ?? 'not reported';
    final connectableStr = ad.connectable?.toString() ?? 'not reported';
    final mfgSuffix = mfg.length > 4 ? ' (more omitted)' : '';
    final svcSuffix = svc.length > 4 ? ' (more omitted)' : '';
    return 'name=$nameStr; rssi=$rssiStr; connectable=$connectableStr\n'
        'services=${limited(ad.advertisedServices, 8)}\n'
        'manufacturer=${manufacturers.isEmpty ? 'none' : manufacturers}$mfgSuffix\n'
        'service data=${serviceData.isEmpty ? 'none' : serviceData}$svcSuffix';
  }

  String buildRunStatus() {
    final filter = parseScanFilter(scanFilterText);
    final timeout = RegExp(r'^[0-9]+$').hasMatch(scanTimeoutText.trim())
        ? scanTimeoutText.trim()
        : runStatusUnknown;
    final declaredTarget = gattTargetText.trim().toLowerCase();
    final resolution = _resolveGattTarget();

    return encodeRunStatus(<String, Object>{
      'state': sessionState,
      'page': page,
      'scan': scanPhase,
      'link': linkState,
      'linkEnd': linkEnd,
      'gatt': gattPhase,
      'notify': notifyPhase,
      'scanTotal': scanTotal,
      'notifyTotal': notifyTotal,
      'notifyMode': notifyMode ??
          (notifyPhase == runStatusNone ? runStatusNone : runStatusUnknown),
      'gattRead': gattReadPhase,
      'gattReads': _reads.length,
      'scanTimeout': timeout,
      'scanFilter': filter.error != null
          ? runStatusUnknown
          : (filter.uuids.isEmpty ? runStatusNone : filter.uuids.join(',')),
      'gattTarget': declaredTarget.isEmpty ? runStatusNone : declaredTarget,
      'gattMatch': resolution.status,
      'gattProps': _gattPropsSummary(resolution.entry),
      'gattReadTotal': gattReadTotal,
      'mtu': mtuPhase,
      'mtuWrites': mtuValue ?? runStatusNone,
      'mtuQueryTotal': mtuQueryTotal,
      'mtuRequest': mtuRequestPhase,
      'phy': phyPhase,
      'phyValue': phyValue ?? runStatusNone,
      'phyQueryTotal': phyQueryTotal,
      'phyRequest': phyRequestPhase,
      'priority': priorityPhase,
      'refresh': refreshPhase,
      'descriptor': descriptorPhase,
      'descriptorValue': descriptorValue ?? runStatusNone,
      'descriptorWrite': descriptorWritePhase,
      'descriptorReadTotal': descriptorReadTotal,
      'devices': devicesPhase,
      'devicesCount': devicesCount ?? runStatusNone,
      'devicesPeer': devicesPeer == null
          ? runStatusNone
          : (devicesPeer! ? 'yes' : 'no'),
      'devicesKind': devicesKind ?? runStatusNone,
      'platformAdopt': platformAdoptPhase,
      'platformAdoptMatches': platformAdoptMatches == null
          ? runStatusNone
          : (platformAdoptMatches! ? 'yes' : 'no'),
      'adopt': adoptPhase,
      'auto': autoPhase,
      'bond': bondPhase,
      'failure': failureIdentity(
        scanError ?? notifyError ?? gattErrorText ?? sessionError ?? '',
      ),
    });
  }

  String buildActionLedger() => encodeActionLedger(_ledger, _ledgerOmitted);

  Future<void> resetForNextScene() async {
    await closeSession();
    page = 'Tests';
    sessionState = 'idle';
    sessionError = null;
    adapterSnapshot = null;
    scanTimeoutText = defaultObservationTimeoutText;
    scanFilterText = '';
    gattTargetText = '';
    gattWriteValueText = defaultWriteText;
    descriptorTargetText = cccdUuid;
    _resetRunFields();
    _ledger.clear();
    _ledgerSeq = 0;
    _ledgerOmitted = 0;
    _emit();
  }

  void _resetLinkScopedFields() {
    _gattSession = null;
    gattPhase = runStatusNone;
    gattReadPhase = runStatusNone;
    _reads.clear();
    gattReadTotal = 0;
    gattResultText = null;
    gattErrorText = null;
    gattCancelText = null;
    _gattPending = false;
    _cancelReadPending = false;
    mtuPhase = runStatusNone;
    mtuValue = null;
    mtuQueryTotal = 0;
    mtuRequestPhase = runStatusNone;
    phyPhase = runStatusNone;
    phyValue = null;
    phyQueryTotal = 0;
    phyRequestPhase = runStatusNone;
    priorityPhase = runStatusNone;
    refreshPhase = runStatusNone;
    rssiText = null;
    rssiError = null;
    descriptorPhase = runStatusNone;
    descriptorValue = null;
    descriptorWritePhase = runStatusNone;
    descriptorReadTotal = 0;
    _subscription?.detach();
    _subscription = null;
    _notifyPending = false;
    notifyPhase = runStatusNone;
    notifyMode = null;
    notifyTotal = 0;
    notifyLatestText = null;
    notifyError = null;
    _unverifiedNotification = false;
    bondPhase = runStatusNone;
  }

  void _resetRunFields() {
    _scan?.detach();
    _scan = null;
    _scanStop = null;
    _scanPullPending = false;
    scanPhase = runStatusNone;
    scanTotal = 0;
    scanError = null;
    scanEnded = null;
    latestAd = null;
    scanLatestText = null;
    _selectedPeripheral = null;
    _connect = null;
    _connection = null;
    linkState = runStatusNone;
    linkEnd = runStatusNone;
    autoPhase = runStatusNone;
    _autoPending = false;
    devicesPhase = runStatusNone;
    devicesCount = null;
    devicesPeer = null;
    devicesKind = null;
    _deviceKeys = const <String>[];
    _devicePlatformIds = const <String, String>{};
    adoptPhase = runStatusNone;
    platformAdoptPhase = runStatusNone;
    platformAdoptMatches = null;
    _resetLinkScopedFields();
  }

  void selectPage(String identifier) {
    page = _pageNames[identifier] ?? identifier;
    _emit();
  }

  Future<void> startSession() async {
    if (_central != null || sessionState == 'starting') return;
    _resetRunFields();
    descriptorTargetText = cccdUuid;
    page = 'Current run';
    sessionState = 'starting';
    sessionError = null;
    final seq = _beginAction('start');
    try {
      final central = await _createCentral();
      _central = central;
      adapterSnapshot = central.adapter;
      sessionState = 'started';
      _settleAction(seq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      sessionState = 'failed';
      sessionError = formatted;
      _settleAction(seq, 'failed', formatted);
    } catch (error) {
      sessionState = 'failed';
      sessionError = error.toString();
      _settleAction(seq, 'failed', error.toString());
    }
  }

  Future<void> closeSession() async {
    final central = _central;
    if (central == null) {
      if (sessionState == 'started') {
        sessionState = 'closed';
        _emit();
      }
      return;
    }
    sessionState = 'closing';
    final seq = _beginAction('close');
    _scan?.detach();
    _subscription?.detach();
    try {
      await central.close();
      _central = null;
      _resetRunFields();
      sessionState = 'closed';
      _settleAction(seq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      if (central.isClosed) {
        _central = null;
        _resetRunFields();
        sessionState = 'closedWithError';
      } else {
        sessionState = 'failed';
      }
      sessionError = formatted;
      _settleAction(seq, 'failed', formatted);
    }
  }

  Future<void> startScan() async {
    final central = _central;
    if (central == null) return;
    final parsed = parseScanFilter(scanFilterText);
    if (parsed.error != null) {
      scanError = parsed.error;
      final seq = _beginAction('begin-scan');
      _settleAction(seq, 'failed', parsed.error);
      return;
    }
    _resetRunFields();
    scanPhase = 'starting';
    scanError = null;
    scanEnded = null;
    final submitSeq = _beginAction('begin-scan');
    late final BlengScan scan;
    try {
      scan = central.beginScan(
        BlengScanOptions(serviceUuids: parsed.uuids),
      );
      _scan = scan;
      _settleAction(submitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      scanPhase = 'failed';
      scanError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    final waitSeq = _beginAction('scan-start-wait');
    try {
      await scan.waitUntilStarted(_parsedTimeout());
      scanPhase = 'running';
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      scanPhase = 'failed';
      scanError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  Future<void> pullNextScanEvent() async {
    final scan = _scan;
    if (scan == null || _scanPullPending) return;
    _scanPullPending = true;
    final seq = _beginAction('scan-pull');
    try {
      final next = await scan.nextEvent(_parsedTimeout());
      switch (next) {
        case BlengScanAdvertisement():
          latestAd = next;
          scanLatestText = _formatAdvertisementSummary(next);
          _selectedPeripheral = next.peripheral;
          scanTotal += 1;
          scanError = null;
          _settleAction(seq, 'succeeded');
        case BlengScanEnded(:final end):
          scanPhase = 'ended';
          scanEnded = end.reason.name;
          _settleAction(seq, 'succeeded', 'ended: ${end.reason.name}');
      }
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      scanError = formatted;
      _settleAction(seq, 'failed', formatted);
    } finally {
      _scanPullPending = false;
      _emit();
    }
  }

  Future<void> stopScan() async {
    final scan = _scan;
    if (scan == null) return;
    scanPhase = 'stopping';
    final seq = _beginAction('scan-stop');
    try {
      final stop = scan.beginStop();
      _scanStop = stop;
      await stop.wait(_parsedTimeout());
      scanPhase = 'stopped';
      scanError = null;
      _settleAction(seq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      scanPhase = 'failed';
      scanError = formatted;
      _settleAction(seq, 'failed', formatted);
    }
  }

  Future<void> cancelScanStart() async {
    final scan = _scan;
    if (scan == null) return;
    final seq = _beginAction('scan-cancel-start');
    try {
      final outcome = await scan.cancelStart();
      _settleAction(seq, 'succeeded', outcome.name);
    } on BlengOperationException catch (error) {
      _settleAction(seq, 'failed', formatFailureText(error.failure));
    }
  }

  Future<void> cancelScanStop() async {
    final stop = _scanStop;
    if (stop == null) return;
    final seq = _beginAction('scan-cancel-stop');
    try {
      final outcome = await stop.cancel();
      _settleAction(seq, 'succeeded', outcome.name);
    } on BlengOperationException catch (error) {
      _settleAction(seq, 'failed', formatFailureText(error.failure));
    }
  }

  Future<void> connectSelected({bool autoConnect = false}) async {
    final peripheral = _selectedPeripheral;
    if (peripheral == null) return;
    if (autoConnect && (_autoPending || linkState == 'connected')) return;
    if (autoConnect) _autoPending = true;
    final action = autoConnect ? 'auto-connect' : 'connect';
    final submitSeq = _beginAction(action);
    try {
      late final BlengOperation<BlengConnection> connectOp;
      try {
        connectOp = autoConnect
            ? peripheral.beginAutoConnect()
            : peripheral.beginConnect();
      } on BlengOperationException catch (error) {
        final formatted = formatFailureText(error.failure);
        scanError = formatted;
        if (autoConnect) {
          autoPhase = isNotSupportedCode(error.failure.code)
              ? 'unsupported'
              : 'failed';
          linkState = runStatusNone;
        } else {
          linkState = 'failed';
        }
        _settleAction(submitSeq, 'failed', formatted);
        return;
      }
      _connect = connectOp;
      if (autoConnect) {
        autoPhase = 'pending';
      }
      linkState = 'connecting';
      linkEnd = runStatusNone;
      scanError = null;
      _settleAction(submitSeq, 'succeeded');

      final waitSeq = _beginAction('$action-wait');
      try {
        final connection = await connectOp.wait(_parsedTimeout());
        if (identical(_connect, connectOp)) {
          _connect = null;
        }
        _connection = connection;
        _resetLinkScopedFields();
        linkState = 'connected';
        linkEnd = runStatusNone;
        scanError = null;
        if (autoConnect) {
          autoPhase = 'done';
        }
        _settleAction(waitSeq, 'succeeded');
        unawaited(_watchConnectionEnd(connection));
      } on BlengOperationException catch (error) {
        if (identical(_connect, connectOp)) {
          _connect = null;
        }
        final formatted = formatFailureText(error.failure);
        scanError = formatted;
        if (autoConnect) {
          autoPhase = isNotSupportedCode(error.failure.code)
              ? 'unsupported'
              : 'failed';
          linkState = runStatusNone;
        } else {
          linkState = runStatusNone;
        }
        _settleAction(waitSeq, 'failed', formatted);
      }
    } finally {
      if (autoConnect) {
        _autoPending = false;
        _emit();
      }
    }
  }

  void _settleLinkEnd(String by, [String? message]) {
    if (linkState == 'disconnected') return;
    final carriedSubscription =
        _subscription != null && notifyPhase != 'ended';
    _connection = null;
    _gattSession = null;
    _subscription?.detach();
    _subscription = null;
    linkState = 'disconnected';
    linkEnd = by;
    if (carriedSubscription) {
      notifyPhase = 'ended';
      notifyError = null;
      _unverifiedNotification = false;
    }
    if (message != null) {
      scanError = message;
    }
  }

  Future<void> _watchConnectionEnd(BlengConnection connection) async {
    while (identical(_connection, connection)) {
      try {
        final end = await connection.awaitEnd(const Duration(hours: 24));
        if (!identical(_connection, connection)) return;
        _settleLinkEnd(
          end.reason.name,
          end.failure != null ? formatFailureText(end.failure!) : null,
        );
        _emit();
        return;
      } on BlengOperationException catch (error) {
        if (!identical(_connection, connection)) return;
        if (error.isTimeout || error.failure.code == 'timeout') {
          continue;
        }
        scanError = formatFailureText(error.failure);
        _emit();
        return;
      }
    }
  }

  Future<void> cancelConnect() async {
    final connect = _connect;
    if (connect == null) return;
    final seq = _beginAction('cancel-connect');
    try {
      final outcome = await connect.cancel();
      _settleAction(seq, 'succeeded', outcome.name);
    } on BlengOperationException catch (error) {
      _settleAction(seq, 'failed', formatFailureText(error.failure));
    }
  }

  Future<void> disconnect() async {
    final conn = _connection;
    if (conn == null) return;
    linkState = 'disconnecting';
    final submitSeq = _beginAction('disconnect');
    late final BlengOperation<void> op;
    try {
      op = conn.beginDisconnect();
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      linkState = 'connected';
      scanError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    scanError = null;
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('disconnect-wait');
    try {
      await op.wait(_parsedTimeout());
      _settleLinkEnd(BlengEndReason.requested.name);
      scanError = null;
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      scanError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  Future<void> discoverGatt() async {
    final conn = _connection;
    if (conn == null) return;
    gattPhase = 'discovering';
    gattErrorText = null;
    final submitSeq = _beginAction('gatt-discover');
    late final BlengOperation<BlengGattSession> op;
    try {
      op = conn.beginDiscoverGatt();
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      gattPhase = 'failed';
      gattErrorText = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('gatt-discover-wait');
    try {
      _gattSession = await op.wait(_parsedTimeout());
      gattPhase = 'ready';
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      gattPhase = 'failed';
      gattErrorText = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  Future<void> readGatt() async {
    final entry = _resolveGattTarget().entry;
    if (entry == null || _gattPending) return;
    _gattPending = true;
    gattErrorText = null;
    gattResultText = null;
    gattCancelText = null;
    final submitSeq = _beginAction('gatt-read');
    late final BlengOperation<Uint8List> op;
    try {
      op = entry.beginRead();
    } on BlengOperationException catch (error) {
      _gattPending = false;
      final formatted = formatFailureText(error.failure);
      gattErrorText = formatted;
      gattReadPhase = 'failed';
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _gattPending = false;
    final outstanding = _OutstandingRead(op);
    _reads.add(outstanding);
    gattReadPhase = 'waiting';
    _settleAction(submitSeq, 'succeeded');

    final waitSeq = _beginAction('gatt-read-wait');
    try {
      final value = await op.wait(_parsedTimeout());
      gattResultText = '${entry.uuid}: ${formatBinaryBytes(value)}';
      gattReadPhase = 'done';
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final failure = error.failure;
      final formatted = formatFailureText(failure);
      final cancelled = failure.domain == FailureDomain.operation &&
          failure.code == cancelledCode &&
          outstanding.cancelRequested;
      if (cancelled) {
        gattReadPhase = 'cancelled';
        gattCancelText = formatted;
        gattErrorText = null;
      } else {
        gattReadPhase = 'failed';
        gattErrorText = formatted;
      }
      _settleAction(waitSeq, 'failed', formatted);
    } finally {
      _reads.remove(outstanding);
      gattReadTotal += 1;
      _emit();
    }
  }

  Future<void> cancelGattRead() async {
    if (_reads.isEmpty || _cancelReadPending) return;
    final target = _reads.last;
    _cancelReadPending = true;
    target.cancelRequested = true;
    final seq = _beginAction('gatt-read-cancel');
    try {
      final outcome = await target.capability.cancel();
      _settleAction(seq, 'succeeded', outcome.name);
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      gattErrorText = formatted;
      _settleAction(seq, 'failed', formatted);
    } finally {
      _cancelReadPending = false;
      _emit();
    }
  }

  Future<void> writeGatt({WriteType? explicitType}) async {
    final entry = _resolveGattTarget().entry;
    if (entry == null || _gattPending) return;
    final writeType = explicitType ??
        (entry.properties.writableWithResponse
            ? WriteType.withResponse
            : WriteType.withoutResponse);
    if (writeType == WriteType.withoutResponse &&
        !entry.properties.writableWithoutResponse) {
      return;
    }
    _gattPending = true;
    gattErrorText = null;
    gattResultText = null;
    final submitAction = explicitType == WriteType.withoutResponse
        ? 'gatt-write-no-response'
        : 'gatt-write';
    final waitAction = explicitType == WriteType.withoutResponse
        ? 'gatt-write-no-response-wait'
        : 'gatt-write-wait';
    final payloadBytes = Uint8List.fromList(utf8.encode(gattWriteValueText));
    final submitSeq = _beginAction(submitAction);
    try {
      late final BlengOperation<void> op;
      try {
        op = entry.beginWrite(payloadBytes, writeType);
      } on BlengOperationException catch (error) {
        final formatted = formatFailureText(error.failure);
        gattErrorText = formatted;
        _settleAction(submitSeq, 'failed', formatted);
        return;
      }
      _settleAction(submitSeq, 'succeeded');
      final waitSeq = _beginAction(waitAction);
      try {
        await op.wait(_parsedTimeout());
        gattResultText =
            '${entry.uuid}: wrote ${payloadBytes.length} bytes (${writeType.name})';
        _settleAction(waitSeq, 'succeeded');
      } on BlengOperationException catch (error) {
        final formatted = formatFailureText(error.failure);
        gattErrorText = formatted;
        _settleAction(waitSeq, 'failed', formatted);
      }
    } finally {
      _gattPending = false;
      _emit();
    }
  }

  Future<void> subscribeNotifications() async {
    final entry = _resolveGattTarget().entry;
    if (entry == null) return;
    final props = entry.properties;
    final requestMode = props.notifiable
        ? NotificationModeRequest.requireNotification
        : (props.indicatable
            ? NotificationModeRequest.requireIndication
            : NotificationModeRequest.platformDefault);
    notifyPhase = 'enabling';
    notifyError = null;
    _unverifiedNotification = false;
    final submitSeq = _beginAction('notify-enable');
    late final BlengSubscription sub;
    try {
      sub = entry.beginSubscription(requestMode);
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      notifyPhase = 'failed';
      notifyError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _subscription = sub;
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('notify-enable-wait');
    try {
      final mode = await sub.waitUntilEnabled(_parsedTimeout());
      notifyPhase = 'subscribed';
      notifyMode = mode?.name;
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      notifyPhase = 'failed';
      notifyError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  Future<void> pullNotification() async {
    final sub = _subscription;
    if (sub == null || _notifyPending) return;
    _notifyPending = true;
    final seq = _beginAction('notify-pull');
    try {
      final next = await sub.nextEvent(_parsedTimeout());
      switch (next) {
        case BlengSubscriptionValue(:final value):
          notifyTotal += 1;
          notifyLatestText = formatBinaryBytes(value);
          notifyError = null;
          if (_unverifiedNotification) {
            _unverifiedNotification = false;
            notifyPhase = 'subscribed';
          }
          _settleAction(seq, 'succeeded');
        case BlengSubscriptionEnded(:final end):
          notifyPhase = 'ended';
          notifyError = null;
          _settleAction(seq, 'succeeded', 'ended: ${end.reason.name}');
      }
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      notifyError = formatted;
      _settleAction(seq, 'failed', formatted);
    } finally {
      _notifyPending = false;
      _emit();
    }
  }

  Future<void> disableNotifications() async {
    final sub = _subscription;
    if (sub == null) return;
    final submitSeq = _beginAction('notify-disable');
    late final BlengOperation<void> op;
    try {
      op = sub.beginDisable();
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      notifyError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('notify-disable-wait');
    try {
      await op.wait(_parsedTimeout());
      _unverifiedNotification = false;
      notifyPhase = 'ended';
      notifyError = null;
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      _unverifiedNotification = true;
      notifyPhase = 'unverified';
      notifyError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  Future<void> readRssi() async {
    final conn = _connection;
    if (conn == null) return;
    final seq = _beginAction('rssi');
    try {
      final rssi = await conn.beginReadRssi().wait(_parsedTimeout());
      rssiText = '$rssi dBm';
      rssiError = null;
      _settleAction(seq, 'succeeded');
    } on BlengOperationException catch (error) {
      rssiError = formatFailureText(error.failure);
      _settleAction(seq, 'failed', rssiError);
    }
  }

  Future<void> queryMtu() async {
    final conn = _connection;
    if (conn == null) return;
    mtuPhase = 'pending';
    scanError = null;
    final submitSeq = _beginAction('mtu-query');
    late final BlengOperation<MtuInfo> op;
    try {
      op = conn.beginQueryMtu();
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      mtuPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('mtu-query-wait');
    try {
      final info = await op.wait(_parsedTimeout());
      mtuPhase = 'done';
      mtuQueryTotal += 1;
      scanError = null;
      final wr = info.maximumWriteWithResponse;
      final wnr = info.maximumWriteWithoutResponse;
      if (wr != null || wnr != null) {
        mtuValue = '${wr ?? 'none'}/${wnr ?? 'none'}';
      }
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      mtuPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  Future<void> requestMtu() async {
    final conn = _connection;
    if (conn == null) return;
    mtuRequestPhase = 'pending';
    scanError = null;
    final submitSeq = _beginAction('mtu-request');
    late final BlengOperation<MtuInfo> op;
    try {
      op = conn.beginRequestMtu(expectedMtu);
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      mtuRequestPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('mtu-request-wait');
    try {
      final info = await op.wait(_parsedTimeout());
      mtuRequestPhase = 'done';
      scanError = null;
      final wr = info.maximumWriteWithResponse;
      final wnr = info.maximumWriteWithoutResponse;
      if (wr != null || wnr != null) {
        mtuValue = '${wr ?? 'none'}/${wnr ?? 'none'}';
      }
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      mtuRequestPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  static String _phyLabel(BlePhy phy) {
    switch (phy) {
      case BlePhy.le1m:
        return 'le1m';
      case BlePhy.le2m:
        return 'le2m';
      case BlePhy.leCoded:
        return 'leCoded';
    }
  }

  Future<void> queryPhy() async {
    final conn = _connection;
    if (conn == null) return;
    phyPhase = 'pending';
    scanError = null;
    final submitSeq = _beginAction('phy-query');
    late final BlengOperation<PhyInfo> op;
    try {
      op = conn.beginQueryPhy();
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      phyPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      phyQueryTotal += 1;
      scanError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('phy-query-wait');
    try {
      final info = await op.wait(_parsedTimeout());
      phyPhase = 'done';
      phyQueryTotal += 1;
      scanError = null;
      phyValue = '${_phyLabel(info.txPhy)}/${_phyLabel(info.rxPhy)}';
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      phyPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      phyQueryTotal += 1;
      scanError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  Future<void> requestPhy() async {
    final conn = _connection;
    if (conn == null) return;
    phyRequestPhase = 'pending';
    scanError = null;
    final submitSeq = _beginAction('phy-request');
    late final BlengOperation<PhyInfo> op;
    try {
      final le2m = PhyMask(le1m: false, le2m: true, leCoded: false);
      op = conn.beginRequestPhy(
        PhyPreference(
          tx: le2m,
          rx: le2m,
          codedOption: CodedPhyOption.noPreferred,
        ),
      );
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      phyRequestPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('phy-request-wait');
    try {
      final info = await op.wait(_parsedTimeout());
      phyRequestPhase = 'done';
      scanError = null;
      phyValue = '${_phyLabel(info.txPhy)}/${_phyLabel(info.rxPhy)}';
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      phyRequestPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  Future<void> setPriorityHigh() async {
    final conn = _connection;
    if (conn == null) return;
    priorityPhase = 'pending';
    scanError = null;
    final submitSeq = _beginAction('priority');
    late final BlengOperation<void> op;
    try {
      op = conn.beginSetConnectionPriority(ConnectionPriority.high);
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      priorityPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('priority-wait');
    try {
      await op.wait(_parsedTimeout());
      priorityPhase = 'done';
      scanError = null;
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      priorityPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  Future<void> refreshGattCache() async {
    final conn = _connection;
    if (conn == null) return;
    refreshPhase = 'pending';
    scanError = null;
    final submitSeq = _beginAction('refresh');
    late final BlengOperation<void> op;
    try {
      op = conn.beginGattCacheRefresh();
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      refreshPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('refresh-wait');
    try {
      await op.wait(_parsedTimeout());
      refreshPhase = 'done';
      scanError = null;
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      refreshPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  Future<void> readDescriptor() async {
    if (_connection == null || linkState != 'connected') return;
    final entry = _resolveGattTarget().entry;
    if (entry == null) return;
    final desc = _matchedDescriptor();
    if (desc == null) {
      descriptorPhase = 'absent';
      descriptorValue = null;
      scanError = null;
      _emit();
      return;
    }
    descriptorPhase = 'pending';
    scanError = null;
    final submitSeq = _beginAction('descriptor-read');
    late final BlengOperation<Uint8List> op;
    try {
      op = desc.beginRead();
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      descriptorPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('descriptor-read-wait');
    try {
      final value = await op.wait(_parsedTimeout());
      descriptorPhase = 'done';
      descriptorReadTotal += 1;
      descriptorValue = formatPlainHex(value);
      scanError = null;
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      descriptorPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  bool _isCccdTarget() =>
      descriptorTargetText.trim().toLowerCase() == cccdUuid;

  Uint8List? _descriptorWriteBytes() {
    if (!_isCccdTarget() && gattWriteValueText.isNotEmpty) {
      return Uint8List.fromList(utf8.encode(gattWriteValueText));
    }
    final value = descriptorValue;
    if (value == null) return null;
    return parseHexPayload(value);
  }

  Future<void> writeDescriptor() async {
    if (_connection == null || linkState != 'connected') return;
    final entry = _resolveGattTarget().entry;
    if (entry == null) return;
    final bytes = _descriptorWriteBytes();
    if (bytes == null) return;
    final desc = _matchedDescriptor();
    if (desc == null) {
      descriptorWritePhase = 'absent';
      scanError = null;
      _emit();
      return;
    }
    descriptorWritePhase = 'pending';
    scanError = null;
    final submitSeq = _beginAction('descriptor-write');
    late final BlengOperation<void> op;
    try {
      op = desc.beginWrite(bytes);
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      descriptorWritePhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('descriptor-write-wait');
    try {
      await op.wait(_parsedTimeout());
      descriptorWritePhase = 'done';
      scanError = null;
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      descriptorWritePhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  Future<void> queryDevices(DeviceQueryKind kind) async {
    final central = _central;
    if (central == null) return;
    devicesPhase = 'pending';
    devicesKind = kind.name;
    devicesCount = null;
    devicesPeer = null;
    _deviceKeys = const <String>[];
    _devicePlatformIds = const <String, String>{};
    adoptPhase = runStatusNone;
    platformAdoptPhase = runStatusNone;
    platformAdoptMatches = null;
    scanError = null;
    final parsedFilter = parseScanFilter(scanFilterText);
    final serviceUuids =
        parsedFilter.error == null ? parsedFilter.uuids : const <String>[];
    final submitSeq = _beginAction('devices-query');
    late final BlengOperation<List<DeviceRecord>> op;
    try {
      op = central.beginDeviceQuery(kind, serviceUuids);
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      devicesPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('devices-query-wait');
    try {
      final devices = await op.wait(_parsedTimeout());
      devicesPhase = 'done';
      devicesCount = devices.length;
      _deviceKeys = devices.map((d) => d.key).toList();
      _devicePlatformIds = <String, String>{
        for (final d in devices)
          if (d.platformId != null) d.key: d.platformId!,
      };
      final selectedKey = _selectedPeripheral?.key;
      devicesPeer = selectedKey == null
          ? null
          : devices.any((d) => d.key == selectedKey);
      scanError = null;
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      devicesPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  void adoptSelectedPeripheral() {
    final central = _central;
    if (central == null || _deviceKeys.isEmpty) return;
    final selectedKey = _selectedPeripheral?.key;
    final key = selectedKey != null && _deviceKeys.contains(selectedKey)
        ? selectedKey
        : _deviceKeys.first;
    adoptPhase = 'pending';
    scanError = null;
    final seq = _beginAction('adopt');
    try {
      final peripheral = central.adoptPeripheral(key);
      if (peripheral.key != key) {
        final detail =
            'adoptPeripheral returned key ${peripheral.key} for requested $key';
        adoptPhase = 'failed';
        scanError = detail;
        _settleAction(seq, 'failed', detail);
        return;
      }
      _selectedPeripheral = peripheral;
      adoptPhase = 'done';
      scanError = null;
      _settleAction(seq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      adoptPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(seq, 'failed', formatted);
    }
  }

  Future<void> adoptPlatformId() async {
    final central = _central;
    if (central == null || _devicePlatformIds.isEmpty) return;
    final peerKey = _selectedPeripheral?.key;
    final platformId =
        (peerKey != null ? _devicePlatformIds[peerKey] : null) ??
            _devicePlatformIds.values.first;
    _selectedPeripheral = null;
    platformAdoptPhase = 'pending';
    platformAdoptMatches = null;
    scanError = null;
    final submitSeq = _beginAction('adopt-platform');
    late final BlengOperation<BlengPeripheral> op;
    try {
      op = central.beginAdoptPlatform(platformId);
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      platformAdoptPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('adopt-platform-wait');
    try {
      final peripheral = await op.wait(_parsedTimeout());
      platformAdoptMatches =
          peerKey == null ? null : peripheral.key == peerKey;
      _selectedPeripheral = peripheral;
      platformAdoptPhase = 'done';
      scanError = null;
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      platformAdoptPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  Future<void> createBond() async {
    final conn = _connection;
    if (conn == null) return;
    bondPhase = 'creating';
    scanError = null;
    final submitSeq = _beginAction('create-bond');
    late final BlengBond bond;
    try {
      bond = conn.beginBond();
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      bondPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('create-bond-wait');
    try {
      final state = await bond.wait(_parsedTimeout());
      bondPhase = state.name;
      scanError = null;
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      bondPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  Future<void> removeBond() async {
    final conn = _connection;
    if (conn == null) return;
    bondPhase = 'removing';
    scanError = null;
    final submitSeq = _beginAction('remove-bond');
    late final BlengBond bond;
    try {
      bond = conn.beginRemoveBond();
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      bondPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('remove-bond-wait');
    try {
      final state = await bond.wait(_parsedTimeout());
      bondPhase = state.name;
      scanError = null;
      _settleAction(waitSeq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      bondPhase = isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  void _syncOptionalTextNode(String id, String? value) {
    if (value == null) {
      registry.unregisterNode(id);
    } else {
      registry.registerNode(id, HarnessNode(text: () => value));
    }
  }

  void _syncDynamicNodes() {
    _syncOptionalTextNode(WorkbenchIds.scanLatest, scanLatestText);
    _syncOptionalTextNode(WorkbenchIds.notifyLatest, notifyLatestText);
    _syncOptionalTextNode(WorkbenchIds.gattResult, gattResultText);
    _syncOptionalTextNode(WorkbenchIds.gattError, gattErrorText);
    _syncOptionalTextNode(WorkbenchIds.gattCancel, gattCancelText);
    _syncOptionalTextNode(WorkbenchIds.rssiValue, rssiText);
  }

  void _registerStaticNodes() {
    registry.registerNode(
      WorkbenchIds.title,
      HarnessNode(text: () => 'BLEngine Flutter Host', press: () {}),
    );
    registry.registerNode(
      WorkbenchIds.page,
      HarnessNode(text: () => page),
    );
    registry.registerNode(
      WorkbenchIds.runStatus,
      HarnessNode(text: buildRunStatus),
    );
    registry.registerNode(
      WorkbenchIds.actionLedger,
      HarnessNode(text: buildActionLedger),
    );
    registry.registerNode(
      WorkbenchIds.state,
      HarnessNode(text: () => sessionState),
    );

    // Session & Nav
    registry.registerNode(
      WorkbenchIds.startSession,
      HarnessNode(
        disabled: () => _central != null || sessionState == 'starting',
        press: () => unawaited(startSession()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.closeSession,
      HarnessNode(
        disabled: () => _central == null || sessionState == 'closing',
        press: () => unawaited(closeSession()),
      ),
    );
    for (final p in const <String>['tests', 'current', 'probe', 'evidence']) {
      registry.registerNode(
        WorkbenchIds.navPage(p),
        HarnessNode(press: () => selectPage(p)),
      );
    }

    // Inputs
    registry.registerNode(
      WorkbenchIds.scanObservationTimeout,
      HarnessNode(
        text: () => scanTimeoutText,
        setText: (v) {
          scanTimeoutText = v;
          _emit();
        },
      ),
    );
    registry.registerNode(
      WorkbenchIds.scanServiceFilter,
      HarnessNode(
        text: () => scanFilterText,
        setText: (v) {
          scanFilterText = v;
          _emit();
        },
      ),
    );
    registry.registerNode(
      WorkbenchIds.gattTarget,
      HarnessNode(
        text: () => gattTargetText,
        setText: (v) {
          gattTargetText = v;
          _emit();
        },
      ),
    );
    registry.registerNode(
      WorkbenchIds.gattWriteValue,
      HarnessNode(
        text: () => gattWriteValueText,
        setText: (v) {
          gattWriteValueText = v;
          _emit();
        },
      ),
    );
    registry.registerNode(
      WorkbenchIds.descriptorTarget,
      HarnessNode(
        text: () => descriptorTargetText,
        setText: (v) {
          descriptorTargetText = v;
          _emit();
        },
      ),
    );

    // Controls
    registry.registerNode(
      WorkbenchIds.startScan,
      HarnessNode(
        disabled: () => _central == null,
        press: () => unawaited(startScan()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.nextScanEvent,
      HarnessNode(
        disabled: () => _scan == null || _scanPullPending,
        press: () => unawaited(pullNextScanEvent()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.stopScan,
      HarnessNode(
        disabled: () => _scan == null,
        press: () => unawaited(stopScan()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.cancelScanStart,
      HarnessNode(
        disabled: () => _scan == null,
        press: () => unawaited(cancelScanStart()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.cancelScanStop,
      HarnessNode(
        disabled: () => _scanStop == null,
        press: () => unawaited(cancelScanStop()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.connectPeripheral,
      HarnessNode(
        disabled: () => _selectedPeripheral == null || linkState == 'connected',
        press: () => unawaited(connectSelected()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.autoConnect,
      HarnessNode(
        disabled: () =>
            _selectedPeripheral == null ||
            _autoPending ||
            linkState == 'connected',
        press: () => unawaited(connectSelected(autoConnect: true)),
      ),
    );
    registry.registerNode(
      WorkbenchIds.cancelConnect,
      HarnessNode(
        disabled: () => _connect == null,
        press: () => unawaited(cancelConnect()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.disconnectPeripheral,
      HarnessNode(
        disabled: () => _connection == null || linkState != 'connected',
        press: () => unawaited(disconnect()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.discoverGatt,
      HarnessNode(
        disabled: () => _connection == null || linkState != 'connected',
        press: () => unawaited(discoverGatt()),
      ),
    );
    bool isLinked() => _connection != null && linkState == 'connected';
    registry.registerNode(
      WorkbenchIds.gattRead,
      HarnessNode(
        disabled: () =>
            !isLinked() || _resolveGattTarget().entry == null || _gattPending,
        press: () => unawaited(readGatt()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.cancelGattRead,
      HarnessNode(
        disabled: () => _reads.isEmpty || _cancelReadPending,
        press: () => unawaited(cancelGattRead()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.gattWrite,
      HarnessNode(
        disabled: () =>
            !isLinked() || _resolveGattTarget().entry == null || _gattPending,
        press: () => unawaited(writeGatt()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.gattWriteNoResponse,
      HarnessNode(
        disabled: () {
          final entry = _resolveGattTarget().entry;
          return !isLinked() ||
              entry == null ||
              _gattPending ||
              !entry.properties.writableWithoutResponse;
        },
        press: () => unawaited(writeGatt(explicitType: WriteType.withoutResponse)),
      ),
    );
    registry.registerNode(
      WorkbenchIds.gattSubscribe,
      HarnessNode(
        disabled: () => !isLinked() || _resolveGattTarget().entry == null,
        press: () => unawaited(subscribeNotifications()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.pullNotification,
      HarnessNode(
        disabled: () =>
            !isLinked() ||
            _subscription == null ||
            _notifyPending ||
            notifyPhase == 'ended',
        press: () => unawaited(pullNotification()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.disableNotifications,
      HarnessNode(
        disabled: () => _subscription == null,
        press: () => unawaited(disableNotifications()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.readRssi,
      HarnessNode(
        disabled: () => !isLinked(),
        press: () => unawaited(readRssi()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.mtuQuery,
      HarnessNode(
        disabled: () => !isLinked(),
        press: () => unawaited(queryMtu()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.mtuRequest,
      HarnessNode(
        disabled: () => !isLinked(),
        press: () => unawaited(requestMtu()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.phyQuery,
      HarnessNode(
        disabled: () => !isLinked(),
        press: () => unawaited(queryPhy()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.phyRequest,
      HarnessNode(
        disabled: () => !isLinked(),
        press: () => unawaited(requestPhy()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.priorityHigh,
      HarnessNode(
        disabled: () => !isLinked(),
        press: () => unawaited(setPriorityHigh()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.refreshGatt,
      HarnessNode(
        disabled: () => !isLinked(),
        press: () => unawaited(refreshGattCache()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.descriptorRead,
      HarnessNode(
        disabled: () => !isLinked() || _resolveGattTarget().entry == null,
        press: () => unawaited(readDescriptor()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.descriptorWrite,
      HarnessNode(
        disabled: () =>
            !isLinked() ||
            _resolveGattTarget().entry == null ||
            _descriptorWriteBytes() == null,
        press: () => unawaited(writeDescriptor()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.devicesQuery,
      HarnessNode(
        disabled: () => !isLinked(),
        press: () => unawaited(queryDevices(DeviceQueryKind.connected)),
      ),
    );
    registry.registerNode(
      WorkbenchIds.devicesBonded,
      HarnessNode(
        disabled: () => _central == null,
        press: () => unawaited(queryDevices(DeviceQueryKind.bonded)),
      ),
    );
    registry.registerNode(
      WorkbenchIds.devicesCompanion,
      HarnessNode(
        disabled: () => _central == null,
        press: () => unawaited(queryDevices(DeviceQueryKind.companion)),
      ),
    );
    registry.registerNode(
      WorkbenchIds.adoptPeripheral,
      HarnessNode(
        disabled: () => _central == null || _deviceKeys.isEmpty,
        press: adoptSelectedPeripheral,
      ),
    );
    registry.registerNode(
      WorkbenchIds.adoptPlatform,
      HarnessNode(
        disabled: () => _central == null || _devicePlatformIds.isEmpty,
        press: () => unawaited(adoptPlatformId()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.createBond,
      HarnessNode(
        disabled: () => !isLinked(),
        press: () => unawaited(createBond()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.removeBond,
      HarnessNode(
        disabled: () => !isLinked(),
        press: () => unawaited(removeBond()),
      ),
    );
  }

  @override
  void dispose() {
    registry.clear();
    final central = _central;
    if (central != null) {
      unawaited(central.close());
    }
    super.dispose();
  }
}
