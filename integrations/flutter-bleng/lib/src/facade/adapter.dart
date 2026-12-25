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
  BlengAdapterObservation(ffi.CentralAdapterObservationInterface observation)
      : _cursor = SinglePullCursor<ffi.ForeignAdapterObservation,
            BlengAdapterEvent, BlengAdapterEnded>(
          busyMessage: 'another adapter pull is pending',
          bridgeMessage: 'Native adapter bridge failed.',
          detachedEvent: () =>
              const BlengAdapterEnded(BlengEnd(reason: BlengEndReason.detached)),
          pullRaw: (timeoutMs) =>
              observation.nextObservation(timeoutMs: timeoutMs),
          decode: (obs) {
            if (obs is ffi.SnapshotForeignAdapterObservation) {
              return BlengAdapterSnapshotEvent(obs.snapshot);
            }
            if (obs is ffi.EndedForeignAdapterObservation) {
              return BlengAdapterEnded(toStreamEnd(obs.reason));
            }
            throw BlengOperationException(adapterBridgeFailure());
          },
          detachNative: observation.detach,
        );

  final SinglePullCursor<ffi.ForeignAdapterObservation, BlengAdapterEvent,
      BlengAdapterEnded> _cursor;

  /// Pulls the next adapter snapshot or terminal event within [timeout].
  Future<BlengAdapterEvent> nextEvent([
    Duration timeout = defaultOperationTimeout,
  ]) =>
      _cursor.nextEvent(timeout);

  /// Exposes this observation cursor as a Dart [Stream].
  ///
  /// Cancelling the stream subscription detaches this local cursor.
  Stream<BlengAdapterEvent> events({
    Duration pollTimeout = defaultStreamPollTimeout,
  }) =>
      _cursor.events(pollTimeout: pollTimeout);

  /// Detaches this local observation cursor.
  void detach() => _cursor.detach();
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
