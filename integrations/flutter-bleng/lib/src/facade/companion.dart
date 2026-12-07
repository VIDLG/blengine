import '../generated/bleng_ffi.dart' as ffi;
import 'adapter.dart';
import 'errors.dart';

/// Submission result of [BlengCentral.beginCompanionPresence].
class BlengCompanionPresenceSubmission {
  const BlengCompanionPresenceSubmission({
    this.companionPresence,
    this.failure,
  });

  final BlengCompanionPresence? companionPresence;
  final BlengFailureInfo? failure;
}

/// One observation pulled from [BlengCompanionPresence.nextEvent].
class BlengCompanionPresenceNext {
  const BlengCompanionPresenceNext({
    this.present,
    this.key,
    this.localName,
    this.ended,
    this.failure,
  });

  final bool? present;
  final String? key;
  final String? localName;
  final BlengEnd? ended;
  final BlengFailureInfo? failure;
}

/// Companion presence observation pull cursor.
class BlengCompanionPresence {
  BlengCompanionPresence(this._presence);

  final ffi.CentralCompanionPresenceObservationInterface _presence;

  Future<BlengCompanionPresenceNext> nextEvent(int timeoutMs) async {
    final invalidTimeout = validateTimeoutMs(timeoutMs);
    if (invalidTimeout != null) {
      return BlengCompanionPresenceNext(failure: invalidTimeout);
    }
    try {
      final obs = await _presence.nextObservation(timeoutMs: timeoutMs);
      if (obs is ffi.PresenceForeignCompanionPresenceObservation) {
        final presence = obs.presence;
        return BlengCompanionPresenceNext(
          present: presence.present,
          key: presence.key,
          localName: presence.localName,
        );
      }
      if (obs is ffi.EndedForeignCompanionPresenceObservation) {
        return BlengCompanionPresenceNext(ended: toStreamEnd(obs.reason));
      }
      return BlengCompanionPresenceNext(failure: adapterBridgeFailure());
    } catch (error) {
      return BlengCompanionPresenceNext(
        failure: toFfiFailure(error, 'Native adapter bridge failed.'),
      );
    }
  }

  void detach() {
    try {
      _presence.detach();
    } catch (_) {
      // Detach is observation-only; nothing native to tear down.
    }
  }

  void dispose() => detach();
}

BlengCompanionPresenceSubmission submitCompanionPresence(LaneOwner owner) {
  if (!owner.isAvailable()) {
    return BlengCompanionPresenceSubmission(failure: laneUnavailable());
  }
  try {
    final presence = owner.central.beginObserveCompanionPresence();
    return BlengCompanionPresenceSubmission(
      companionPresence: BlengCompanionPresence(presence),
    );
  } catch (error) {
    return BlengCompanionPresenceSubmission(
      failure: toFfiFailure(error, 'Native adapter bridge failed.'),
    );
  }
}
