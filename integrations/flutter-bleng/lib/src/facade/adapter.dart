import '../generated/bleng_core.dart' as core;
import '../generated/bleng_ffi.dart' as ffi;
import 'errors.dart';

/// Owner capability shared by adapter, inventory, and companion lanes.
class LaneOwner {
  const LaneOwner({
    required this.central,
    required this.isAvailable,
    this.isObservationOpen,
  });

  final ffi.CentralInterface central;
  final bool Function() isAvailable;
  final bool Function()? isObservationOpen;
}

/// One event yielded by [BlengAdapterObservation].
sealed class BlengAdapterEvent {
  const BlengAdapterEvent();
}

/// An updated adapter state/authorization snapshot.
final class BlengAdapterSnapshotEvent extends BlengAdapterEvent {
  const BlengAdapterSnapshotEvent(this.snapshot);

  final core.AdapterSnapshot snapshot;
}

/// Terminal event on an adapter observation lane.
final class BlengAdapterEnded extends BlengAdapterEvent {
  const BlengAdapterEnded(this.end);

  final BlengEnd end;
}

/// Adapter state/authorization observation pull cursor and [Stream] view.
class BlengAdapterObservation {
  BlengAdapterObservation(this._observation);

  final ffi.CentralAdapterObservationInterface _observation;
  final _guard = LanePullGuard('another adapter pull is pending');

  /// Pulls the next adapter snapshot or terminal event within [timeout].
  Future<BlengAdapterEvent> nextEvent([
    Duration timeout = defaultOperationTimeout,
  ]) async {
    final timeoutMs = durationToTimeoutMs(timeout);
    _guard.acquire();
    try {
      final obs = await _observation.nextObservation(timeoutMs: timeoutMs);
      if (obs is ffi.SnapshotForeignAdapterObservation) {
        return BlengAdapterSnapshotEvent(obs.snapshot);
      }
      if (obs is ffi.EndedForeignAdapterObservation) {
        return BlengAdapterEnded(toStreamEnd(obs.reason));
      }
      throw BlengOperationException(adapterBridgeFailure());
    } on BlengOperationException {
      rethrow;
    } catch (error) {
      throw BlengOperationException(
        toFfiFailure(error, 'Native adapter bridge failed.'),
      );
    } finally {
      _guard.release();
    }
  }

  /// Exposes this observation cursor as a Dart [Stream].
  ///
  /// Cancelling the stream subscription detaches this local cursor.
  Stream<BlengAdapterEvent> events({
    Duration pollTimeout = defaultStreamPollTimeout,
  }) =>
      pullLaneStream<BlengAdapterEvent>(
        guard: _guard,
        nextEvent: nextEvent,
        isTerminal: (event) => event is BlengAdapterEnded,
        onDetach: detach,
        pollTimeout: pollTimeout,
      );

  /// Detaches this local observation cursor.
  void detach() {
    try {
      _observation.detach();
    } catch (_) {
      // Detach is observation-only; nothing native to tear down.
    }
  }
}

BlengAdapterObservation submitAdapterObservation(LaneOwner owner) {
  if (!owner.isAvailable()) {
    throw BlengOperationException(centralClosedFailure());
  }
  try {
    return BlengAdapterObservation(owner.central.beginObserveAdapter());
  } catch (error) {
    throw BlengOperationException(
      toFfiFailure(error, 'Native adapter bridge failed.'),
    );
  }
}
