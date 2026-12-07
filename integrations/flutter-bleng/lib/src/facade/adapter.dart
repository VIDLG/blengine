import '../generated/bleng_core.dart' as core;
import '../generated/bleng_ffi.dart' as ffi;
import 'errors.dart';

/// Owner capability shared by adapter, inventory, and companion lanes.
class LaneOwner {
  const LaneOwner({required this.central, required this.isAvailable});

  final ffi.CentralInterface central;
  final bool Function() isAvailable;
}

/// Submission result of [BlengCentral.beginAdapterObservation].
class BlengAdapterObservationSubmission {
  const BlengAdapterObservationSubmission({
    this.adapterObservation,
    this.failure,
  });

  final BlengAdapterObservation? adapterObservation;
  final BlengFailureInfo? failure;
}

/// One observation pulled from [BlengAdapterObservation.nextEvent].
class BlengAdapterNext {
  const BlengAdapterNext({this.snapshot, this.ended, this.failure});

  final core.AdapterSnapshot? snapshot;
  final BlengEnd? ended;
  final BlengFailureInfo? failure;
}

/// Adapter state/authorization observation pull cursor.
class BlengAdapterObservation {
  BlengAdapterObservation(this._observation);

  final ffi.CentralAdapterObservationInterface _observation;

  Future<BlengAdapterNext> nextEvent(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengAdapterNext(failure: invalidTimeout);
    }
    try {
      final obs = await _observation.nextObservation(timeoutMs: timeoutMs);
      if (obs is ffi.SnapshotForeignAdapterObservation) {
        return BlengAdapterNext(snapshot: obs.snapshot);
      }
      if (obs is ffi.EndedForeignAdapterObservation) {
        return BlengAdapterNext(ended: toStreamEnd(obs.reason));
      }
      return BlengAdapterNext(failure: adapterBridgeFailure());
    } catch (error) {
      return BlengAdapterNext(
        failure: toFfiFailure(error, 'Native adapter bridge failed.'),
      );
    }
  }

  void detach() {
    try {
      _observation.detach();
    } catch (_) {
      // Detach is observation-only; nothing native to tear down.
    }
  }

  void dispose() => detach();
}

BlengAdapterObservationSubmission submitAdapterObservation(LaneOwner owner) {
  if (!owner.isAvailable()) {
    return BlengAdapterObservationSubmission(failure: laneUnavailable());
  }
  try {
    final observation = owner.central.beginObserveAdapter();
    return BlengAdapterObservationSubmission(
      adapterObservation: BlengAdapterObservation(observation),
    );
  } catch (error) {
    return BlengAdapterObservationSubmission(
      failure: toFfiFailure(error, 'Native adapter bridge failed.'),
    );
  }
}
