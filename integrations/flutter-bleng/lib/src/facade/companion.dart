import '../generated/bleng_core.dart' as core;
import '../generated/bleng_ffi.dart' as ffi;
import 'adapter.dart';
import 'errors.dart';

/// One event yielded by [BlengCompanionPresence].
sealed class BlengCompanionPresenceEvent {
  const BlengCompanionPresenceEvent();
}

/// An edge-triggered companion presence transition.
final class BlengCompanionPresenceChanged extends BlengCompanionPresenceEvent {
  const BlengCompanionPresenceChanged(this.presence);

  final core.CompanionPresence presence;

  bool get present => presence.present;
  String get key => presence.key;
  String? get localName => presence.localName;
}

/// Terminal event on a companion presence lane.
final class BlengCompanionPresenceEnded extends BlengCompanionPresenceEvent {
  const BlengCompanionPresenceEnded(this.end);

  final BlengEnd end;
}

/// Companion presence observation pull cursor and [Stream] view.
class BlengCompanionPresence {
  BlengCompanionPresence(this._presence);

  final ffi.CentralCompanionPresenceObservationInterface _presence;
  final _guard = LanePullGuard('another companion presence pull is pending');

  /// Pulls the next companion presence transition or terminal event within [timeout].
  Future<BlengCompanionPresenceEvent> nextEvent([
    Duration timeout = defaultOperationTimeout,
  ]) async {
    final timeoutMs = durationToTimeoutMs(timeout);
    _guard.acquire();
    try {
      final obs = await _presence.nextObservation(timeoutMs: timeoutMs);
      if (obs is ffi.PresenceForeignCompanionPresenceObservation) {
        return BlengCompanionPresenceChanged(obs.presence);
      }
      if (obs is ffi.EndedForeignCompanionPresenceObservation) {
        return BlengCompanionPresenceEnded(toStreamEnd(obs.reason));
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
  Stream<BlengCompanionPresenceEvent> events({
    Duration pollTimeout = defaultStreamPollTimeout,
  }) =>
      pullLaneStream<BlengCompanionPresenceEvent>(
        guard: _guard,
        nextEvent: nextEvent,
        isTerminal: (event) => event is BlengCompanionPresenceEnded,
        onDetach: detach,
        pollTimeout: pollTimeout,
      );

  /// Detaches this local observation cursor.
  void detach() {
    try {
      _presence.detach();
    } catch (_) {
      // Detach is observation-only; nothing native to tear down.
    }
  }
}

BlengCompanionPresence submitCompanionPresence(LaneOwner owner) {
  if (!owner.isAvailable()) {
    throw BlengOperationException(centralClosedFailure());
  }
  try {
    return BlengCompanionPresence(
      owner.central.beginObserveCompanionPresence(),
    );
  } catch (error) {
    throw BlengOperationException(
      toFfiFailure(error, 'Native adapter bridge failed.'),
    );
  }
}
