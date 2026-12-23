import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter_bleng/flutter_bleng.dart';

import 'dual_probe.dart';
import 'ids.dart';
import 'run_status.dart';
import 'scene_bridge.dart';
import 'scene_harness_registry.dart';

const String _planName = 'bleng-scene.json';
const String _claimName = 'bleng-scene-claim.txt';
const String _handoffDir = 'handoff';
// Mobile projection of tests/scenes/spec/handoffs.json, pinned by test_handoff_vocabulary.py.
const _handoffAcked = <String, bool>{
  'subscription-enabled': false,
  'subscription-disabled': false,
  'connected': false,
  'publish': true,
  'hold-arm': true,
  'hold-verify': true,
  'hold-release': true,
  'hold-reject': true,
  'drop': true,
  'withdraw': true,
  'resume': true,
  'background': true,
  'activate': true,
};
const int _defaultStepTimeoutMs = 30000;
const Duration _pollInterval = Duration(milliseconds: 50);
const Duration _watcherPollInterval = Duration(milliseconds: 100);
const int _planParseGraceMs = 1000;
const int _maxSeenRunIds = 256;

String flutterDriverName([String? platformOS]) {
  final os = platformOS ?? Platform.operatingSystem;
  switch (os) {
    case 'ios':
      return 'flutter-ios-scene-driver';
    case 'macos':
      return 'flutter-macos-scene-driver';
    default:
      return 'flutter-android-scene-driver';
  }
}

String receiptFileName([String? runId]) => (runId != null && runId.isNotEmpty)
    ? 'bleng-scene-receipt-$runId.json'
    : 'bleng-scene-receipt.json';

class _ConditionCheck {
  const _ConditionCheck(this.matched, this.observed);
  final bool matched;
  final String observed;
}

bool _matchesStatus(String raw, Map<String, Object?> expected) {
  final parsed = parseStatusMap(raw);
  for (final entry in expected.entries) {
    if (parsed[entry.key] != entry.value?.toString()) {
      return false;
    }
  }
  return true;
}

_ConditionCheck _checkCondition(
  SceneHarnessRegistry registry,
  Map<String, Object?> spec,
) {
  final id = (spec['id'] as String?) ?? '';
  final node = registry.getNode(id);
  if (spec['exists'] == false) {
    return _ConditionCheck(node == null, node == null ? 'absent' : 'present');
  }
  if (node == null) {
    return const _ConditionCheck(false, 'absent');
  }
  final text = node.text?.call() ?? '';
  final disabled = node.disabled?.call() ?? false;
  if (spec.containsKey('enabled') && spec['enabled'] is bool) {
    final isEnabled = !disabled;
    if (isEnabled != spec['enabled']) {
      return _ConditionCheck(false, isEnabled ? 'enabled' : 'disabled');
    }
  }
  final expectedLabel = spec['label'];
  if (expectedLabel is String && text.trim() != expectedLabel.trim()) {
    return _ConditionCheck(false, text);
  }
  final labelContains = spec['labelContains'];
  if (labelContains is String && !text.contains(labelContains)) {
    return _ConditionCheck(false, text);
  }
  final expectedStatus = spec['status'];
  if (expectedStatus is Map<String, Object?> &&
      !_matchesStatus(text, expectedStatus)) {
    return _ConditionCheck(false, text);
  }
  final observed = text.isNotEmpty
      ? text
      : (spec.containsKey('enabled')
            ? (!disabled ? 'enabled' : 'disabled')
            : 'present');
  return _ConditionCheck(true, observed);
}

int _readAdvanceCounter(SceneHarnessRegistry registry, String key) {
  final node = registry.getNode(WorkbenchIds.runStatus);
  final raw = node?.text?.call() ?? '';
  final parsed = parseStatusMap(raw);
  return int.tryParse(parsed[key] ?? '') ?? 0;
}

int _stepTimeoutMs(Map<String, Object?> step, int defaultMs) {
  final ms = step['timeout_ms'];
  if (ms is num && ms.isFinite && ms > 0) {
    return ms.round();
  }
  final secs = step['timeout'];
  if (secs is num && secs.isFinite && secs > 0) {
    return (secs * 1000).round();
  }
  return defaultMs;
}

