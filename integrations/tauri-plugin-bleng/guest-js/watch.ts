import type {
  BlengAdapterEvent,
  BlengAdapterObservation,
  BlengCentral,
  BlengConnection,
  BlengEnd,
} from "./bleng-types";
import { isBlengTimeout } from "./errors";
import { WATCH_TIMEOUT_MS } from "./transport";

/** Stops a local watch loop. Never cancels a native BLE operation. */
export type StopWatching = () => void;

/**
 * Delivers every adapter change after the call for a {@link BlengCentral}, matching
 * `@blengine/react-native`'s `watchAdapter`.
 */
export function watchAdapter(
  central: BlengCentral,
  listener: (event: BlengAdapterEvent) => void,
  onError?: (error: unknown) => void,
): StopWatching {
  let lane: BlengAdapterObservation;
  try {
    lane = central.beginAdapterObservation();
  } catch (error) {
    try {
      onError?.(error);
    } catch {
      // Isolate callback exceptions.
    }
    return () => {};
  }

  let stopped = false;
  void (async () => {
    while (!stopped) {
      let event: BlengAdapterEvent;
      try {
        event = await lane.nextEvent(WATCH_TIMEOUT_MS);
      } catch (error) {
        if (stopped) return;
        if (isBlengTimeout(error)) continue;
        stopped = true;
        try {
          onError?.(error);
        } catch {
          // Isolate error-handler exceptions.
        }
        return;
      }
      if (stopped) return;
      if (event.kind === "ended") stopped = true;
      try {
        listener(event);
      } catch {
        // Isolate subscriber exceptions so the pull loop never triggers an unhandled rejection.
      }
    }
  })();

  return () => {
    if (stopped) return;
    stopped = true;
    try {
      lane.detach();
    } catch {
      // Best-effort observation cleanup.
    }
  };
}

interface EndSubscriber {
  active: boolean;
  listener: (ended: BlengEnd) => void;
  onError?: (error: unknown) => void;
}

interface EndCoordinator {
  subscribers: Set<EndSubscriber>;
  settled?: BlengEnd;
  running: boolean;
}

const endCoordinators = new WeakMap<BlengConnection, EndCoordinator>();

function startEndPump(connection: BlengConnection, coordinator: EndCoordinator): void {
  if (coordinator.running || coordinator.settled !== undefined) {
    return;
  }
  coordinator.running = true;
  void (async () => {
    try {
      while (coordinator.subscribers.size > 0 && coordinator.settled === undefined) {
        let ended: BlengEnd;
        try {
          ended = await connection.awaitEnd(WATCH_TIMEOUT_MS);
        } catch (error) {
          if (isBlengTimeout(error)) {
            continue;
          }
          const targets = Array.from(coordinator.subscribers);
          coordinator.subscribers.clear();
          for (const sub of targets) {
            if (!sub.active) continue;
            sub.active = false;
            try {
              sub.onError?.(error);
            } catch {
              // Isolate error-handler exceptions.
            }
          }
          return;
        }
        coordinator.settled = ended;
        const targets = Array.from(coordinator.subscribers);
        coordinator.subscribers.clear();
        for (const sub of targets) {
          if (!sub.active) continue;
          sub.active = false;
          try {
            sub.listener(ended);
          } catch {
            // Isolate subscriber exceptions.
          }
        }
        return;
      }
    } finally {
      coordinator.running = false;
      if (coordinator.subscribers.size > 0 && coordinator.settled === undefined) {
        startEndPump(connection, coordinator);
      }
    }
  })();
}

/**
 * Delivers one {@link BlengConnection}'s retained end as a callback, matching
 * `@blengine/react-native`'s `watchEnd`.
 */
export function watchEnd(
  connection: BlengConnection,
  listener: (ended: BlengEnd) => void,
  onError?: (error: unknown) => void,
): StopWatching {
  let coordinator = endCoordinators.get(connection);
  if (coordinator === undefined) {
    coordinator = { subscribers: new Set(), running: false };
    endCoordinators.set(connection, coordinator);
  }
  const settled = coordinator.settled;
  if (settled !== undefined) {
    let cancelled = false;
    queueMicrotask(() => {
      if (cancelled) return;
      try {
        listener(settled);
      } catch {
        // Isolate subscriber exceptions.
      }
    });
    return () => {
      cancelled = true;
    };
  }
  const subscriber: EndSubscriber =
    onError === undefined ? { active: true, listener } : { active: true, listener, onError };
  coordinator.subscribers.add(subscriber);
  startEndPump(connection, coordinator);
  return () => {
    subscriber.active = false;
    coordinator.subscribers.delete(subscriber);
  };
}
