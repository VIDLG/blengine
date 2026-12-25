import 'dart:async';
import 'dart:typed_data';

import 'package:flutter_bleng/flutter_bleng.dart';

import 'scan_filter.dart';

typedef _Target = ({
  String nameA,
  String nameB,
  String readUuid,
  String expectedHex,
});

typedef _Link = ({String key, BlengConnection connection});

/// One owner per plan. The runner drives the fixture handoffs between phases.
class DualProbe {
  DualProbe(this._createCentral);

  final Future<BlengCentral> Function() _createCentral;
  late final _Target _target;
  Future<void> Function()? _shutdown;
  Future<void>? _pendingOpenCleanup;
  _Link? _a;
  _Link? _b;
  BlengGattCharacteristic? _readB;
  BlengOperation<Uint8List>? _held;

  static bool supports(String scene) =>
      scene == 'dual-att-progress' || scene == 'dual-link-survival';

  // Reject missing close or reordered hold boundaries before opening the owner.
  String? prepare(Map<String, Object?> plan, List<Map<String, Object?>> steps) {
    final scene = plan['scene'];
    final runId = plan['run_id'];
    if (runId is! String ||
        runId.trim().isEmpty ||
        plan['sequenced_handoffs'] != true) {
      return 'dual probe requires run_id and sequenced_handoffs';
    }
    final overlap = scene == 'dual-att-progress';
    final expected = [
      ('dualProbe', 'open'),
      if (overlap) ...[
        ('handoff', 'hold-arm'),
        ('dualProbe', 'beginB'),
        ('handoff', 'hold-verify'),
      ],
      ('dualProbe', 'readA'),
      if (overlap) ...[('handoff', 'hold-release'), ('dualProbe', 'finishB')],
      ('dualProbe', 'leaveA'),
      ('dualProbe', 'survivorB'),
      ('dualProbe', 'close'),
    ];
    if (steps.length != expected.length) {
      return 'incomplete or extra $scene steps';
    }
    for (final (index, (op, name)) in expected.indexed) {
      final step = steps[index];
      if (step['op'] != op ||
          step[op == 'handoff' ? 'action' : 'phase'] != name) {
        return 'step $index expected $op $name';
      }
    }
    if (plan.containsKey('target') ||
        steps.skip(1).any((step) => step.containsKey('target'))) {
      return 'dual probe target is only allowed on open';
    }
    final raw = steps.first['target'];
    if (raw is! Map<String, Object?> || raw.length != 4) {
      return 'open requires a dual probe target with exactly four fields';
    }
    final nameA = raw['nameA'];
    final nameB = raw['nameB'];
    final readUuid = raw['readUuid'];
    final expectedHex = raw['expectedHex'];
    if (nameA is! String ||
        nameA.trim().isEmpty ||
        nameB is! String ||
        nameB.trim().isEmpty ||
        nameA.trim() == nameB.trim()) {
      return 'dual probe target requires two distinct names';
    }
    if (readUuid is! String ||
        !canonicalUuidPattern.hasMatch(readUuid.toLowerCase())) {
      return 'invalid dual probe target readUuid';
    }
    if (expectedHex is! String ||
        !RegExp(r'^(?:[0-9a-fA-F]{2})+$').hasMatch(expectedHex)) {
      return 'invalid dual probe target expectedHex';
    }
    _target = (
      nameA: nameA,
      nameB: nameB,
      readUuid: readUuid.toLowerCase(),
      expectedHex: expectedHex.toLowerCase(),
    );
    return null;
  }

  Future<Map<String, Object?>> run(String phase, int timeoutMs) async {
    final clock = Stopwatch()..start();
    Duration remaining() {
      final ms = timeoutMs - clock.elapsedMilliseconds;
      if (ms <= 0) throw TimeoutException('dualProbe $phase timed out');
      return Duration(milliseconds: ms);
    }

    final observed = <String, Object?>{'phase': phase};
    Future<void> read(_Link link, BlengOperation<Uint8List> operation) async {
      final hex = formatPlainHex(await operation.wait(remaining()));
      if (hex != _target.expectedHex) {
        throw StateError('$phase unexpected read on ${link.key}: $hex');
      }
      observed['link'] = link.key;
      observed['hex'] = hex;
    }

    switch (phase) {
      case 'open':
        await _open(remaining);
        observed['a'] = _a!.key;
        observed['b'] = _b!.key;
      case 'beginB':
        // Submission starts the read. Keep its operation for the post-release wait.
        _held = _readB!.beginRead();
      case 'readA':
        final linkA = _a;
        if (linkA == null) throw StateError('missing connection A');
        final characteristic = await _discover(linkA, remaining());
        await read(linkA, characteristic.beginRead());
      case 'finishB':
        final linkB = _b;
        if (linkB == null) throw StateError('missing connection B');
        await read(linkB, _held!);
        _held = null;
      case 'leaveA':
        final linkA = _a;
        if (linkA == null) throw StateError('missing connection A');
        await linkA.connection.beginDisconnect().wait(remaining());
        final end = await linkA.connection.awaitEnd(remaining());
        if (end.reason != BlengEndReason.requested || end.failure != null) {
          throw StateError(
            'unexpected A disconnect: ${end.reason} ${end.failure}',
          );
        }
        _a = null;
        observed['link'] = linkA.key;
      case 'survivorB':
        final linkB = _b;
        if (linkB == null) throw StateError('missing connection B');
        await read(linkB, _readB!.beginRead());
      case 'close':
        final linkB = _b;
        if (linkB != null) {
          await linkB.connection.beginDisconnect().wait(remaining());
          _b = null;
        }
        await _shutdown!().timeout(remaining());
        observed['zero'] = true;
      default:
        throw StateError('unknown dualProbe phase $phase');
    }
    return observed;
  }

