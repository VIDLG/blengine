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
  BlengCompanionPresence(
    ffi.CentralCompanionPresenceObservationInterface presence,
  ) : _cursor = SinglePullCursor<ffi.ForeignCompanionPresenceObservation,
            BlengCompanionPresenceEvent, BlengCompanionPresenceEnded>(
          busyMessage: 'another companion presence pull is pending',
          bridgeMessage: 'Native adapter bridge failed.',
          detachedEvent: () => const BlengCompanionPresenceEnded(
            BlengEnd(reason: BlengEndReason.detached),
          ),
          pullRaw: (timeoutMs) =>
              presence.nextObservation(timeoutMs: timeoutMs),
          decode: (obs) {
            if (obs is ffi.PresenceForeignCompanionPresenceObservation) {
              return BlengCompanionPresenceChanged(obs.presence);
            }
            if (obs is ffi.EndedForeignCompanionPresenceObservation) {
              return BlengCompanionPresenceEnded(toStreamEnd(obs.reason));
            }
            throw BlengOperationException(adapterBridgeFailure());
          },
          detachNative: presence.detach,
        );

  final SinglePullCursor<ffi.ForeignCompanionPresenceObservation,
      BlengCompanionPresenceEvent, BlengCompanionPresenceEnded> _cursor;

  /// Pulls the next companion presence transition or terminal event within [timeout].
  Future<BlengCompanionPresenceEvent> nextEvent([
    Duration timeout = defaultOperationTimeout,
  ]) =>
      _cursor.nextEvent(timeout);

  /// Exposes this observation cursor as a Dart [Stream].
  Stream<BlengCompanionPresenceEvent> events({
    Duration pollTimeout = defaultStreamPollTimeout,
  }) =>
      _cursor.events(pollTimeout: pollTimeout);

  /// Detaches this local observation cursor.
  void detach() => _cursor.detach();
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
