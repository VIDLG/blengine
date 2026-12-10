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

  group('failure projections', () {
    test('projects OperationBlengFfiException with platform details intact', () {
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
    });

    test('projects every CentralFfiException variant to canonical codes', () {
      final cases = <(ffi.CentralFfiException, String)>[
        (ffi.AlreadyStartedCentralFfiException(), 'central.already_started'),
        (ffi.ClosedCentralFfiException(), 'central.closed'),
        (ffi.BusyCentralFfiException(), 'central.busy'),
        (ffi.TimeoutCentralFfiException('timed out'), 'central.timeout'),
        (
          ffi.ResourcesNotZeroCentralFfiException(const <ffi.ForeignResourceCount>[]),
          'central.resources_not_zero',
        ),
        (
          ffi.StartupCleanupCentralFfiException(primary: 'a', cleanup: 'b'),
          'central.startup_cleanup_failed',
        ),
        (
          ffi.RetirementCleanupCentralFfiException(primary: 'a', additional: 'b'),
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
        toScanEnd(ffi.ForeignScanEnd(reason: ffi.ForeignScanEndReason.overflow))
            .reason,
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
        notificationEndReasonOf(ffi.ForeignNotificationEndReason.gattInvalidated),
        BlengEndReason.gattInvalidated,
      );
    });
  });
}
