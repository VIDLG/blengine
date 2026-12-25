import 'dart:async';

import 'package:flutter_bleng/flutter_bleng.dart';
import 'package:flutter_bleng/src/facade/errors.dart';
import 'package:flutter_bleng/src/generated/bleng_ffi.dart' as ffi;
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('validateTimeoutMs', () {
    test('accepts contract boundaries', () {
      expect(validateTimeoutMs(1), isNull);
      expect(validateTimeoutMs(5000), isNull);
      expect(validateTimeoutMs(maxTimeoutMs), isNull);
    });

    test('rejects non-positive and over-24h values', () {
      for (final invalid in <int>[-100, 0, maxTimeoutMs + 1]) {
        final failure = validateTimeoutMs(invalid);
        expect(failure, isNotNull);
        expect(failure!.domain, FailureDomain.input);
        expect(failure.code, 'invalid_timeout');
      }
    });
  });

  group('validateMtu', () {
    test('accepts [23, 517] and rejects out-of-range values', () {
      expect(validateMtu(23), isNull);
      expect(validateMtu(247), isNull);
      expect(validateMtu(517), isNull);
      for (final invalid in <int>[-1, 0, 22, 518, 70000]) {
        final failure = validateMtu(invalid);
        expect(failure, isNotNull);
        expect(failure!.domain, FailureDomain.input);
        expect(failure.code, 'invalid_mtu');
      }
    });
  });

  group('validatePhyPreference', () {
    test('accepts non-empty TX/RX masks and rejects empty masks', () {
      final le2m = PhyMask(le1m: false, le2m: true, leCoded: false);
      final empty = PhyMask(le1m: false, le2m: false, leCoded: false);
      expect(
        validatePhyPreference(
          PhyPreference(
            tx: le2m,
            rx: le2m,
            codedOption: CodedPhyOption.noPreferred,
          ),
        ),
        isNull,
      );
      for (final invalid in <PhyPreference>[
        PhyPreference(
          tx: empty,
          rx: le2m,
          codedOption: CodedPhyOption.noPreferred,
        ),
        PhyPreference(
          tx: le2m,
          rx: empty,
          codedOption: CodedPhyOption.noPreferred,
        ),
      ]) {
        final failure = validatePhyPreference(invalid);
        expect(failure, isNotNull);
        expect(failure!.domain, FailureDomain.input);
        expect(failure.code, 'invalid_phy');
      }
    });
  });

  group('pullLaneStream', () {
    late List<Completer<int>> pulls;
    late List<int> received;
    late StreamSubscription<int> subscription;
    late int detaches;

    setUp(() {
      pulls = [];
      received = [];
      detaches = 0;
      subscription = pullLaneStream<int>(
        guard: LanePullGuard('another pull is pending'),
        nextEvent: (_) {
          final pull = Completer<int>();
          pulls.add(pull);
          return pull.future;
        },
        isTerminal: (value) => value == 2,
        onDetach: () => detaches++,
      ).listen(received.add);
    });

    tearDown(() => subscription.cancel());

    test(
      'holds the in-flight event until fully resumed, then pulls once',
      () async {
        subscription.pause();
        subscription.pause();
        pulls.single.complete(1);
        await Future<void>.delayed(Duration.zero);
        expect(pulls, hasLength(1));
        expect(received, isEmpty);
        subscription.resume();
        await Future<void>.delayed(Duration.zero);
        expect(pulls, hasLength(1));
        expect(detaches, 0);

        subscription.resume();
        await Future<void>.delayed(Duration.zero);
        expect(received, [1]);
        expect(pulls, hasLength(2));
        final done = subscription.asFuture<void>();
        pulls.last.complete(2);
        await done;
        expect(received, [1, 2]);
        expect(pulls, hasLength(2));
      },
    );

    test(
      'resume during a pull never overlaps it; paused timeout waits',
      () async {
        subscription.pause();
        subscription.resume();
        await Future<void>.delayed(Duration.zero);
        expect(pulls, hasLength(1));
        subscription.pause();
        pulls.single.completeError(
          const BlengOperationException(
            BlengFailureInfo(
              domain: FailureDomain.observation,
              code: 'bleng.timeout',
              message: 'idle',
            ),
          ),
        );
        await Future<void>.delayed(Duration.zero);
        expect(pulls, hasLength(1));
        subscription.resume();
        await Future<void>.delayed(Duration.zero);
        expect(pulls, hasLength(2));
        expect(received, isEmpty);
      },
    );

    test(
      'paused stream completes close cleanly without hanging on resume',
      () async {
        subscription.pause();
        pulls.single.complete(2);
        await Future<void>.delayed(Duration.zero);
        expect(received, isEmpty);
        final done = subscription.asFuture<void>();
        subscription.resume();
        await done;
        expect(received, [2]);
        expect(detaches, 0);
      },
    );

    for (final fails in [false, true]) {
      test(
        'cancel detaches once and ignores a late ${fails ? 'error' : 'event'}',
        () async {
          subscription.pause();
          await subscription.cancel();
          await subscription.cancel();
          expect(detaches, 1);
          if (fails) {
            pulls.single.completeError(StateError('late'));
          } else {
            pulls.single.complete(1);
          }
          await Future<void>.delayed(Duration.zero);
          expect(received, isEmpty);
          expect(pulls, hasLength(1));
          expect(detaches, 1);
        },
      );
    }
  });

  group('failure projections', () {
    test(
      'projects OperationBlengFfiException with platform details intact',
      () {
        final ex = ffi.OperationBlengFfiException(
          OperationFailure(
            domain: FailureDomain.operation,
            code: 'gatt.read_failed',
            message: 'ATT insufficient authentication',
            platformDetails: PlatformErrorDetails(
              platform: BlengPlatform.apple,
              code: 'CBATTError',
              name: 'insufficientAuthentication',
              message: 'Authentication is insufficient',
              status: 5,
              attCode: 0x05,
            ),
          ),
        );

        final projected = toFfiFailure(ex, 'fallback');
        expect(projected.domain, FailureDomain.operation);
        expect(projected.code, 'gatt.read_failed');
        expect(projected.message, 'ATT insufficient authentication');
        expect(projected.platform?.platform, BlengPlatform.apple);
        expect(projected.platform?.attCode, 0x05);

        final json = projected.toJson();
        expect(json['domain'], 'operation');
        expect(json['code'], 'gatt.read_failed');
        expect((json['platform'] as Map<String, Object?>)['platform'], 'apple');
      },
    );

    test('projects every CentralFfiException variant to canonical codes', () {
      final cases = <(ffi.CentralFfiException, String)>[
        (ffi.AlreadyStartedCentralFfiException(), 'central.already_started'),
        (ffi.ClosedCentralFfiException(), 'central.closed'),
        (ffi.BusyCentralFfiException(), 'central.busy'),
        (ffi.TimeoutCentralFfiException('timed out'), 'central.timeout'),
        (
          ffi.ResourcesNotZeroCentralFfiException(
            const <ffi.ForeignResourceCount>[],
          ),
          'central.resources_not_zero',
        ),
        (
          ffi.StartupCleanupCentralFfiException(primary: 'a', cleanup: 'b'),
          'central.startup_cleanup_failed',
        ),
        (
          ffi.RetirementCleanupCentralFfiException(
            primary: 'a',
            additional: 'b',
          ),
          'central.retirement_cleanup_failed',
        ),
        (ffi.PlatformCentralFfiException('boom'), 'central.platform_failure'),
      ];

      for (final (exception, expectedCode) in cases) {
        final projected = toCentralFailure(exception);
        expect(projected.domain, FailureDomain.lifecycle);
        expect(projected.code, expectedCode);
      }
    });

    test('includes non-zero resource counts in ResourcesNotZero message', () {
      final projected = toCentralFailure(
        ffi.ResourcesNotZeroCentralFfiException(<ffi.ForeignResourceCount>[
          ffi.ForeignResourceCount(name: 'connections', count: 2),
          ffi.ForeignResourceCount(name: 'scans', count: 1),
        ]),
      );
      expect(projected.code, 'central.resources_not_zero');
      expect(projected.message, contains('connections=2'));
      expect(projected.message, contains('scans=1'));
    });

    test('projects unexpected exceptions to bridge_failure', () {
      final projected = toFfiFailure(StateError('unexpected'), 'bridge down');
      expect(projected.domain, FailureDomain.delivery);
      expect(projected.code, 'bridge_failure');
      expect(projected.message, 'bridge down');
    });
  });

  group('end reason projections', () {
    test('maps scan, connection, stream, and notification end reasons', () {
      expect(
        toScanEnd(
          ffi.ForeignScanEnd(reason: ffi.ForeignScanEndReason.overflow),
        ).reason,
        BlengEndReason.overflowed,
      );
      expect(
        toConnectionEnd(
          ffi.ForeignConnectionEnd(reason: ConnectionEndReason.unrequested),
        ).reason,
        BlengEndReason.unrequested,
      );
      expect(
        toStreamEnd(ffi.ForeignStreamEndReason.ownerClosed).reason,
        BlengEndReason.ownerClosed,
      );
      expect(
        toStreamEnd(ffi.ForeignStreamEndReason.detached).reason,
        BlengEndReason.detached,
      );
      expect(
        notificationEndReasonOf(ffi.ForeignNotificationEndReason.disabled),
        BlengEndReason.requested,
      );
      expect(
        notificationEndReasonOf(
          ffi.ForeignNotificationEndReason.gattInvalidated,
        ),
        BlengEndReason.gattInvalidated,
      );
    });
  });
}