  Future<void> _open(Duration Function() remaining) async {
    final pending = _createCentral();
    final BlengCentral central;
    try {
      central = await pending.timeout(remaining());
    } on BlengStartupCleanupException catch (error) {
      _shutdown = error.close;
      rethrow;
    } on TimeoutException {
      final cleanupLate = pending.then<void>(
        (lateCentral) async {
          if (!lateCentral.isClosed) {
            await lateCentral.close();
          }
          if (!lateCentral.isClosed) {
            throw StateError('dual probe owner still open');
          }
        },
        onError: (Object error, StackTrace _) async {
          if (error is BlengStartupCleanupException) {
            await error.close();
          }
        },
      );
      _pendingOpenCleanup = cleanupLate;
      unawaited(cleanupLate.catchError((Object _, StackTrace _) {}));
      rethrow;
    }
    _shutdown = () async {
      // close() also checks native resource-zero. isClosed alone is insufficient.
      try {
        await central.close();
      } finally {
        if (central.isClosed) _shutdown = null;
      }
      if (!central.isClosed) throw StateError('dual probe owner still open');
    };

    final scan = central.beginScan();
    final peers = <String, BlengPeripheral>{};
    var scanStarted = false;
    var scanStopped = false;
    try {
      await scan.waitUntilStarted(remaining());
      scanStarted = true;
      while (peers.length < 2) {
        final event = await scan.nextEvent(remaining());
        if (event is BlengScanEnded) {
          scanStopped = true;
          throw StateError('scan ended before both DKs: ${event.end.reason}');
        }
        final ad = event as BlengScanAdvertisement;
        final name = ad.localName ?? ad.peripheral.localName;
        if (name == _target.nameA || name == _target.nameB) {
          peers[name!] = ad.peripheral;
        }
      }
      await scan.beginStop().wait(remaining());
      scanStopped = true;
    } finally {
      if (scanStarted && !scanStopped) {
        try {
          await scan.beginStop().wait(const Duration(seconds: 3));
        } catch (_) {}
      }
      scan.detach();
    }

    final a = peers[_target.nameA]!;
    final b = peers[_target.nameB]!;
    // The facade exposes native peer keys and connection generation equality.
    final keyA = a.key;
    final keyB = b.key;
    if (keyA.trim().isEmpty ||
        keyB.trim().isEmpty ||
        keyA.trim() == keyB.trim() ||
        a.samePeripheral(b)) {
      throw StateError('expected distinct native DK identities');
    }
    final linkA = (key: keyA, connection: await a.beginConnect().wait(remaining()));
    _a = linkA;
    final linkB = (key: keyB, connection: await b.beginConnect().wait(remaining()));
    _b = linkB;
    if (linkA.connection.sameConnection(linkB.connection) ||
        !linkA.connection.isConnected ||
        !linkB.connection.isConnected) {
      throw StateError('expected two distinct live connections');
    }
    _readB = await _discover(linkB, remaining());
  }

  Future<BlengGattCharacteristic> _discover(
    _Link link,
    Duration timeout,
  ) async {
    final session = await link.connection.beginDiscoverGatt().wait(timeout);
    return session.services
        .expand((service) => service.characteristics)
        .singleWhere(
          (characteristic) =>
              characteristic.uuid.toLowerCase() == _target.readUuid,
        );
  }

  Future<void> cleanup() async {
    try {
      await _held?.cancel();
    } catch (_) {}
    for (final link in [_a, _b]) {
      if (link == null) continue;
      try {
        await link.connection
            .beginDisconnect()
            .wait(const Duration(seconds: 5));
      } catch (_) {}
    }
    _a = null;
    _b = null;
    final pendingOpenCleanup = _pendingOpenCleanup;
    if (pendingOpenCleanup != null) {
      _pendingOpenCleanup = null;
      await pendingOpenCleanup.timeout(const Duration(seconds: 10));
    }
    await _shutdown?.call().timeout(const Duration(seconds: 10));
  }
}
