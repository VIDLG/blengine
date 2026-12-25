import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:flutter_bleng/flutter_bleng.dart';

import '../scene/action_ledger.dart';
import '../scene/ids.dart';
import '../scene/run_status.dart';
import '../scene/scan_filter.dart';
import '../scene/scene_harness_registry.dart';

typedef _ActionRef = ({int gen, int seq});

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
  AdapterSnapshot? evidenceSnapshot;
  BlengCentral? _central;
  bool _disposed = false;
  int _sessionEpoch = 0;
  int _runEpoch = 0;
  int _linkEpoch = 0;
  int _gattEpoch = 0;
  int _inventoryEpoch = 0;
  int _ledgerGen = 0;

  // Inputs
  String scanTimeoutText = defaultObservationTimeoutText;
  String scanFilterText = '';
  String gattTargetText = '';
  String gattWriteValueText = defaultWriteText;
  String descriptorTargetText = cccdUuid;

  // Scan state
  BlengScan? _scan;
  BlengOperation<void>? _scanStop;
  bool _scanStartPending = false;
  bool _scanPullPending = false;
  bool _scanStopPending = false;
  bool _cancelScanStartPending = false;
  bool _cancelScanStopPending = false;
  bool _scanTerminal = false;
  String scanPhase = 'idle';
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
  bool _connectPending = false;
  bool _cancelConnectPending = false;
  bool _autoPending = false;
  bool _disconnectPending = false;

  // GATT & link-facts state
  BlengGattSession? _gattSession;
  Object? _gattSessionToken;
  Object? _discoverToken;
  bool _discoverPending = false;
  String gattPhase = runStatusNone;
  String gattReadPhase = runStatusNone;
  final List<_OutstandingRead> _reads = <_OutstandingRead>[];
  int gattReadTotal = 0;
  String? gattResultText;
  String? gattErrorText;
  String? gattCancelText;
  bool _gattPending = false;
  bool _rssiPending = false;
  bool _cancelReadPending = false;
  bool _linkFactPending = false;
  bool _descriptorPending = false;
  bool _bondPending = false;
  bool _devicesQueryPending = false;
  bool _adoptPlatformPending = false;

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
    if (_disposed) return;
    _syncDynamicNodes();
    notifyListeners();
  }

  _ActionRef _beginAction(String action) {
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
    return (gen: _ledgerGen, seq: _ledgerSeq);
  }

  void _settleAction(_ActionRef ref, String result, [String? error]) {
    if (_disposed || ref.gen != _ledgerGen) return;
    for (var i = _ledger.length - 1; i >= 0; i--) {
      if (_ledger[i].sequence == ref.seq) {
        _ledger[i] = ActionLedgerEntry(
          sequence: ref.seq,
          action: _ledger[i].action,
          result: result,
          error: error,
        );
        break;
      }
    }
    _emit();
  }

  String _formatError(Object error) =>
      error is BlengOperationException ? formatFailureText(error.failure) : error.toString();

  static const int _maxObservationTimeoutMs = 86400000;

  int? _parsedTimeoutMs() {
    final trimmed = scanTimeoutText.trim();
    if (!RegExp(r'^[0-9]+$').hasMatch(trimmed)) {
      return null;
    }
    final value = int.tryParse(trimmed, radix: 10);
    if (value == null || value < 1 || value > _maxObservationTimeoutMs) {
      return null;
    }
    return value;
  }

  bool _validTimeout() => _parsedTimeoutMs() != null;

  Duration _parsedTimeout() => Duration(milliseconds: _parsedTimeoutMs() ?? 5000);

  bool get _hasLiveOrPendingLink =>
      _connection != null ||
      _connectPending ||
      _autoPending ||
      linkState == 'connected' ||
      linkState == 'disconnecting' ||
      linkState == 'connecting';

  bool get canStartScan =>
      _central != null &&
      sessionState == 'started' &&
      !_scanStartPending &&
      _validTimeout() &&
      parseScanFilter(scanFilterText).error == null &&
      (_scan == null || _scanTerminal) &&
      !_hasLiveOrPendingLink;

  bool get canPullScan =>
      _scan != null && !_scanPullPending && !_scanTerminal && _validTimeout();

  bool get canStopScan =>
      _scan != null && !_scanStopPending && !_scanTerminal && _validTimeout();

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

  static String _normalizeDescriptorUuid(String value) {
    final trimmed = value.trim().toLowerCase();
    if (RegExp(r'^[0-9a-f]{4}$').hasMatch(trimmed)) {
      return '0000$trimmed-0000-1000-8000-00805f9b34fb';
    }
    if (RegExp(r'^[0-9a-f]{8}$').hasMatch(trimmed)) {
      return '$trimmed-0000-1000-8000-00805f9b34fb';
    }
    return trimmed;
  }

  BlengGattDescriptor? _matchedDescriptor() {
    final entry = _resolveGattTarget().entry;
    if (entry == null) return null;
    final raw = descriptorTargetText.trim().toLowerCase();
    final target = _normalizeDescriptorUuid(raw.isEmpty ? cccdUuid : raw);
    if (target.isEmpty) return null;
    for (final desc in entry.descriptors) {
      final candidate = _normalizeDescriptorUuid(desc.uuid);
      if (candidate == target) {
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

  Future<bool> resetForNextScene() async {
    await closeSession();
    if (_central != null || _pendingStartupClose != null) {
      await closeSession();
    }
    if (_central != null || _pendingStartupClose != null) {
      // Do not masquerade as `idle` if the native owner is still pinned.
      _emit();
      return false;
    }
    page = 'Tests';
    sessionState = 'idle';
    sessionError = null;
    adapterSnapshot = null;
    evidenceSnapshot = null;
    scanTimeoutText = defaultObservationTimeoutText;
    scanFilterText = '';
    gattTargetText = '';
    gattWriteValueText = defaultWriteText;
    descriptorTargetText = cccdUuid;
    _resetRunFields();
    _ledgerGen += 1;
    _ledger.clear();
    _ledgerSeq = 0;
    _ledgerOmitted = 0;
    _emit();
    return true;
  }

  void _invalidateGattState({
    bool clearPhase = true,
    bool preserveSubscription = false,
    bool preserveSessionToken = false,
  }) {
    _gattEpoch += 1;
    _gattSession = null;
    if (!preserveSessionToken) {
      _gattSessionToken = null;
    }
    if (clearPhase) {
      gattPhase = runStatusNone;
    }
    gattErrorText = null;
    gattReadPhase = runStatusNone;
    _reads.clear();
    _gattPending = false;
    _cancelReadPending = false;
    _descriptorPending = false;
    descriptorPhase = runStatusNone;
    descriptorValue = null;
    descriptorWritePhase = runStatusNone;
    if (!preserveSubscription) {
      final hadSub = _subscription != null;
      _subscription?.detach();
      _subscription = null;
      _notifyPending = false;
      _unverifiedNotification = false;
      if (hadSub && notifyPhase != runStatusNone) {
        notifyPhase = 'ended';
        notifyError = null;
      }
    }
  }

  void _resetLinkScopedFields() {
    _linkEpoch += 1;
    _gattEpoch += 1;
    _disconnectPending = false;
    _discoverToken = null;
    _discoverPending = false;
    _gattSession = null;
    _gattSessionToken = null;
    gattPhase = runStatusNone;
    gattReadPhase = runStatusNone;
    _reads.clear();
    gattResultText = null;
    gattErrorText = null;
    gattCancelText = null;
    _gattPending = false;
    _rssiPending = false;
    _cancelReadPending = false;
    _linkFactPending = false;
    _descriptorPending = false;
    _bondPending = false;
    mtuPhase = runStatusNone;
    mtuValue = null;
    mtuRequestPhase = runStatusNone;
    phyPhase = runStatusNone;
    phyValue = null;
    phyRequestPhase = runStatusNone;
    priorityPhase = runStatusNone;
    refreshPhase = runStatusNone;
    rssiText = null;
    rssiError = null;
    descriptorPhase = runStatusNone;
    descriptorValue = null;
    descriptorWritePhase = runStatusNone;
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
    _runEpoch += 1;
    _inventoryEpoch += 1;
    gattReadTotal = 0;
    mtuQueryTotal = 0;
    phyQueryTotal = 0;
    descriptorReadTotal = 0;
    _scan?.detach();
    _scan = null;
    _scanStop = null;
    _scanStartPending = false;
    _scanPullPending = false;
    _scanStopPending = false;
    _cancelScanStartPending = false;
    _cancelScanStopPending = false;
    _scanTerminal = false;
    scanPhase = 'idle';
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
    _connectPending = false;
    _cancelConnectPending = false;
    _autoPending = false;
    _devicesQueryPending = false;
    _adoptPlatformPending = false;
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

  Completer<void>? _startingCentral;
  Future<void>? _closingSession;
  Future<void> Function()? _pendingStartupClose;

  bool get canCloseSession =>
      sessionState != 'closing' &&
      (_central != null ||
          _pendingStartupClose != null ||
          sessionState == 'started');

  bool get canStartSession =>
      _central == null &&
      _pendingStartupClose == null &&
      sessionState != 'started' &&
      sessionState != 'starting' &&
      sessionState != 'closing';

  Future<void> startSession() async {
    if (!canStartSession) return;
    final epoch = ++_sessionEpoch;
    _resetRunFields();
    scanTimeoutText = defaultObservationTimeoutText;
    scanFilterText = '';
    gattTargetText = '';
    gattWriteValueText = defaultWriteText;
    descriptorTargetText = cccdUuid;
    evidenceSnapshot = null;
    _ledgerGen += 1;
    _ledger.clear();
    _ledgerOmitted = 0;
    page = 'Current run';
    sessionState = 'starting';
    sessionError = null;
    final seq = _beginAction('start');
    final startDone = Completer<void>();
    _startingCentral = startDone;
    try {
      final central = await _createCentral();
      if (epoch != _sessionEpoch) {
        if (!_disposed && _closingSession != null) {
          // Hand the newly created owner to `_closeSessionImpl()` (already awaiting
          // `pendingStart.future`) so close failures are surfaced and retryable instead of swallowed.
          _central = central;
        } else {
          await central.close().catchError((_) {});
        }
        _settleAction(seq, 'succeeded');
        return;
      }
      _central = central;
      adapterSnapshot = central.adapter;
      evidenceSnapshot = central.adapter;
      sessionState = 'started';
      _settleAction(seq, 'succeeded');
    } on BlengStartupCleanupException catch (error) {
      final formatted = formatFailureText(error.failure);
      if (epoch != _sessionEpoch) {
        if (!_disposed && _closingSession != null) {
          _pendingStartupClose = error.close;
        } else {
          await error.close().catchError((_) {});
        }
        _settleAction(seq, 'failed', formatted);
        return;
      }
      _pendingStartupClose = error.close;
      sessionState = 'failed';
      sessionError = formatted;
      _settleAction(seq, 'failed', formatted);
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      if (epoch != _sessionEpoch) {
        _settleAction(seq, 'failed', formatted);
        return;
      }
      sessionState = 'failed';
      sessionError = formatted;
      _settleAction(seq, 'failed', formatted);
    } catch (error) {
      final detail = error.toString();
      if (epoch != _sessionEpoch) {
        _settleAction(seq, 'failed', detail);
        return;
      }
      sessionState = 'failed';
      sessionError = detail;
      _settleAction(seq, 'failed', detail);
    } finally {
      if (identical(_startingCentral, startDone)) {
        _startingCentral = null;
      }
      if (!startDone.isCompleted) {
        startDone.complete();
      }
    }
  }

  Future<void> closeSession() {
    final inFlight = _closingSession;
    if (inFlight != null) {
      return inFlight;
    }
    late final Future<void> future;
    future = _closeSessionImpl().whenComplete(() {
      if (identical(_closingSession, future)) {
        _closingSession = null;
      }
    });
    _closingSession = future;
    return future;
  }

  Future<void> _closeSessionImpl() async {
    final epoch = ++_sessionEpoch;
    final pendingStart = _startingCentral;
    if (pendingStart != null) {
      await pendingStart.future;
    }
    final central = _central;
    final startupClose = _pendingStartupClose;
    if (central == null && startupClose == null) {
      if (sessionState == 'started' || sessionState == 'starting') {
        sessionState = 'closed';
        _emit();
      }
      return;
    }
    sessionState = 'closing';
    sessionError = null;
    // Fence active run/link/GATT epochs and withdraw live handles BEFORE awaiting `close()` so
    // no in-flight observation or concurrent press can mutate state or submit against a closing owner.
    _runEpoch += 1;
    _linkEpoch += 1;
    _gattEpoch += 1;
    _inventoryEpoch += 1;
    _scan?.detach();
    _scan = null;
    _scanStop = null;
    _cancelScanStartPending = false;
    _cancelScanStopPending = false;
    _scanTerminal = true;
    _selectedPeripheral = null;
    _connect = null;
    _cancelConnectPending = false;
    _connection = null;
    _gattSession = null;
    _gattSessionToken = null;
    gattPhase = runStatusNone;
    _discoverToken = null;
    _discoverPending = false;
    _reads.clear();
    _subscription?.detach();
    _subscription = null;
    _deviceKeys = const <String>[];
    _devicePlatformIds = const <String, String>{};
    _devicesQueryPending = false;
    _adoptPlatformPending = false;
    final seq = _beginAction('close');
    try {
      if (central != null) {
        await central.close();
      } else if (startupClose != null) {
        await startupClose();
      }
      if (epoch != _sessionEpoch) {
        _settleAction(seq, 'succeeded');
        return;
      }
      _central = null;
      _pendingStartupClose = null;
      adapterSnapshot = null;
      _resetRunFields();
      sessionState = 'closed';
      _settleAction(seq, 'succeeded');
    } on BlengOperationException catch (error) {
      final formatted = formatFailureText(error.failure);
      if (epoch != _sessionEpoch) {
        _settleAction(seq, 'failed', formatted);
        return;
      }
      final retryableBusy =
          error.failure.domain == FailureDomain.lifecycle &&
          error.failure.code == 'central.busy';
      if (!retryableBusy && (central == null || central.isClosed)) {
        _central = null;
        _pendingStartupClose = null;
        adapterSnapshot = null;
        _resetRunFields();
        sessionState = 'closedWithError';
      } else {
        sessionState = 'failed';
      }
      sessionError = formatted;
      _settleAction(seq, 'failed', formatted);
    } catch (error) {
      final detail = error.toString();
      if (epoch != _sessionEpoch) {
        _settleAction(seq, 'failed', detail);
        return;
      }
      if (central == null || central.isClosed) {
        _central = null;
        _pendingStartupClose = null;
        adapterSnapshot = null;
        _resetRunFields();
        sessionState = 'closedWithError';
      } else {
        sessionState = 'failed';
      }
      sessionError = detail;
      _settleAction(seq, 'failed', detail);
    }
  }

  Future<void> startScan() async {
    final central = _central;
    if (central == null ||
        sessionState != 'started' ||
        _scanStartPending ||
        !_validTimeout() ||
        (_scan != null && !_scanTerminal) ||
        _hasLiveOrPendingLink) {
      return;
    }
    final epoch = _sessionEpoch;
    final parsed = parseScanFilter(scanFilterText);
    if (parsed.error != null) {
      scanError = parsed.error;
      final seq = _beginAction('begin-scan');
      _settleAction(seq, 'failed', parsed.error);
      return;
    }
    _resetRunFields();
    _scanStartPending = true;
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
    } catch (error) {
      _scanStartPending = false;
      final formatted = _formatError(error);
      scanPhase = 'failed';
      scanError = formatted;
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    final waitSeq = _beginAction('scan-start-wait');
    try {
      await scan.waitUntilStarted(_parsedTimeout());
      if (epoch != _sessionEpoch || !identical(_scan, scan)) {
        scan.detach();
        _settleAction(waitSeq, 'succeeded');
        return;
      }
      if (!_scanTerminal &&
          _scanStop == null &&
          !_scanStopPending &&
          scanPhase == 'starting') {
        scanError = null;
        scanPhase = 'running';
      }
      _settleAction(waitSeq, 'succeeded');
    } catch (error) {
      final formatted = _formatError(error);
      if (epoch != _sessionEpoch || !identical(_scan, scan)) {
        scan.detach();
        _settleAction(waitSeq, 'failed', formatted);
        return;
      }
      if (!_scanTerminal) {
        final isTimeout = error is BlengOperationException &&
            (error.failure.code == 'bleng.timeout' ||
                (error.failure.domain == FailureDomain.input &&
                    error.failure.code == 'invalid_timeout'));
        if (!isTimeout &&
            _scanStop == null &&
            !_scanStopPending &&
            !_scanPullPending) {
          scan.detach();
          _scan = null;
          _scanTerminal = true;
        }
        if (_scanStop == null && !_scanStopPending) {
          scanPhase = 'failed';
        }
        scanError = formatted;
      }
      _settleAction(waitSeq, 'failed', formatted);
    } finally {
      if (epoch == _sessionEpoch && identical(_scan, scan)) {
        _scanStartPending = false;
        _emit();
      } else if (epoch == _sessionEpoch && _scan == null) {
        _scanStartPending = false;
        _emit();
      }
    }
  }

  Future<void> pullNextScanEvent() async {
    final scan = _scan;
    if (scan == null || _scanPullPending || _scanTerminal || !_validTimeout()) {
      return;
    }
    final epoch = _sessionEpoch;
    _scanPullPending = true;
    final seq = _beginAction('scan-pull');
    try {
      final next = await scan.nextEvent(_parsedTimeout());
      final alive = epoch == _sessionEpoch && identical(_scan, scan);
      switch (next) {
        case BlengScanAdvertisement():
          if (alive && !_scanTerminal) {
            latestAd = next;
            scanLatestText = _formatAdvertisementSummary(next);
            _selectedPeripheral = next.peripheral;
            scanTotal += 1;
            if (scanPhase == 'running') {
              scanError = null;
            }
          }
          _settleAction(seq, 'succeeded');
        case BlengScanEnded(:final end):
          final detail = end.failure != null
              ? formatFailureText(end.failure!)
              : (end.reason == BlengEndReason.failed
                  ? 'Scan ended: failed (no failure details reported)'
                  : null);
          if (alive && !_scanTerminal) {
            _scanTerminal = true;
            scanEnded = end.reason.name;
            scanError = detail;
            scanPhase = switch (end.reason) {
              BlengEndReason.ownerClosed => 'ownerClosed',
              BlengEndReason.failed => 'failed',
              BlengEndReason.requested => detail != null ? 'failed' : 'stopped',
              _ => detail != null ? 'failed' : 'ended',
            };
          }
          _settleAction(
            seq,
            detail == null ? 'succeeded' : 'failed',
            detail ?? 'ended: ${end.reason.name}',
          );
      }
    } catch (error) {
      final formatted = _formatError(error);
      final isTimeout = error is BlengOperationException &&
          error.failure.code == 'bleng.timeout';
      if (epoch == _sessionEpoch && identical(_scan, scan) && !_scanTerminal) {
        if (_scanStopPending) {
          scanPhase = 'stopPending';
        } else if (!isTimeout || scanPhase != 'running') {
          scanPhase = 'failed';
        }
        scanError = formatted;
      }
      _settleAction(seq, 'failed', formatted);
    } finally {
      if (epoch == _sessionEpoch && identical(_scan, scan)) {
        _scanPullPending = false;
        _emit();
      }
    }
  }

  Future<void> stopScan() async {
    final scan = _scan;
    if (scan == null || _scanStopPending || _scanTerminal || !_validTimeout()) {
      return;
    }
    final epoch = _sessionEpoch;
    _scanStopPending = true;
    scanPhase = 'stopPending';
    final seq = _beginAction('scan-stop');
    try {
      final stop = scan.beginStop();
      _scanStop = stop;
      await stop.wait(_parsedTimeout());
      if (epoch == _sessionEpoch && identical(_scan, scan) && !_scanTerminal) {
        _scanTerminal = true;
        scanPhase = 'stopped';
        scanError = null;
      }
      _settleAction(seq, 'succeeded');
    } catch (error) {
      final formatted = _formatError(error);
      if (epoch == _sessionEpoch && identical(_scan, scan) && !_scanTerminal) {
        scanPhase = 'failed';
        scanError = formatted;
      }
      _settleAction(seq, 'failed', formatted);
    } finally {
      if (epoch == _sessionEpoch && identical(_scan, scan)) {
        _scanStopPending = false;
        _emit();
      }
    }
  }

  Future<void> cancelScanStart() async {
    final scan = _scan;
    if (scan == null || _scanTerminal || _cancelScanStartPending) return;
    final epoch = _sessionEpoch;
    final wasStartPending = _scanStartPending;
    _cancelScanStartPending = true;
    final seq = _beginAction('scan-cancel-start');
    try {
      final outcome = await scan.cancelStart();
      _settleAction(seq, 'succeeded', outcome.name);
    } catch (error) {
      final formatted = _formatError(error);
      if (epoch == _sessionEpoch &&
          identical(_scan, scan) &&
          !_scanTerminal &&
          !(wasStartPending && !_scanStartPending && scanPhase == 'running')) {
        scanError = formatted;
      }
      _settleAction(seq, 'failed', formatted);
    } finally {
      if (epoch == _sessionEpoch && identical(_scan, scan)) {
        _cancelScanStartPending = false;
        _emit();
      }
    }
  }

  Future<void> cancelScanStop() async {
    final stop = _scanStop;
    final scan = _scan;
    if (stop == null || _scanTerminal || _cancelScanStopPending) return;
    final epoch = _sessionEpoch;
    _cancelScanStopPending = true;
    final seq = _beginAction('scan-cancel-stop');
    try {
      final outcome = await stop.cancel();
      _settleAction(seq, 'succeeded', outcome.name);
    } catch (error) {
      final formatted = _formatError(error);
      if (epoch == _sessionEpoch &&
          identical(_scan, scan) &&
          identical(_scanStop, stop) &&
          !_scanTerminal) {
        scanError = formatted;
      }
      _settleAction(seq, 'failed', formatted);
    } finally {
      if (epoch == _sessionEpoch && identical(_scan, scan)) {
        _cancelScanStopPending = false;
        _emit();
      }
    }
  }

  Future<void> connectSelected({bool autoConnect = false}) async {
    final peripheral = _selectedPeripheral;
    if (peripheral == null || !_validTimeout()) return;
    if (_connectPending ||
        _autoPending ||
        _connection != null ||
        _disconnectPending ||
        linkState == 'connected' ||
        linkState == 'disconnecting') {
      return;
    }
    final epoch = _sessionEpoch;
    final runEpoch = _runEpoch;
    _connectPending = true;
    if (autoConnect) _autoPending = true;
    final action = autoConnect ? 'auto-connect' : 'connect';
    final submitSeq = _beginAction(action);
    try {
      late final BlengOperation<BlengConnection> connectOp;
      try {
        connectOp = autoConnect
            ? peripheral.beginAutoConnect()
            : peripheral.beginConnect();
      } catch (error) {
        final formatted = _formatError(error);
        scanError = formatted;
        if (autoConnect) {
          autoPhase = error is BlengOperationException &&
                  isNotSupportedCode(error.failure.code)
              ? 'unsupported'
              : 'failed';
        }
        linkState = runStatusNone;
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
        final isCurrent = epoch == _sessionEpoch &&
            runEpoch == _runEpoch &&
            identical(_connect, connectOp);
        if (identical(_connect, connectOp)) {
          _connect = null;
        }
        if (!isCurrent) {
          // Disconnect the orphaned connection so a late connect after run/session reset does not
          // leak an active radio link.
          try {
            unawaited(
              connection
                  .beginDisconnect()
                  .wait(const Duration(seconds: 2))
                  .catchError((_) {}),
            );
          } catch (_) {}
          _settleAction(waitSeq, 'succeeded');
          return;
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
      } catch (error) {
        final isCurrent = epoch == _sessionEpoch &&
            runEpoch == _runEpoch &&
            identical(_connect, connectOp);
        if (identical(_connect, connectOp)) {
          _connect = null;
        }
        final formatted = _formatError(error);
        if (!isCurrent) {
          _settleAction(waitSeq, 'failed', formatted);
          return;
        }
        scanError = formatted;
        if (autoConnect) {
          autoPhase = error is BlengOperationException &&
                  isNotSupportedCode(error.failure.code)
              ? 'unsupported'
              : 'failed';
        }
        linkState = runStatusNone;
        _settleAction(waitSeq, 'failed', formatted);
      }
    } finally {
      if (epoch == _sessionEpoch && runEpoch == _runEpoch) {
        _connectPending = false;
        if (autoConnect) {
          _autoPending = false;
        }
        _emit();
      }
    }
  }

  void _settleLinkEnd(String by, [String? message]) {
    if (linkState == 'disconnected') return;
    _linkEpoch += 1;
    _gattEpoch += 1;
    final carriedSubscription =
        _subscription != null && notifyPhase != 'ended';
    _connection = null;
    _gattSession = null;
    _gattSessionToken = null;
    gattPhase = runStatusNone;
    _discoverToken = null;
    _discoverPending = false;
    _disconnectPending = false;
    _reads.clear();
    gattReadPhase = runStatusNone;
    _gattPending = false;
    _rssiPending = false;
    _cancelReadPending = false;
    _linkFactPending = false;
    _descriptorPending = false;
    _bondPending = false;
    _subscription?.detach();
    _subscription = null;
    _notifyPending = false;
    if (mtuPhase == 'pending') mtuPhase = runStatusNone;
    if (mtuRequestPhase == 'pending') mtuRequestPhase = runStatusNone;
    if (phyPhase == 'pending') phyPhase = runStatusNone;
    if (phyRequestPhase == 'pending') phyRequestPhase = runStatusNone;
    if (priorityPhase == 'pending') priorityPhase = runStatusNone;
    if (refreshPhase == 'pending') refreshPhase = runStatusNone;
    if (descriptorPhase == 'pending') descriptorPhase = runStatusNone;
    if (descriptorWritePhase == 'pending') descriptorWritePhase = runStatusNone;
    if (bondPhase == 'creating' || bondPhase == 'removing') {
      bondPhase = runStatusNone;
    }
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

  static const int _maxEarlyTimeouts = 3;

  Future<void> _watchConnectionEnd(BlengConnection connection) async {
    const budget = Duration(hours: 24);
    var earlyTimeouts = 0;
    while (identical(_connection, connection)) {
      final timer = Stopwatch()..start();
      try {
        final end = await connection.awaitEnd(budget);
        if (!identical(_connection, connection)) return;
        _settleLinkEnd(
          end.reason.name,
          end.failure != null ? formatFailureText(end.failure!) : null,
        );
        _emit();
        return;
      } catch (error) {
        if (!identical(_connection, connection)) return;
        final isTimeout = error is BlengOperationException &&
            (error.isTimeout || error.failure.code == 'timeout');
        if (isTimeout) {
          if (timer.elapsedMilliseconds < budget.inMilliseconds ~/ 2) {
            earlyTimeouts += 1;
            if (earlyTimeouts < _maxEarlyTimeouts) {
              continue;
            }
          } else {
            earlyTimeouts = 0;
            continue;
          }
        }
        scanError = _formatError(error);
        _emit();
        return;
      }
    }
  }

  Future<void> cancelConnect() async {
    final connect = _connect;
    if (connect == null || _cancelConnectPending) return;
    final epoch = _sessionEpoch;
    final runEpoch = _runEpoch;
    _cancelConnectPending = true;
    final seq = _beginAction('cancel-connect');
    try {
      final outcome = await connect.cancel();
      _settleAction(seq, 'succeeded', outcome.name);
    } catch (error) {
      final formatted = _formatError(error);
      if (epoch == _sessionEpoch &&
          runEpoch == _runEpoch &&
          identical(_connect, connect)) {
        scanError = formatted;
      }
      _settleAction(seq, 'failed', formatted);
    } finally {
      if (epoch == _sessionEpoch && runEpoch == _runEpoch) {
        _cancelConnectPending = false;
        _emit();
      }
    }
  }

  Future<void> disconnect() async {
    final conn = _connection;
    if (conn == null ||
        _disconnectPending ||
        linkState != 'connected' ||
        !_validTimeout()) {
      return;
    }
    final linkEpoch = _linkEpoch;
    _disconnectPending = true;
    linkState = 'disconnecting';
    final submitSeq = _beginAction('disconnect');
    try {
      late final BlengOperation<void> op;
      try {
        op = conn.beginDisconnect();
      } catch (error) {
        final formatted = _formatError(error);
        if (linkEpoch == _linkEpoch && identical(_connection, conn)) {
          linkState = 'connected';
          scanError = formatted;
        }
        _settleAction(submitSeq, 'failed', formatted);
        return;
      }
      scanError = null;
      _settleAction(submitSeq, 'succeeded');
      final waitSeq = _beginAction('disconnect-wait');
      try {
        await op.wait(_parsedTimeout());
        if (linkEpoch == _linkEpoch && identical(_connection, conn)) {
          _settleLinkEnd(BlengEndReason.requested.name);
          scanError = null;
        }
        _settleAction(waitSeq, 'succeeded');
      } catch (error) {
        final formatted = _formatError(error);
        if (linkEpoch == _linkEpoch && identical(_connection, conn)) {
          if (linkState == 'disconnecting') {
            linkState = 'connected';
          }
          scanError = formatted;
        }
        _settleAction(waitSeq, 'failed', formatted);
      }
    } finally {
      if (linkEpoch == _linkEpoch && identical(_connection, conn)) {
        _disconnectPending = false;
        _emit();
      }
    }
  }

  Future<void> discoverGatt() async {
    final conn = _connection;
    if (conn == null ||
        _discoverPending ||
        _gattPending ||
        linkState != 'connected' ||
        !_validTimeout()) {
      return;
    }
    final linkEpoch = _linkEpoch;
    final token = Object();
    _discoverToken = token;
    _discoverPending = true;
    gattPhase = 'discovering';
    gattErrorText = null;
    final submitSeq = _beginAction('gatt-discover');
    try {
      late final BlengOperation<BlengGattSession> op;
      try {
        op = conn.beginDiscoverGatt();
      } catch (error) {
        final formatted = _formatError(error);
        if (linkEpoch == _linkEpoch && identical(_discoverToken, token)) {
          gattPhase = 'failed';
          gattErrorText = formatted;
        }
        _settleAction(submitSeq, 'failed', formatted);
        return;
      }
      _settleAction(submitSeq, 'succeeded');
      final waitSeq = _beginAction('gatt-discover-wait');
      try {
        final session = await op.wait(_parsedTimeout());
        if (linkEpoch == _linkEpoch &&
            identical(_connection, conn) &&
            identical(_discoverToken, token)) {
          _invalidateGattState(clearPhase: false);
          _gattSession = session;
          _gattSessionToken = Object();
          gattPhase = 'ready';
          gattErrorText = null;
          final gattEpoch = _gattEpoch;
          unawaited(_observeGattInvalidation(linkEpoch, gattEpoch, conn, session));
        }
        _settleAction(waitSeq, 'succeeded');
      } catch (error) {
        final formatted = _formatError(error);
        if (linkEpoch == _linkEpoch &&
            identical(_connection, conn) &&
            identical(_discoverToken, token)) {
          gattPhase = 'failed';
          gattErrorText = formatted;
        }
        _settleAction(waitSeq, 'failed', formatted);
      }
    } finally {
      if (linkEpoch == _linkEpoch && identical(_discoverToken, token)) {
        _discoverToken = null;
        _discoverPending = false;
        _emit();
      }
    }
  }

  Future<void> _observeGattInvalidation(
    int linkEpoch,
    int gattEpoch,
    BlengConnection conn,
    BlengGattSession session,
  ) async {
    const budget = Duration(seconds: 30);
    var earlyTimeouts = 0;
    while (linkEpoch == _linkEpoch &&
        gattEpoch == _gattEpoch &&
        identical(_connection, conn) &&
        identical(_gattSession, session)) {
      final timer = Stopwatch()..start();
      try {
        await session.awaitInvalidated(budget);
        if (linkEpoch == _linkEpoch &&
            gattEpoch == _gattEpoch &&
            identical(_connection, conn) &&
            identical(_gattSession, session)) {
          _invalidateGattState(clearPhase: _discoverToken == null);
          _emit();
        }
        return;
      } catch (error) {
        if (linkEpoch != _linkEpoch ||
            gattEpoch != _gattEpoch ||
            !identical(_connection, conn) ||
            !identical(_gattSession, session)) {
          return;
        }
        final isTimeout =
            error is BlengOperationException && error.failure.code == 'bleng.timeout';
        if (isTimeout) {
          if (timer.elapsedMilliseconds < budget.inMilliseconds ~/ 2) {
            earlyTimeouts += 1;
            if (earlyTimeouts < _maxEarlyTimeouts) {
              continue;
            }
          } else {
            earlyTimeouts = 0;
            continue;
          }
        }
        // Observation loss leaves the discovered topology unverified: withdraw GATT addresses
        // and surface the failure instead of continuing to report `gatt=ready`, while keeping
        // any live subscription handle available for explicit disable.
        final formatted = _formatError(error);
        final hadSub = _subscription != null && notifyPhase != 'ended';
        _invalidateGattState(
          clearPhase: false,
          preserveSubscription: hadSub,
          preserveSessionToken: true,
        );
        gattPhase = _discoverToken != null ? 'discovering' : 'failed';
        gattErrorText = formatted;
        if (hadSub) {
          _unverifiedNotification = true;
          notifyPhase = 'unverified';
          notifyError = formatted;
        }
        _emit();
        return;
      }
    }
  }

  Future<void> readGatt() async {
    final entry = _resolveGattTarget().entry;
    if (_connection == null ||
        linkState != 'connected' ||
        entry == null ||
        !entry.properties.readable ||
        _gattPending ||
        _discoverPending ||
        !_validTimeout()) {
      return;
    }
    final linkEpoch = _linkEpoch;
    final gattEpoch = _gattEpoch;
    _gattPending = true;
    gattErrorText = null;
    gattResultText = null;
    gattCancelText = null;
    final submitSeq = _beginAction('gatt-read');
    late final BlengOperation<Uint8List> op;
    try {
      op = entry.beginRead();
    } catch (error) {
      _gattPending = false;
      final formatted = _formatError(error);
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
      if (linkEpoch == _linkEpoch && gattEpoch == _gattEpoch) {
        gattResultText = '${entry.uuid}: ${formatBinaryBytes(value)}';
        gattReadPhase = 'done';
        gattErrorText = null;
      }
      _settleAction(waitSeq, 'succeeded');
    } catch (error) {
      final formatted = _formatError(error);
      if (linkEpoch == _linkEpoch && gattEpoch == _gattEpoch) {
        final cancelled = error is BlengOperationException &&
            error.failure.domain == FailureDomain.operation &&
            error.failure.code == cancelledCode &&
            outstanding.cancelRequested;
        if (cancelled) {
          gattReadPhase = 'cancelled';
          gattCancelText = formatted;
          gattErrorText = null;
        } else {
          gattReadPhase = 'failed';
          gattErrorText = formatted;
        }
      }
      _settleAction(waitSeq, 'failed', formatted);
    } finally {
      if (linkEpoch == _linkEpoch && gattEpoch == _gattEpoch) {
        _reads.remove(outstanding);
        gattReadTotal += 1;
        _emit();
      }
    }
  }

  Future<void> cancelGattRead() async {
    if (_reads.isEmpty || _cancelReadPending) return;
    final linkEpoch = _linkEpoch;
    final gattEpoch = _gattEpoch;
    final target = _reads.last;
    _cancelReadPending = true;
    target.cancelRequested = true;
    final seq = _beginAction('gatt-read-cancel');
    try {
      final outcome = await target.capability.cancel();
      _settleAction(seq, 'succeeded', outcome.name);
    } catch (error) {
      final formatted = _formatError(error);
      if (linkEpoch == _linkEpoch &&
          gattEpoch == _gattEpoch &&
          _reads.contains(target)) {
        gattErrorText = formatted;
      }
      _settleAction(seq, 'failed', formatted);
    } finally {
      if (linkEpoch == _linkEpoch && gattEpoch == _gattEpoch) {
        _cancelReadPending = false;
        _emit();
      }
    }
  }

  Future<void> writeGatt({WriteType? explicitType}) async {
    final entry = _resolveGattTarget().entry;
    if (_connection == null ||
        linkState != 'connected' ||
        entry == null ||
        _gattPending ||
        _discoverPending ||
        !_validTimeout()) {
      return;
    }
    if (!entry.properties.writableWithResponse &&
        !entry.properties.writableWithoutResponse) {
      return;
    }
    final writeType = explicitType ??
        (entry.properties.writableWithResponse
            ? WriteType.withResponse
            : WriteType.withoutResponse);
    if (writeType == WriteType.withoutResponse &&
        !entry.properties.writableWithoutResponse) {
      return;
    }
    final linkEpoch = _linkEpoch;
    final gattEpoch = _gattEpoch;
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
      } catch (error) {
        final formatted = _formatError(error);
        gattErrorText = formatted;
        _settleAction(submitSeq, 'failed', formatted);
        return;
      }
      _settleAction(submitSeq, 'succeeded');
      final waitSeq = _beginAction(waitAction);
      try {
        await op.wait(_parsedTimeout());
        if (linkEpoch == _linkEpoch && gattEpoch == _gattEpoch) {
          gattResultText =
              '${entry.uuid}: wrote ${payloadBytes.length} bytes (${writeType.name})';
          gattErrorText = null;
        }
        _settleAction(waitSeq, 'succeeded');
      } catch (error) {
        final formatted = _formatError(error);
        if (linkEpoch == _linkEpoch && gattEpoch == _gattEpoch) {
          gattErrorText = formatted;
        }
        _settleAction(waitSeq, 'failed', formatted);
      }
    } finally {
      if (linkEpoch == _linkEpoch && gattEpoch == _gattEpoch) {
        _gattPending = false;
        _emit();
      }
    }
  }

  Future<void> subscribeNotifications() async {
    final entry = _resolveGattTarget().entry;
    if (_connection == null ||
        linkState != 'connected' ||
        entry == null ||
        (!entry.properties.notifiable && !entry.properties.indicatable) ||
        _notifyPending ||
        _discoverPending ||
        !_validTimeout()) {
      return;
    }
    final linkEpoch = _linkEpoch;
    final gattEpoch = _gattEpoch;
    final props = entry.properties;
    final requestMode = props.notifiable
        ? NotificationModeRequest.requireNotification
        : (props.indicatable
            ? NotificationModeRequest.requireIndication
            : NotificationModeRequest.platformDefault);
    _notifyPending = true;
    notifyPhase = 'enabling';
    notifyError = null;
    _unverifiedNotification = false;
    final submitSeq = _beginAction('notify-enable');
    BlengSubscription? sub;
    try {
      try {
        sub = entry.beginSubscription(requestMode);
      } catch (error) {
        final formatted = _formatError(error);
        notifyPhase = 'failed';
        notifyError = formatted;
        _settleAction(submitSeq, 'failed', formatted);
        return;
      }
      _subscription?.detach();
      _subscription = sub;
      _settleAction(submitSeq, 'succeeded');
      final waitSeq = _beginAction('notify-enable-wait');
      try {
        final mode = await sub.waitUntilEnabled(_parsedTimeout());
        if (linkEpoch != _linkEpoch || !identical(_subscription, sub)) {
          sub.detach();
          _settleAction(waitSeq, 'succeeded');
          return;
        }
        if (gattEpoch != _gattEpoch) {
          // GATT observation was lost while enabling, preserving `_subscription` in `'unverified'`
          // so the user retains disable authority without detaching the live CCCD.
          notifyMode = mode?.name;
          _settleAction(waitSeq, 'succeeded');
          return;
        }
        notifyPhase = 'subscribed';
        notifyMode = mode?.name;
        _settleAction(waitSeq, 'succeeded');
      } catch (error) {
        unawaited(
          sub.cancelEnable().catchError((_) => CancelOutcome.notInFlight),
        );
        sub.detach();
        final wasActive = identical(_subscription, sub);
        if (wasActive) {
          _subscription = null;
        }
        final formatted = _formatError(error);
        if (linkEpoch == _linkEpoch && (gattEpoch == _gattEpoch || wasActive)) {
          notifyPhase = 'failed';
          notifyError = formatted;
        }
        _settleAction(waitSeq, 'failed', formatted);
      }
    } finally {
      if (linkEpoch == _linkEpoch &&
          (gattEpoch == _gattEpoch ||
              (sub != null && identical(_subscription, sub)) ||
              _subscription == null)) {
        _notifyPending = false;
        _emit();
      }
    }
  }

  Future<void> pullNotification() async {
    final sub = _subscription;
    if (_connection == null ||
        linkState != 'connected' ||
        sub == null ||
        _gattSession == null ||
        _notifyPending ||
        notifyPhase == 'ended' ||
        !_validTimeout()) {
      return;
    }
    final linkEpoch = _linkEpoch;
    final gattEpoch = _gattEpoch;
    _notifyPending = true;
    final seq = _beginAction('notify-pull');
    try {
      final next = await sub.nextEvent(_parsedTimeout());
      final subAlive =
          linkEpoch == _linkEpoch && identical(_subscription, sub);
      final gattAlive = subAlive && gattEpoch == _gattEpoch;
      switch (next) {
        case BlengSubscriptionValue(:final value):
          if (gattAlive) {
            notifyTotal += 1;
            notifyLatestText = formatBinaryBytes(value);
            notifyError = null;
            if (_unverifiedNotification && _gattSession != null) {
              _unverifiedNotification = false;
              notifyPhase = 'subscribed';
            }
          }
          _settleAction(seq, 'succeeded');
        case BlengSubscriptionEnded(:final end):
          if (subAlive) {
            if (end.reason == BlengEndReason.gattInvalidated) {
              _invalidateGattState(clearPhase: _discoverToken == null);
            } else {
              sub.detach();
              _subscription = null;
              _unverifiedNotification = false;
              notifyPhase = 'ended';
              notifyError = null;
            }
          }
          _settleAction(seq, 'succeeded', 'ended: ${end.reason.name}');
      }
    } catch (error) {
      final formatted = _formatError(error);
      if (linkEpoch == _linkEpoch && identical(_subscription, sub)) {
        notifyError = formatted;
      }
      _settleAction(seq, 'failed', formatted);
    } finally {
      if (linkEpoch == _linkEpoch &&
          (identical(_subscription, sub) || _subscription == null)) {
        _notifyPending = false;
        _emit();
      }
    }
  }

  Future<void> disableNotifications() async {
    final sub = _subscription;
    if (sub == null ||
        _connection == null ||
        linkState != 'connected' ||
        _notifyPending ||
        notifyPhase == 'ended' ||
        notifyPhase == 'enabling' ||
        !_validTimeout()) {
      return;
    }
    final linkEpoch = _linkEpoch;
    _notifyPending = true;
    final submitSeq = _beginAction('notify-disable');
    try {
      late final BlengOperation<void> op;
      try {
        op = sub.beginDisable();
      } catch (error) {
        final formatted = _formatError(error);
        if (linkEpoch == _linkEpoch && identical(_subscription, sub)) {
          notifyError = formatted;
        }
        _settleAction(submitSeq, 'failed', formatted);
        return;
      }
      _settleAction(submitSeq, 'succeeded');
      final waitSeq = _beginAction('notify-disable-wait');
      try {
        await op.wait(_parsedTimeout());
        if (linkEpoch == _linkEpoch && identical(_subscription, sub)) {
          sub.detach();
          _subscription = null;
          _unverifiedNotification = false;
          notifyPhase = 'ended';
          notifyError = null;
        }
        _settleAction(waitSeq, 'succeeded');
      } catch (error) {
        final formatted = _formatError(error);
        if (linkEpoch == _linkEpoch && identical(_subscription, sub)) {
          _unverifiedNotification = true;
          notifyPhase = 'unverified';
          notifyError = formatted;
        }
        _settleAction(waitSeq, 'failed', formatted);
      }
    } finally {
      if (linkEpoch == _linkEpoch &&
          (identical(_subscription, sub) || _subscription == null)) {
        _notifyPending = false;
        _emit();
      }
    }
  }

  Future<void> readRssi() async {
    final conn = _connection;
    if (conn == null ||
        _rssiPending ||
        linkState != 'connected' ||
        !_validTimeout()) {
      return;
    }
    final linkEpoch = _linkEpoch;
    _rssiPending = true;
    final seq = _beginAction('rssi');
    try {
      final rssi = await conn.beginReadRssi().wait(_parsedTimeout());
      if (linkEpoch == _linkEpoch && identical(_connection, conn)) {
        rssiText = '$rssi dBm';
        rssiError = null;
      }
      _settleAction(seq, 'succeeded');
    } catch (error) {
      final formatted = _formatError(error);
      if (linkEpoch == _linkEpoch && identical(_connection, conn)) {
        rssiError = formatted;
      }
      _settleAction(seq, 'failed', formatted);
    } finally {
      if (linkEpoch == _linkEpoch && identical(_connection, conn)) {
        _rssiPending = false;
        _emit();
      }
    }
  }

  Future<void> _runTwoPhase<O, T>({
    required String action,
    required bool Function() isAlive,
    required O Function() submit,
    required Future<T> Function(O op, Duration timeout) wait,
    required void Function(T value) onSuccess,
    required void Function(String phase, String formatted) onFailure,
  }) async {
    final submitSeq = _beginAction(action);
    late final O op;
    try {
      op = submit();
    } catch (error) {
      final formatted = _formatError(error);
      final phase = error is BlengOperationException &&
              isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      onFailure(phase, formatted);
      _settleAction(submitSeq, 'failed', formatted);
      return;
    }
    _settleAction(submitSeq, 'succeeded');
    final waitSeq = _beginAction('$action-wait');
    try {
      final value = await wait(op, _parsedTimeout());
      if (isAlive()) {
        onSuccess(value);
      }
      _settleAction(waitSeq, 'succeeded');
    } catch (error) {
      final formatted = _formatError(error);
      if (isAlive()) {
        final phase = error is BlengOperationException &&
                isNotSupportedCode(error.failure.code)
            ? 'unsupported'
            : 'failed';
        onFailure(phase, formatted);
      }
      _settleAction(waitSeq, 'failed', formatted);
    }
  }

  void _recordMtuInfo(MtuInfo info) {
    final wr = info.maximumWriteWithResponse;
    final wnr = info.maximumWriteWithoutResponse;
    if (wr != null || wnr != null) {
      mtuValue = '${wr ?? 'none'}/${wnr ?? 'none'}';
    }
  }

  Future<void> queryMtu() async {
    final conn = _connection;
    if (conn == null ||
        _linkFactPending ||
        linkState != 'connected' ||
        !_validTimeout()) {
      return;
    }
    final linkEpoch = _linkEpoch;
    _linkFactPending = true;
    mtuPhase = 'pending';
    scanError = null;
    try {
      await _runTwoPhase<BlengOperation<MtuInfo>, MtuInfo>(
        action: 'mtu-query',
        isAlive: () => linkEpoch == _linkEpoch && identical(_connection, conn),
        submit: conn.beginQueryMtu,
        wait: (op, timeout) => op.wait(timeout),
        onSuccess: (info) {
          mtuPhase = 'done';
          mtuQueryTotal += 1;
          scanError = null;
          _recordMtuInfo(info);
        },
        onFailure: (phase, formatted) {
          mtuPhase = phase;
          mtuQueryTotal += 1;
          scanError = formatted;
        },
      );
    } finally {
      if (linkEpoch == _linkEpoch && identical(_connection, conn)) {
        _linkFactPending = false;
        _emit();
      }
    }
  }

  Future<void> requestMtu() async {
    final conn = _connection;
    if (conn == null ||
        _linkFactPending ||
        linkState != 'connected' ||
        !_validTimeout()) {
      return;
    }
    final linkEpoch = _linkEpoch;
    _linkFactPending = true;
    mtuRequestPhase = 'pending';
    scanError = null;
    try {
      await _runTwoPhase<BlengOperation<MtuInfo>, MtuInfo>(
        action: 'mtu-request',
        isAlive: () => linkEpoch == _linkEpoch && identical(_connection, conn),
        submit: () => conn.beginRequestMtu(expectedMtu),
        wait: (op, timeout) => op.wait(timeout),
        onSuccess: (info) {
          mtuRequestPhase = 'done';
          scanError = null;
          _recordMtuInfo(info);
        },
        onFailure: (phase, formatted) {
          mtuRequestPhase = phase;
          scanError = formatted;
        },
      );
    } finally {
      if (linkEpoch == _linkEpoch && identical(_connection, conn)) {
        _linkFactPending = false;
        _emit();
      }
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
    if (conn == null ||
        _linkFactPending ||
        linkState != 'connected' ||
        !_validTimeout()) {
      return;
    }
    final linkEpoch = _linkEpoch;
    _linkFactPending = true;
    phyPhase = 'pending';
    scanError = null;
    try {
      await _runTwoPhase<BlengOperation<PhyInfo>, PhyInfo>(
        action: 'phy-query',
        isAlive: () => linkEpoch == _linkEpoch && identical(_connection, conn),
        submit: conn.beginQueryPhy,
        wait: (op, timeout) => op.wait(timeout),
        onSuccess: (info) {
          phyPhase = 'done';
          phyQueryTotal += 1;
          scanError = null;
          phyValue = '${_phyLabel(info.txPhy)}/${_phyLabel(info.rxPhy)}';
        },
        onFailure: (phase, formatted) {
          phyPhase = phase;
          phyQueryTotal += 1;
          scanError = formatted;
        },
      );
    } finally {
      if (linkEpoch == _linkEpoch && identical(_connection, conn)) {
        _linkFactPending = false;
        _emit();
      }
    }
  }

  Future<void> requestPhy() async {
    final conn = _connection;
    if (conn == null ||
        _linkFactPending ||
        linkState != 'connected' ||
        !_validTimeout()) {
      return;
    }
    final linkEpoch = _linkEpoch;
    _linkFactPending = true;
    phyRequestPhase = 'pending';
    scanError = null;
    try {
      await _runTwoPhase<BlengOperation<PhyInfo>, PhyInfo>(
        action: 'phy-request',
        isAlive: () => linkEpoch == _linkEpoch && identical(_connection, conn),
        submit: () {
          final le2m = PhyMask(le1m: false, le2m: true, leCoded: false);
          return conn.beginRequestPhy(
            PhyPreference(
              tx: le2m,
              rx: le2m,
              codedOption: CodedPhyOption.noPreferred,
            ),
          );
        },
        wait: (op, timeout) => op.wait(timeout),
        onSuccess: (info) {
          phyRequestPhase = 'done';
          scanError = null;
          phyValue = '${_phyLabel(info.txPhy)}/${_phyLabel(info.rxPhy)}';
        },
        onFailure: (phase, formatted) {
          phyRequestPhase = phase;
          scanError = formatted;
        },
      );
    } finally {
      if (linkEpoch == _linkEpoch && identical(_connection, conn)) {
        _linkFactPending = false;
        _emit();
      }
    }
  }

  Future<void> setPriorityHigh() async {
    final conn = _connection;
    if (conn == null ||
        _linkFactPending ||
        linkState != 'connected' ||
        !_validTimeout()) {
      return;
    }
    final linkEpoch = _linkEpoch;
    _linkFactPending = true;
    priorityPhase = 'pending';
    scanError = null;
    try {
      await _runTwoPhase<BlengOperation<void>, void>(
        action: 'priority',
        isAlive: () => linkEpoch == _linkEpoch && identical(_connection, conn),
        submit: () => conn.beginSetConnectionPriority(ConnectionPriority.high),
        wait: (op, timeout) => op.wait(timeout),
        onSuccess: (_) {
          priorityPhase = 'done';
          scanError = null;
        },
        onFailure: (phase, formatted) {
          priorityPhase = phase;
          scanError = formatted;
        },
      );
    } finally {
      if (linkEpoch == _linkEpoch && identical(_connection, conn)) {
        _linkFactPending = false;
        _emit();
      }
    }
  }

  Future<void> refreshGattCache() async {
    final conn = _connection;
    if (conn == null ||
        _linkFactPending ||
        linkState != 'connected' ||
        !_validTimeout()) {
      return;
    }
    final linkEpoch = _linkEpoch;
    final sessionToken = _gattSessionToken;
    final discoverToken = _discoverToken;
    _linkFactPending = true;
    refreshPhase = 'pending';
    scanError = null;
    try {
      await _runTwoPhase<BlengOperation<void>, void>(
        action: 'refresh',
        isAlive: () => linkEpoch == _linkEpoch && identical(_connection, conn),
        submit: conn.beginGattCacheRefresh,
        wait: (op, timeout) => op.wait(timeout),
        onSuccess: (_) {
          refreshPhase = 'done';
          if (discoverToken != null && identical(_discoverToken, discoverToken)) {
            _discoverToken = null;
            _discoverPending = false;
          }
          if (identical(_gattSessionToken, sessionToken)) {
            _invalidateGattState(clearPhase: _discoverToken == null);
          }
          scanError = null;
        },
        onFailure: (phase, formatted) {
          refreshPhase = phase;
          scanError = formatted;
        },
      );
    } finally {
      if (linkEpoch == _linkEpoch && identical(_connection, conn)) {
        _linkFactPending = false;
        _emit();
      }
    }
  }

  Future<void> readDescriptor() async {
    final conn = _connection;
    if (conn == null ||
        linkState != 'connected' ||
        _descriptorPending ||
        !_validTimeout()) {
      return;
    }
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
    final linkEpoch = _linkEpoch;
    final gattEpoch = _gattEpoch;
    _descriptorPending = true;
    descriptorPhase = 'pending';
    scanError = null;
    try {
      await _runTwoPhase<BlengOperation<Uint8List>, Uint8List>(
        action: 'descriptor-read',
        isAlive: () =>
            linkEpoch == _linkEpoch &&
            gattEpoch == _gattEpoch &&
            identical(_connection, conn),
        submit: desc.beginRead,
        wait: (op, timeout) => op.wait(timeout),
        onSuccess: (value) {
          descriptorPhase = 'done';
          descriptorReadTotal += 1;
          descriptorValue = formatPlainHex(value);
          scanError = null;
        },
        onFailure: (phase, formatted) {
          descriptorPhase = phase;
          descriptorReadTotal += 1;
          scanError = formatted;
        },
      );
    } finally {
      if (linkEpoch == _linkEpoch && gattEpoch == _gattEpoch) {
        _descriptorPending = false;
        _emit();
      }
    }
  }

  bool _isCccdTarget() {
    final raw = descriptorTargetText.trim().toLowerCase();
    final canonicalCccd = _normalizeDescriptorUuid(cccdUuid);
    return _normalizeDescriptorUuid(raw.isEmpty ? canonicalCccd : raw) ==
        canonicalCccd;
  }

  Uint8List? _descriptorWriteBytes() {
    if (!_isCccdTarget()) {
      if (gattWriteValueText.isEmpty) return null;
      return Uint8List.fromList(utf8.encode(gattWriteValueText));
    }
    final value = descriptorValue;
    if (value == null) return null;
    return parseHexPayload(value);
  }

  Future<void> writeDescriptor() async {
    final conn = _connection;
    if (conn == null ||
        linkState != 'connected' ||
        _descriptorPending ||
        !_validTimeout()) {
      return;
    }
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
    final linkEpoch = _linkEpoch;
    final gattEpoch = _gattEpoch;
    _descriptorPending = true;
    descriptorWritePhase = 'pending';
    scanError = null;
    try {
      await _runTwoPhase<BlengOperation<void>, void>(
        action: 'descriptor-write',
        isAlive: () =>
            linkEpoch == _linkEpoch &&
            gattEpoch == _gattEpoch &&
            identical(_connection, conn),
        submit: () => desc.beginWrite(bytes),
        wait: (op, timeout) => op.wait(timeout),
        onSuccess: (_) {
          descriptorWritePhase = 'done';
          scanError = null;
        },
        onFailure: (phase, formatted) {
          descriptorWritePhase = phase;
          scanError = formatted;
        },
      );
    } finally {
      if (linkEpoch == _linkEpoch && gattEpoch == _gattEpoch) {
        _descriptorPending = false;
        _emit();
      }
    }
  }

  Future<void> queryDevices(DeviceQueryKind kind) async {
    final central = _central;
    if (central == null ||
        sessionState != 'started' ||
        _devicesQueryPending ||
        !_validTimeout() ||
        (kind == DeviceQueryKind.connected &&
            (_connection == null || linkState != 'connected'))) {
      return;
    }
    final sessionEpoch = _sessionEpoch;
    final runEpoch = _runEpoch;
    _inventoryEpoch += 1;
    _devicesQueryPending = true;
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
    try {
      await _runTwoPhase<BlengOperation<List<DeviceRecord>>, List<DeviceRecord>>(
        action: 'devices-query',
        isAlive: () =>
            sessionEpoch == _sessionEpoch &&
            runEpoch == _runEpoch &&
            identical(_central, central),
        submit: () => central.beginDeviceQuery(kind, serviceUuids),
        wait: (op, timeout) => op.wait(timeout),
        onSuccess: (devices) {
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
        },
        onFailure: (phase, formatted) {
          devicesPhase = phase;
          scanError = formatted;
        },
      );
    } finally {
      if (sessionEpoch == _sessionEpoch && runEpoch == _runEpoch) {
        _devicesQueryPending = false;
        _emit();
      }
    }
  }

  void adoptSelectedPeripheral() {
    final central = _central;
    if (central == null ||
        sessionState != 'started' ||
        _deviceKeys.isEmpty ||
        !_validTimeout()) {
      return;
    }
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
    } catch (error) {
      final formatted = _formatError(error);
      adoptPhase = error is BlengOperationException &&
              isNotSupportedCode(error.failure.code)
          ? 'unsupported'
          : 'failed';
      scanError = formatted;
      _settleAction(seq, 'failed', formatted);
    }
  }

  Future<void> adoptPlatformId() async {
    final central = _central;
    if (central == null ||
        sessionState != 'started' ||
        _devicePlatformIds.isEmpty ||
        _adoptPlatformPending ||
        !_validTimeout()) {
      return;
    }
    final sessionEpoch = _sessionEpoch;
    final runEpoch = _runEpoch;
    final inventoryEpoch = _inventoryEpoch;
    _adoptPlatformPending = true;
    final peerKey = _selectedPeripheral?.key;
    final platformId =
        (peerKey != null ? _devicePlatformIds[peerKey] : null) ??
            _devicePlatformIds.values.first;
    _selectedPeripheral = null;
    platformAdoptPhase = 'pending';
    platformAdoptMatches = null;
    scanError = null;
    try {
      await _runTwoPhase<BlengOperation<BlengPeripheral>, BlengPeripheral>(
        action: 'adopt-platform',
        isAlive: () =>
            sessionEpoch == _sessionEpoch &&
            runEpoch == _runEpoch &&
            inventoryEpoch == _inventoryEpoch &&
            identical(_central, central),
        submit: () => central.beginAdoptPlatform(platformId),
        wait: (op, timeout) => op.wait(timeout),
        onSuccess: (peripheral) {
          platformAdoptMatches =
              peerKey == null ? null : peripheral.key == peerKey;
          _selectedPeripheral = peripheral;
          platformAdoptPhase = 'done';
          scanError = null;
        },
        onFailure: (phase, formatted) {
          platformAdoptPhase = phase;
          scanError = formatted;
        },
      );
    } finally {
      if (sessionEpoch == _sessionEpoch && runEpoch == _runEpoch) {
        _adoptPlatformPending = false;
        _emit();
      }
    }
  }

  Future<void> createBond() async {
    final conn = _connection;
    if (conn == null ||
        _bondPending ||
        linkState != 'connected' ||
        !_validTimeout()) {
      return;
    }
    final linkEpoch = _linkEpoch;
    _bondPending = true;
    bondPhase = 'creating';
    scanError = null;
    try {
      await _runTwoPhase<BlengBond, BondState>(
        action: 'create-bond',
        isAlive: () => linkEpoch == _linkEpoch && identical(_connection, conn),
        submit: conn.beginBond,
        wait: (bond, timeout) => bond.wait(timeout),
        onSuccess: (state) {
          bondPhase = state.name;
          scanError = null;
        },
        onFailure: (phase, formatted) {
          bondPhase = phase;
          scanError = formatted;
        },
      );
    } finally {
      if (linkEpoch == _linkEpoch && identical(_connection, conn)) {
        _bondPending = false;
        _emit();
      }
    }
  }

  Future<void> removeBond() async {
    final conn = _connection;
    if (conn == null ||
        _bondPending ||
        linkState != 'connected' ||
        !_validTimeout()) {
      return;
    }
    final linkEpoch = _linkEpoch;
    _bondPending = true;
    bondPhase = 'removing';
    scanError = null;
    try {
      await _runTwoPhase<BlengBond, BondState>(
        action: 'remove-bond',
        isAlive: () => linkEpoch == _linkEpoch && identical(_connection, conn),
        submit: conn.beginRemoveBond,
        wait: (bond, timeout) => bond.wait(timeout),
        onSuccess: (state) {
          bondPhase = state == BondState.none ? 'removed' : state.name;
          scanError = null;
        },
        onFailure: (phase, formatted) {
          bondPhase = phase;
          scanError = formatted;
        },
      );
    } finally {
      if (linkEpoch == _linkEpoch && identical(_connection, conn)) {
        _bondPending = false;
        _emit();
      }
    }
  }

  void _syncOptionalTextNode(String id, String? value) {
    if (value == null) {
      registry.unregisterNode(id);
    } else {
      registry.registerNode(id, HarnessNode(text: () => value));
    }
  }

  void _syncSnapshotNodes(AdapterSnapshot? snapshot, String prefix) {
    _syncOptionalTextNode(WorkbenchIds.adapterState(prefix), snapshot?.state.name);
    _syncOptionalTextNode(
      WorkbenchIds.scanAuthorization(prefix),
      snapshot?.scanAuthorization.name,
    );
    _syncOptionalTextNode(
      WorkbenchIds.connectionAuthorization(prefix),
      snapshot?.connectionAuthorization.name,
    );
    _syncOptionalTextNode(
      WorkbenchIds.adapterName(prefix),
      snapshot == null ? null : (snapshot.name ?? 'not reported'),
    );
  }

  void _syncDynamicNodes() {
    _syncOptionalTextNode(WorkbenchIds.error, sessionError);
    _syncOptionalTextNode(
      WorkbenchIds.retirementWarning,
      sessionState == 'closedWithError'
          ? 'Owner is closed, but cleanup failed. This is not resource-zero or a passed host gate.'
          : null,
    );
    _syncSnapshotNodes(page == 'Current run' ? adapterSnapshot : null, '');
    _syncSnapshotNodes(page == 'Evidence' ? evidenceSnapshot : null, 'evidence-');
    _syncOptionalTextNode(WorkbenchIds.scanLatest, scanLatestText);
    _syncOptionalTextNode(WorkbenchIds.notifyLatest, notifyLatestText);
    _syncOptionalTextNode(WorkbenchIds.gattResult, gattResultText);
    _syncOptionalTextNode(WorkbenchIds.gattError, gattErrorText);
    _syncOptionalTextNode(WorkbenchIds.gattCancel, gattCancelText);
    _syncOptionalTextNode(WorkbenchIds.rssiValue, rssiText);
    _syncOptionalTextNode(WorkbenchIds.rssiError, rssiError);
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
        disabled: () => !canStartSession,
        press: () => unawaited(startSession()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.closeSession,
      HarnessNode(
        disabled: () => !canCloseSession,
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
          if (gattTargetText != v) {
            gattTargetText = v;
            descriptorValue = null;
          }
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
          if (descriptorTargetText != v) {
            descriptorTargetText = v;
            descriptorValue = null;
          }
          _emit();
        },
      ),
    );

    // Controls
    registry.registerNode(
      WorkbenchIds.startScan,
      HarnessNode(
        disabled: () => !canStartScan,
        press: () => unawaited(startScan()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.nextScanEvent,
      HarnessNode(
        disabled: () => !canPullScan,
        press: () => unawaited(pullNextScanEvent()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.stopScan,
      HarnessNode(
        disabled: () => !canStopScan,
        press: () => unawaited(stopScan()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.cancelScanStart,
      HarnessNode(
        disabled: () => _scan == null || _scanTerminal || _cancelScanStartPending,
        press: () => unawaited(cancelScanStart()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.cancelScanStop,
      HarnessNode(
        disabled: () => _scanStop == null || _scanTerminal || _cancelScanStopPending,
        press: () => unawaited(cancelScanStop()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.connectPeripheral,
      HarnessNode(
        disabled: () =>
            !_validTimeout() ||
            _selectedPeripheral == null ||
            _connectPending ||
            _autoPending ||
            _connection != null ||
            _disconnectPending ||
            linkState == 'connected' ||
            linkState == 'disconnecting',
        press: () => unawaited(connectSelected()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.autoConnect,
      HarnessNode(
        disabled: () =>
            !_validTimeout() ||
            _selectedPeripheral == null ||
            _connectPending ||
            _autoPending ||
            _connection != null ||
            _disconnectPending ||
            linkState == 'connected' ||
            linkState == 'disconnecting',
        press: () => unawaited(connectSelected(autoConnect: true)),
      ),
    );
    registry.registerNode(
      WorkbenchIds.cancelConnect,
      HarnessNode(
        disabled: () => _connect == null || _cancelConnectPending,
        press: () => unawaited(cancelConnect()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.disconnectPeripheral,
      HarnessNode(
        disabled: () =>
            !_validTimeout() ||
            _connection == null ||
            linkState != 'connected' ||
            _disconnectPending,
        press: () => unawaited(disconnect()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.discoverGatt,
      HarnessNode(
        disabled: () =>
            !_validTimeout() ||
            _connection == null ||
            linkState != 'connected' ||
            _discoverPending ||
            _gattPending,
        press: () => unawaited(discoverGatt()),
      ),
    );
    bool isLinked() => _connection != null && linkState == 'connected' && _validTimeout();
    registry.registerNode(
      WorkbenchIds.gattRead,
      HarnessNode(
        disabled: () {
          final entry = _resolveGattTarget().entry;
          return !isLinked() ||
              entry == null ||
              !entry.properties.readable ||
              _gattPending ||
              _discoverPending;
        },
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
        disabled: () {
          final entry = _resolveGattTarget().entry;
          return !isLinked() ||
              entry == null ||
              (!entry.properties.writableWithResponse &&
                  !entry.properties.writableWithoutResponse) ||
              _gattPending ||
              _discoverPending;
        },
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
              _discoverPending ||
              !entry.properties.writableWithoutResponse;
        },
        press: () => unawaited(writeGatt(explicitType: WriteType.withoutResponse)),
      ),
    );
    registry.registerNode(
      WorkbenchIds.gattSubscribe,
      HarnessNode(
        disabled: () {
          final entry = _resolveGattTarget().entry;
          return !isLinked() ||
              entry == null ||
              (!entry.properties.notifiable && !entry.properties.indicatable) ||
              _notifyPending ||
              _discoverPending;
        },
        press: () => unawaited(subscribeNotifications()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.pullNotification,
      HarnessNode(
        disabled: () =>
            !isLinked() ||
            _gattSession == null ||
            _subscription == null ||
            _notifyPending ||
            notifyPhase == 'ended' ||
            !_validTimeout(),
        press: () => unawaited(pullNotification()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.disableNotifications,
      HarnessNode(
        disabled: () =>
            !isLinked() ||
            _subscription == null ||
            _notifyPending ||
            notifyPhase == 'ended' ||
            notifyPhase == 'enabling',
        press: () => unawaited(disableNotifications()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.readRssi,
      HarnessNode(
        disabled: () => !isLinked() || _rssiPending,
        press: () => unawaited(readRssi()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.mtuQuery,
      HarnessNode(
        disabled: () => !isLinked() || _linkFactPending,
        press: () => unawaited(queryMtu()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.mtuRequest,
      HarnessNode(
        disabled: () => !isLinked() || _linkFactPending,
        press: () => unawaited(requestMtu()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.phyQuery,
      HarnessNode(
        disabled: () => !isLinked() || _linkFactPending,
        press: () => unawaited(queryPhy()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.phyRequest,
      HarnessNode(
        disabled: () => !isLinked() || _linkFactPending,
        press: () => unawaited(requestPhy()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.priorityHigh,
      HarnessNode(
        disabled: () => !isLinked() || _linkFactPending,
        press: () => unawaited(setPriorityHigh()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.refreshGatt,
      HarnessNode(
        disabled: () => !isLinked() || _linkFactPending,
        press: () => unawaited(refreshGattCache()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.descriptorRead,
      HarnessNode(
        disabled: () =>
            !isLinked() ||
            _resolveGattTarget().entry == null ||
            _descriptorPending,
        press: () => unawaited(readDescriptor()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.descriptorWrite,
      HarnessNode(
        disabled: () =>
            !isLinked() ||
            _resolveGattTarget().entry == null ||
            _descriptorPending ||
            _descriptorWriteBytes() == null,
        press: () => unawaited(writeDescriptor()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.devicesQuery,
      HarnessNode(
        disabled: () => !isLinked() || _devicesQueryPending,
        press: () => unawaited(queryDevices(DeviceQueryKind.connected)),
      ),
    );
    registry.registerNode(
      WorkbenchIds.devicesBonded,
      HarnessNode(
        disabled: () =>
            !_validTimeout() ||
            _central == null ||
            sessionState != 'started' ||
            _devicesQueryPending,
        press: () => unawaited(queryDevices(DeviceQueryKind.bonded)),
      ),
    );
    registry.registerNode(
      WorkbenchIds.devicesCompanion,
      HarnessNode(
        disabled: () =>
            !_validTimeout() ||
            _central == null ||
            sessionState != 'started' ||
            _devicesQueryPending,
        press: () => unawaited(queryDevices(DeviceQueryKind.companion)),
      ),
    );
    registry.registerNode(
      WorkbenchIds.adoptPeripheral,
      HarnessNode(
        disabled: () =>
            !_validTimeout() ||
            _central == null ||
            sessionState != 'started' ||
            _deviceKeys.isEmpty,
        press: adoptSelectedPeripheral,
      ),
    );
    registry.registerNode(
      WorkbenchIds.adoptPlatform,
      HarnessNode(
        disabled: () =>
            !_validTimeout() ||
            _central == null ||
            sessionState != 'started' ||
            _devicePlatformIds.isEmpty ||
            _adoptPlatformPending,
        press: () => unawaited(adoptPlatformId()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.createBond,
      HarnessNode(
        disabled: () => !isLinked() || _bondPending,
        press: () => unawaited(createBond()),
      ),
    );
    registry.registerNode(
      WorkbenchIds.removeBond,
      HarnessNode(
        disabled: () => !isLinked() || _bondPending,
        press: () => unawaited(removeBond()),
      ),
    );
  }

  @override
  void dispose() {
    _disposed = true;
    _sessionEpoch += 1;
    _runEpoch += 1;
    _linkEpoch += 1;
    _gattEpoch += 1;
    _ledgerGen += 1;
    _scan?.detach();
    _scan = null;
    _subscription?.detach();
    _subscription = null;
    registry.clear();
    final central = _central;
    _central = null;
    final startupClose = _pendingStartupClose;
    _pendingStartupClose = null;
    if (central != null) {
      unawaited(central.close().catchError((_) {}));
    } else if (startupClose != null) {
      unawaited(startupClose().catchError((_) {}));
    }
    super.dispose();
  }
}