String _padSeq(int seq) => seq.toString().padLeft(3, '0');

Future<void> _performHandoff(
  SceneBridge bridge, {
  required int seq,
  required String action,
  required Map<String, Object?> payload,
  required int timeoutMs,
  required bool sequenced,
}) async {
  final acked = _handoffAcked[action];
  if (acked == null) throw StateError('unsupported mobile handoff: $action');
  final reqName = sequenced
      ? '$_handoffDir/${_padSeq(seq)}-$action.req'
      : '$_handoffDir/$action';
  await bridge.writeText(reqName, '${jsonEncode(payload)}\n');
  // A reader may first see a gate after the receipt. The next plan clears stale files.
  if (!acked) return;

  final ackName = sequenced
      ? '$_handoffDir/${_padSeq(seq)}-$action.ack'
      : '$_handoffDir/$action-applied';
  final deadline = DateTime.now().millisecondsSinceEpoch + timeoutMs;
  try {
    while (DateTime.now().millisecondsSinceEpoch < deadline) {
      if (await bridge.exists(ackName)) return;
      await Future<void>.delayed(_pollInterval);
    }
    throw StateError(
      'handoff $action timed out after ${timeoutMs}ms waiting for $ackName',
    );
  } finally {
    await bridge.deletePath(reqName).catchError((_) {});
    await bridge.deletePath(ackName).catchError((_) {});
  }
}

