import { isServerFrame, isValidWsToken, type ClientRequest, type ServerFrame } from "@/protocol";
import { tauriTransport } from "@/tauri";

/**
 * One command channel.
 *
 * Two hosts, one UI: the daemon serves this page over a WebSocket (frames), and a Tauri
 * webview calls the plugin's **typed API**. Components and the state machine never see the
 * difference: this module is the only place that knows which host it is talking to.
 */
export interface Transport {
  /** True only for local dispatch acceptance, never a remote acknowledgement. */
  send(request: ClientRequest): boolean;
  close(): void;
}

/** A local observation failure carries its scope without inventing a wire invalidation. */
export type TransportFrame = Exclude<ServerFrame, { type: "error" }> | (
  Extract<ServerFrame, { type: "error" }> & {
    lostGattObservation?: { connection: string; session: string };
  }
);

/** Events a transport reports. They must not fire synchronously inside the factory. */
export interface TransportEvents {
  onOpen: () => void;
  onFrame: (frame: TransportFrame) => void;
  /** `opened` is false when the channel never came up (a refused handshake). */
  onClose: (opened: boolean) => void;
}

export type TransportFactory = (events: TransportEvents) => Transport;

/** Tauri injects this marker into the webview; browsers never have it. */
export function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

/**
 * The browser carrier: a same-origin WebSocket, with the per-install token offered
 * as the `bleng-token.<token>` subprotocol (never a URL).
 */
export function webSocketTransport(token: string, events: TransportEvents): Transport {
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  let socket: WebSocket;
  try {
    if (!isValidWsToken(token)) {
      throw new SyntaxError("invalid WebSocket subprotocol token");
    }
    socket = new WebSocket(`${scheme}://${location.host}/ws`, [`bleng-token.${token}`]);
  } catch {
    queueMicrotask(() => events.onClose(false));
    return {
      send: () => false,
      close: () => {},
    };
  }
  let opened = false;

  socket.addEventListener("open", () => {
    opened = true;
    events.onOpen();
  });
  socket.addEventListener("message", (event) => {
    let parsed: unknown;
    try {
      parsed = JSON.parse(String(event.data));
    } catch {
      return;
    }
    if (!isServerFrame(parsed)) {
      return;
    }
    events.onFrame(parsed);
  });
  socket.addEventListener("error", () => socket.close());
  socket.addEventListener("close", () => events.onClose(opened));

  return {
    send(request) {
      if (socket.readyState !== WebSocket.OPEN) return false;
      socket.send(JSON.stringify(request));
      return true;
    },
    close() {
      socket.close();
    },
  };
}

/**
 * WebSocket inside the daemon's page, the plugin's typed API inside a Tauri webview.
 *
 * `tauri.ts` folds typed results back into frames, because *this dashboard* speaks frames and
 * predates the typed adapter. That translation belongs to the sample: a real Tauri app calls
 * `@blengine/tauri-bleng` directly. The import is static and the branch is taken at call time, so a
 * browser page ships the module without ever executing it.
 */
export function defaultTransport(token: string, events: TransportEvents): Transport {
  return isTauri() ? tauriTransport(events) : webSocketTransport(token, events);
}
