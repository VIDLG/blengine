import { BlengError, isBlengTimeout } from "./errors";
import { WATCH_TIMEOUT_MS, call } from "./transport";
import type {
  AdapterNextView,
  AdapterView,
  ConnectionEndedView,
  StartView,
  StopListening,
} from "./types";

/**
 * Adapter state changes, as JavaScript sugar over `adapterNext`.
 *
 * Pass `fromVersion` from `initialize()`/`status()` to avoid missing transitions between seeding
 * the UI and starting this watcher; when omitted, reads the current version from `status()`.
 */
export async function watchAdapter(
  onEvent: (adapter: AdapterView) => void,
  fromVersion?: number,
  onError?: (error: unknown) => void,
): Promise<StopListening> {
  if (fromVersion !== undefined && (!Number.isSafeInteger(fromVersion) || fromVersion < 0)) {
    throw new BlengError({
      domain: "input",
      code: "invalid_id",
      message: "adapter version must be a non-negative integer",
    });
  }
  let version = fromVersion ?? (await call<StartView>("status")).adapterVersion;
  let stopped = false;
  void (async () => {
    while (!stopped) {
      let next: AdapterNextView;
      try {
        next = await call<AdapterNextView>("adapter_next", {
          after: version,
          timeoutMs: WATCH_TIMEOUT_MS,
        });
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
      version = next.version;
      if (!stopped) {
        try {
          onEvent(next.adapter);
        } catch {
          // Isolate subscriber errors so they never kill the adapter watch loop.
        }
      }
    }
  })();
  return () => {
    stopped = true;
  };
}

/**
 * A link's end, as JavaScript sugar over `connectionEnd`.
 *
 * The end is a retained fact: this resolves with it once, even when it happened before the watcher
 * started. A timeout is idle and retried; retirement or an unknown link stops the watcher and
 * forwards the error to `onError` when supplied.
 */
export async function watchEnd(
  connection: string,
  onEvent: (event: ConnectionEndedView) => void,
  onError?: (error: unknown) => void,
): Promise<StopListening> {
  let stopped = false;
  void (async () => {
    while (!stopped) {
      let end: ConnectionEndedView;
      try {
        end = await call<ConnectionEndedView>("connection_end", {
          connection,
          timeoutMs: WATCH_TIMEOUT_MS,
        });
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
      if (!stopped) {
        try {
          onEvent(end);
        } catch {
          // Isolate subscriber errors from watcher teardown.
        }
      }
      return;
    }
  })();
  return () => {
    stopped = true;
  };
}