/// Executes one declarative `HarnessPlan` in-process and returns a schema-v1 receipt map.
Future<Map<String, Object?>> executeHarnessPlan(
  Map<String, Object?> plan,
  SceneBridge bridge,
  SceneHarnessRegistry registry, {
  String? platformOS,
  bool resetBeforeRun = true,
  Future<BlengCentral> Function() createCentral = createBlengCentral,
}) async {
  final startedAt = DateTime.now().millisecondsSinceEpoch;
  final records = <Map<String, Object?>>[];
  final observations = <String, String>{};
  String? failure;
  final rawSteps = (plan['steps'] as List<Object?>?) ?? const <Object?>[];
  final steps = rawSteps.cast<Map<String, Object?>>();
  final rawDefaultTimeout = plan['step_timeout_ms'];
  final defaultTimeout = rawDefaultTimeout is num && rawDefaultTimeout > 0
      ? rawDefaultTimeout.round()
      : _defaultStepTimeoutMs;
  final sequenced = plan['sequenced_handoffs'] == true;
  final runId = plan['run_id'] as String?;
  final scene = (plan['scene'] as String?) ?? 'unknown';

  var handoffSeq = 0;
  var inBackground = false;

  await bridge.deletePath(_handoffDir);
  if (resetBeforeRun) {
    await registry.resetSurface();
  }

  final dual = DualProbe.supports(scene) ? DualProbe(createCentral) : null;
  if (dual != null) {
    failure = dual.prepare(plan, steps);
  }
  var index = 0;
  while (failure == null && index < steps.length) {
    final step = steps[index];
    final op = (step['op'] as String?) ?? '';
    final stepStart = DateTime.now().millisecondsSinceEpoch;
    final timeoutMs = _stepTimeoutMs(step, defaultTimeout);
    try {
      switch (op) {
        case 'dualProbe':
          if (dual == null) throw StateError('unexpected dualProbe in $scene');
          final observed = await dual.run(step['phase'] as String, timeoutMs);
          records.add(<String, Object?>{
            'index': index,
            'op': op,
            'step': step,
            'ok': true,
            'elapsed_ms': DateTime.now().millisecondsSinceEpoch - stepStart,
            'observed': observed,
          });
          index += 1;

        case 'answerAlert':
          if (step['required'] == true) {
            throw StateError(
              'required system alert cannot be answered from in-process Dart runner',
            );
          }
          records.add(<String, Object?>{
            'index': index,
            'op': op,
            'step': step,
            'ok': true,
            'elapsed_ms': DateTime.now().millisecondsSinceEpoch - stepStart,
            'observed': <String, Object?>{
              'answered': false,
              'reason': 'inproc-dart',
            },
          });
          index += 1;

        case 'activate':
          if (inBackground) {
            handoffSeq += 1;
            final payload = <String, Object?>{'run_id': ?runId};
            await _performHandoff(
              bridge,
              seq: handoffSeq,
              action: 'activate',
              payload: payload,
              timeoutMs: timeoutMs,
              sequenced: sequenced,
            );
            inBackground = false;
          }
          records.add(<String, Object?>{
            'index': index,
            'op': op,
            'step': step,
            'ok': true,
            'elapsed_ms': DateTime.now().millisecondsSinceEpoch - stepStart,
            'observed': <String, Object?>{'active': true},
          });
          index += 1;

        case 'handoff':
          final action = (step['action'] as String?) ?? '';
          if (action.isEmpty) {
            throw StateError('handoff step missing action');
          }
          handoffSeq += 1;
          final rawPayload = step['payload'];
          final payload = <String, Object?>{
            if (rawPayload is Map) ...Map<String, Object?>.from(rawPayload),
            'run_id': ?runId,
          };
          await _performHandoff(
            bridge,
            seq: handoffSeq,
            action: action,
            payload: payload,
            timeoutMs: timeoutMs,
            sequenced: sequenced,
          );
          records.add(<String, Object?>{
            'index': index,
            'op': op,
            'step': step,
            'ok': true,
            'elapsed_ms': DateTime.now().millisecondsSinceEpoch - stepStart,
            'observed': <String, Object?>{'handoff': action},
          });
          index += 1;

        case 'background':
          final rawFor = step['for'];
          final seconds = rawFor is num && rawFor > 0 ? rawFor.toDouble() : 3.0;
          const managedAfterDwell = <String>{'publish'};
          final afterDwell = <String>[];
          final coalescedIndices = <int>[];
          var maxCoalescedTimeoutMs = 0;
          var lookahead = index + 1;
          while (lookahead < steps.length) {
            final next = steps[lookahead];
            final nextOp = next['op'];
            final nextAction = next['action'];
            if (nextOp == 'handoff' &&
                nextAction is String &&
                managedAfterDwell.contains(nextAction) &&
                next['payload'] == null) {
              afterDwell.add(nextAction);
              coalescedIndices.add(lookahead);
              maxCoalescedTimeoutMs = _maxInt(
                maxCoalescedTimeoutMs,
                _stepTimeoutMs(next, 0),
              );
              lookahead += 1;
              continue;
            }
            if (nextOp == 'activate') {
              afterDwell.add('activate');
              coalescedIndices.add(lookahead);
              lookahead += 1;
              break;
            }
            break;
          }
          handoffSeq += 1;
          final payload = <String, Object?>{
            'seconds': seconds,
            'run_id': ?runId,
            if (afterDwell.isNotEmpty) 'after_dwell': afterDwell,
          };
          final bgTimeout = _maxInt(
            _maxInt(timeoutMs, maxCoalescedTimeoutMs),
            ((seconds + 45) * 1000).round(),
          );
          await _performHandoff(
            bridge,
            seq: handoffSeq,
            action: 'background',
            payload: payload,
            timeoutMs: bgTimeout,
            sequenced: sequenced,
          );
          inBackground = !afterDwell.contains('activate');
          final elapsed = DateTime.now().millisecondsSinceEpoch - stepStart;
          records.add(<String, Object?>{
            'index': index,
            'op': op,
            'step': step,
            'ok': true,
            'elapsed_ms': elapsed,
            'observed': <String, Object?>{
              'background':
                  'not-foreground for=${(elapsed / 1000.0).toStringAsFixed(2)}s',
            },
          });
          for (final extraIdx in coalescedIndices) {
            final extra = steps[extraIdx];
            final extraOp = extra['op'] as String? ?? '';
            records.add(<String, Object?>{
              'index': extraIdx,
              'op': extraOp,
              'step': extra,
              'ok': true,
              'elapsed_ms': 0,
              'observed': extraOp == 'handoff'
                  ? <String, Object?>{'handoff': extra['action'] ?? 'coalesced'}
                  : <String, Object?>{'active': true},
            });
          }
          index += 1 + coalescedIndices.length;

        case 'tap':
          final id = (step['id'] as String?) ?? '';
          final deadline = DateTime.now().millisecondsSinceEpoch + timeoutMs;
          var tapped = false;
          var lastReason = 'node $id absent';
          while (DateTime.now().millisecondsSinceEpoch < deadline) {
            final node = registry.getNode(id);
            if (node?.press != null) {
              final isDisabled = node!.disabled?.call() ?? false;
              if (!isDisabled) {
                node.press!();
                tapped = true;
                break;
              }
              lastReason = 'node $id disabled';
            }
            await Future<void>.delayed(_pollInterval);
          }
          if (!tapped) {
            throw StateError(
              'tap $id failed after ${timeoutMs}ms: $lastReason',
            );
          }
          records.add(<String, Object?>{
            'index': index,
            'op': op,
            'step': step,
            'ok': true,
            'elapsed_ms': DateTime.now().millisecondsSinceEpoch - stepStart,
            'observed': <String, Object?>{'tapped': id},
          });
          await Future<void>.delayed(const Duration(milliseconds: 1));
          index += 1;

        case 'setText':
          final id = (step['id'] as String?) ?? '';
          final value = (step['text'] as String?) ?? '';
          final deadline = DateTime.now().millisecondsSinceEpoch + timeoutMs;
          var applied = false;
          while (DateTime.now().millisecondsSinceEpoch < deadline) {
            final node = registry.getNode(id);
            if (node?.setText != null) {
              node!.setText!(value);
              applied = true;
              break;
            }
            await Future<void>.delayed(_pollInterval);
          }
          if (!applied) {
            throw StateError(
              'setText $id failed: input absent after ${timeoutMs}ms',
            );
          }
          records.add(<String, Object?>{
            'index': index,
            'op': op,
            'step': step,
            'ok': true,
            'elapsed_ms': DateTime.now().millisecondsSinceEpoch - stepStart,
            'observed': <String, Object?>{'typed': id, 'value': value},
          });
          await Future<void>.delayed(const Duration(milliseconds: 1));
          index += 1;

        case 'read':
          final id = (step['id'] as String?) ?? '';
          final alias = (step['as'] as String?) ?? id;
          final deadline = DateTime.now().millisecondsSinceEpoch + timeoutMs;
          String? text;
          while (DateTime.now().millisecondsSinceEpoch < deadline) {
            final node = registry.getNode(id);
            if (node?.text != null) {
              text = node!.text!();
              break;
            }
            await Future<void>.delayed(_pollInterval);
          }
          if (text == null) {
            throw StateError(
              'read $id failed: node absent after ${timeoutMs}ms',
            );
          }
          observations[alias] = text;
          records.add(<String, Object?>{
            'index': index,
            'op': op,
            'step': step,
            'ok': true,
            'elapsed_ms': DateTime.now().millisecondsSinceEpoch - stepStart,
            'observed': <String, Object?>{
              'text': text,
              if (id.isNotEmpty) id: text,
            },
          });
          index += 1;

        case 'wait':
          final deadline = DateTime.now().millisecondsSinceEpoch + timeoutMs;
          var matched = false;
          var lastObserved = '';
          while (DateTime.now().millisecondsSinceEpoch < deadline) {
            final check = _checkCondition(registry, step);
            lastObserved = check.observed;
            if (check.matched) {
              matched = true;
              break;
            }
            await Future<void>.delayed(_pollInterval);
          }
          if (!matched) {
            throw StateError(
              'wait ${step['id'] ?? ''} timed out after ${timeoutMs}ms (last=$lastObserved)',
            );
          }
          final id = step['id'] as String?;
          records.add(<String, Object?>{
            'index': index,
            'op': op,
            'step': step,
            'ok': true,
            'elapsed_ms': DateTime.now().millisecondsSinceEpoch - stepStart,
            'observed': <String, Object?>{
              'text': lastObserved,
              if (id != null && id.isNotEmpty) id: lastObserved,
            },
          });
          index += 1;

        case 'waitAny':
          final rawAny = (step['any'] as List<Object?>?) ?? const <Object?>[];
          final candidates = rawAny.cast<Map<String, Object?>>();
          if (candidates.isEmpty) {
            throw StateError('waitAny requires non-empty any list');
          }
          final deadline = DateTime.now().millisecondsSinceEpoch + timeoutMs;
          var matchedBranch = -1;
          var lastObserved = '';
          while (DateTime.now().millisecondsSinceEpoch < deadline) {
            for (var branch = 0; branch < candidates.length; branch += 1) {
              final check = _checkCondition(registry, candidates[branch]);
              lastObserved = check.observed;
              if (check.matched) {
                matchedBranch = branch;
                break;
              }
            }
            if (matchedBranch >= 0) break;
            await Future<void>.delayed(_pollInterval);
          }
          if (matchedBranch < 0) {
            throw StateError(
              'waitAny timed out after ${timeoutMs}ms (last=$lastObserved)',
            );
          }
          records.add(<String, Object?>{
            'index': index,
            'op': op,
            'step': step,
            'ok': true,
            'elapsed_ms': DateTime.now().millisecondsSinceEpoch - stepStart,
            'observed': <String, Object?>{
              'waitAny': matchedBranch.toString(),
              'text': lastObserved,
            },
          });
          index += 1;

        case 'tapUntil':
          final id = (step['id'] as String?) ?? '';
          final until = step['until'] as Map<String, Object?>?;
          if (until == null) {
            throw StateError('tapUntil requires an until condition');
          }
          final rawMaxTaps = step['maxTaps'];
          final maxTaps = rawMaxTaps is num && rawMaxTaps > 0
              ? rawMaxTaps.round()
              : 40;
          final advanceKey = step['advance'] as String?;
          final deadline = DateTime.now().millisecondsSinceEpoch + timeoutMs;
          var matched = false;
          var lastObserved = '';
          var taps = 0;
          final initialAdvance = advanceKey != null
              ? _readAdvanceCounter(registry, advanceKey)
              : 0;

          while (DateTime.now().millisecondsSinceEpoch < deadline) {
            if (advanceKey == null ||
                _readAdvanceCounter(registry, advanceKey) > initialAdvance) {
              final check = _checkCondition(registry, until);
              lastObserved = check.observed;
              if (check.matched) {
                matched = true;
                break;
              }
            }
            if (taps >= maxTaps) {
              final finalGrace = _minInt(
                deadline,
                DateTime.now().millisecondsSinceEpoch + 1500,
              );
              while (DateTime.now().millisecondsSinceEpoch < finalGrace) {
                if (advanceKey == null ||
                    _readAdvanceCounter(registry, advanceKey) >
                        initialAdvance) {
                  final check = _checkCondition(registry, until);
                  lastObserved = check.observed;
                  if (check.matched) {
                    matched = true;
                    break;
                  }
                }
                await Future<void>.delayed(_pollInterval);
              }
              break;
            }
            final button = registry.getNode(id);
            if (button?.press != null && !(button!.disabled?.call() ?? false)) {
              final beforeTap = advanceKey != null
                  ? _readAdvanceCounter(registry, advanceKey)
                  : 0;
              button.press!();
              taps += 1;
              final settleDeadline = _minInt(
                deadline,
                DateTime.now().millisecondsSinceEpoch +
                    (advanceKey != null ? 15000 : 120),
              );
              while (DateTime.now().millisecondsSinceEpoch < settleDeadline) {
                await Future<void>.delayed(_pollInterval);
                if (advanceKey != null) {
                  if (_readAdvanceCounter(registry, advanceKey) > beforeTap) {
                    break;
                  }
                } else if (_checkCondition(registry, until).matched) {
                  break;
                }
              }
            } else {
              await Future<void>.delayed(_pollInterval);
            }
          }
          if (!matched) {
            throw StateError(
              'tapUntil $id failed after $taps taps / ${timeoutMs}ms (last=$lastObserved)',
            );
          }
          final untilId = until['id'] as String?;
          records.add(<String, Object?>{
            'index': index,
            'op': op,
            'step': step,
            'ok': true,
            'elapsed_ms': DateTime.now().millisecondsSinceEpoch - stepStart,
            'observed': <String, Object?>{
              if (untilId != null && untilId.isNotEmpty)
                untilId: 'exists label=$lastObserved',
              'taps': taps,
              'text': lastObserved,
            },
          });
          index += 1;

        case 'still':
          final rawFor = step['for'];
          final seconds = rawFor is num && rawFor > 0 ? rawFor.toDouble() : 1.0;
          final waitDeadline =
              DateTime.now().millisecondsSinceEpoch + timeoutMs;
          var lastObserved = '';
          var entered = false;
          while (DateTime.now().millisecondsSinceEpoch < waitDeadline) {
            final check = _checkCondition(registry, step);
            lastObserved = check.observed;
            if (check.matched) {
              entered = true;
              break;
            }
            await Future<void>.delayed(_pollInterval);
          }
          if (!entered) {
            throw StateError(
              'still ${step['id'] ?? ''} never matched within ${timeoutMs}ms (last=$lastObserved)',
            );
          }
          final holdStart = DateTime.now().millisecondsSinceEpoch;
          final holdDeadline = holdStart + (seconds * 1000).round();
          while (DateTime.now().millisecondsSinceEpoch < holdDeadline) {
            final check = _checkCondition(registry, step);
            lastObserved = check.observed;
            if (!check.matched) {
              throw StateError(
                'still ${step['id'] ?? ''} broke condition before ${seconds}s (observed=$lastObserved)',
              );
            }
            await Future<void>.delayed(_pollInterval);
          }
          final finalCheck = _checkCondition(registry, step);
          lastObserved = finalCheck.observed;
          if (!finalCheck.matched) {
            throw StateError(
              'still ${step['id'] ?? ''} broke condition at hold end (observed=$lastObserved)',
            );
          }
          final heldSecs =
              ((DateTime.now().millisecondsSinceEpoch - holdStart) / 1000.0)
                  .toStringAsFixed(2);
          records.add(<String, Object?>{
            'index': index,
            'op': op,
            'step': step,
            'ok': true,
            'elapsed_ms': DateTime.now().millisecondsSinceEpoch - stepStart,
            'observed': <String, Object?>{
              'still': '${heldSecs}s',
              'text': lastObserved,
            },
          });
          index += 1;

        default:
          throw StateError('unsupported scene step op: $op');
      }
    } catch (err) {
      final message = err.toString();
      failure = 'step $index ($op): $message';
      records.add(<String, Object?>{
        'index': index,
        'op': op,
        'step': step,
        'ok': false,
        'elapsed_ms': DateTime.now().millisecondsSinceEpoch - stepStart,
        if (op == 'dualProbe') 'observed': {'phase': step['phase']},
        'failure': message,
      });
      break;
    }
  }

  if (failure != null && dual != null) {
    try {
      await dual.cleanup();
    } catch (error) {
      failure = '$failure; dual probe cleanup: $error';
    }
  }
  if (failure != null) {
    try {
      await registry.resetSurface();
    } catch (_) {
      // Preserve the primary scene failure receipt even if teardown throws.
    }
  }
  final durationMs = DateTime.now().millisecondsSinceEpoch - startedAt;
  return <String, Object?>{
    'schema_version': 1,
    'driver': flutterDriverName(platformOS),
    'scene': scene,
    if (runId != null && runId.isNotEmpty) 'run_id': runId,
    'verdict': failure == null ? 'passed' : 'failed',
    'steps': records,
    'observations': observations,
    'failure': failure,
    'started_at_ms': startedAt,
    'duration_ms': durationMs,
  };
}

/// Starts polling `bleng-scene.json` in [bridge] and executing plans sequentially.
void Function() startSceneWatcher(
  SceneBridge bridge,
  SceneHarnessRegistry registry, {
  String? platformOS,
}) {
  var stopped = false;
  var running = false;
  final seenRunIds = <String>[];
  int? parseFailureSince;

  void rememberRunId(String runId) {
    seenRunIds.add(runId);
    if (seenRunIds.length > _maxSeenRunIds) {
      seenRunIds.removeAt(0);
    }
  }

  Future<void> removeCurrentPlan(String runId) async {
    // A successor can already be arriving when the receipt becomes visible.
    final raw = await bridge.readText(_planName);
    if (raw == null) return;
    try {
      final current = jsonDecode(raw);
      if (current is! Map<String, Object?> || current['run_id'] != runId) {
        return;
      }
    } on FormatException {
      return;
    }
    await bridge.deletePath(_planName).catchError((_) {});
  }

  Future<void> planError(String failure, {String? scene, String? runId}) async {
    final receipt = <String, Object?>{
      'schema_version': 1,
      'driver': flutterDriverName(platformOS),
      'scene': scene ?? 'unknown',
      'run_id': ?runId,
      'verdict': 'plan-error',
      'steps': <Object?>[],
      'observations': <String, String>{},
      'failure': failure,
      'started_at_ms': DateTime.now().millisecondsSinceEpoch,
      'duration_ms': 0,
    };
    await bridge.writeText(
      receiptFileName(runId),
      '${const JsonEncoder.withIndent('  ').convert(receipt)}\n',
    );
  }

  Future<void> tick() async {
    if (stopped || running) return;
    running = true;
    try {
      final raw = await bridge.readText(_planName);
      if (raw != null && raw.trim().isNotEmpty) {
        Map<String, Object?> plan;
        try {
          final decoded = jsonDecode(raw);
          if (decoded is! Map<String, Object?>) {
            throw const FormatException('plan root must be a JSON object');
          }
          plan = decoded;
          parseFailureSince = null;
        } catch (err) {
          final now = DateTime.now().millisecondsSinceEpoch;
          if (parseFailureSince == null) {
            parseFailureSince = now;
            return;
          }
          if (now - parseFailureSince! < _planParseGraceMs) {
            return;
          }
          parseFailureSince = null;
          await bridge.deletePath(_planName).catchError((_) {});
          await planError('invalid plan JSON: $err');
          return;
        }
        final runId = plan['run_id'] as String?;
        if (runId != null && runId.isNotEmpty) {
          final bool duplicate;
          try {
            duplicate =
                seenRunIds.contains(runId) ||
                await bridge.exists(receiptFileName(runId)) ||
                (await bridge.readText(_claimName))?.trim() == runId.trim();
            if (!duplicate) await bridge.writeText(_claimName, runId);
          } catch (err) {
            await planError(
              'cannot claim scene: $err',
              scene: plan['scene'] as String?,
              runId: runId,
            );
            await removeCurrentPlan(runId);
            return;
          }
          if (duplicate) {
            await removeCurrentPlan(runId);
            return;
          }
          rememberRunId(runId);
        } else {
          await bridge.deletePath(_planName).catchError((_) {});
        }
        final receipt = await executeHarnessPlan(
          plan,
          bridge,
          registry,
          platformOS: platformOS,
        );
        await bridge.writeText(
          receiptFileName(runId),
          '${const JsonEncoder.withIndent('  ').convert(receipt)}\n',
        );
        if (runId != null && runId.isNotEmpty) await removeCurrentPlan(runId);
      } else {
        parseFailureSince = null;
      }
    } catch (_) {
      // Transient container/IPC read errors (e.g. partial file during copy) are retried on the next tick.
    } finally {
      running = false;
    }
  }

  final timer = Timer.periodic(_watcherPollInterval, (_) {
    unawaited(tick());
  });

  return () {
    stopped = true;
    timer.cancel();
  };
}

int _maxInt(int a, int b) => a > b ? a : b;
int _minInt(int a, int b) => a < b ? a : b;
