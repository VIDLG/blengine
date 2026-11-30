import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  PROTOCOL_VERSION,
  describeMtu,
  describeValue,
  scanSession,
  type ClientRequest,
  type DeviceRecordDto,
  type GattService,
  type OperationKind,
  type ServerFrame,
  type AdapterSnapshot,
} from "@/protocol";
import { defaultTransport, isTauri, webSocketTransport, type Transport, type TransportFactory } from "@/transport";

export type Phase = "idle" | "connecting" | "connected" | "reconnecting" | "rejected" | "stopped";

export interface Advertisement {
  peripheral: string;
  name: string | null;
  rssi: number | null;
  services: string[];
  count: number;
}

/**
 * The adapter snapshot as this page's table wants it: the wire's own `AdapterDto`, with the two
 * long authorisation names shortened for the column headings. `hello` and `adapter` both carry an
 * `AdapterDto`, so both go through here.
 */
function adaptAdapter(snapshot: AdapterSnapshot): DaemonState["adapter"] {
  return {
    state: snapshot.state,
    scanAuth: snapshot.scan_authorization,
    linkAuth: snapshot.connection_authorization,
    name: snapshot.name,
  };
}

/** Everything this page knows about one connection the lease owns. */
export interface ConnectionView {
  connection: string;
  gattSession: string | null;
  services: GattService[];
  /** characteristic id → subscription id */
  subscriptions: Record<string, string>;
  /** "c<id>", "d<id>", "rssi", "mtu", "bond" → rendered value */
  values: Record<string, string>;
}

export interface LogLine {
  at: string;
  text: string;
}

/**
 * The platform-identity adoption this page last asked for, and what came back.
 *
 * `adopt_platform` is the one inventory request that is not local: the backend asks the platform
 * whether it knows the identity, so it has a wait and a typed refusal. A local key adoption never
 * touches this record — the frame's own `source` says which request answered, so the page never
 * infers it from ordering.
 */
export interface PlatformAdoption {
  /**
   * The identity this page asked for. `null` when an answer arrived without a request this page
   * made (a reloaded page mid-flight): the frame still says what answered, so the fact is not lost.
   */
  platformId: string | null;
  phase: "pending" | "answered" | "failed";
  /** The key the backend resolved, once it answered. */
  key: string | null;
  /** The refusal this page rendered, once the backend answered with an error. */
  detail: string | null;
}

export interface DaemonState {
  phase: Phase;
  note: string;
  host: { client: string; platform: string; contract: number } | null;
  adapter: { state: string; scanAuth: string; linkAuth: string; name: string | null } | null;
  scanning: boolean;
  scanSession: string | null;
  advertisements: Advertisement[];
  /**
   * The request whose terminal this client is still waiting for, if any. The daemon
   * accepts `cancel` for every operation; the dashboard only issues `connect` as a long
   * wait, so that is the one it tracks.
   */
  pending: OperationKind | null;
  /** Every connection this lease owns, keyed by the daemon's connection id. */
  connections: Record<string, ConnectionView>;
  /** The connection the Connection section shows; a view choice, not a daemon request. */
  activeConnection: string | null;
  devices: DeviceRecordDto[];
  devicesKind: string | null;
  /** The last platform-identity adoption this page asked for, or `null` before the first one. */
  platformAdopt: PlatformAdoption | null;
  /**
   * How many links this page has seen end, requested or not.
   *
   * A repeated-end scene cannot witness its own cycle from `connection`: the row appears and
   * disappears faster than a poll, and the previous cycle's end is already on screen. This
   * counter only grows, so "the third end happened" is a fact a plan can wait for.
   */
  linkEnds: number;
  log: LogLine[];
  fatal: boolean;
}

const MAX_LOG = 200;
const MAX_ADVERTISEMENTS = 200;
const HANDSHAKE_ATTEMPTS = 5;
const REATTACH_DELAY_MS = 1500;

export function initialState(): DaemonState {
  return {
    phase: "idle",
    note: "",
    host: null,
    adapter: null,
    scanning: false,
    scanSession: null,
    advertisements: [],
    pending: null,
    connections: {},
    activeConnection: null,
    devices: [],
    devicesKind: null,
    platformAdopt: null,
    linkEnds: 0,
    log: [],
    fatal: false,
  };
}

function pushLog(state: DaemonState, text: string): LogLine[] {
  const log = [...state.log, { at: new Date().toLocaleTimeString(), text }];
  return log.length > MAX_LOG ? log.slice(log.length - MAX_LOG) : log;
}

function emptyView(connection: string): ConnectionView {
  return { connection, gattSession: null, services: [], subscriptions: {}, values: {} };
}

/**
 * Applies a frame about one connection.
 *
 * A frame for a connection this page never saw added still creates its view: the daemon
 * knows a link the page does not, and dropping the value would be a silent loss.
 */
function withView(
  state: DaemonState,
  connection: string,
  update: (view: ConnectionView) => ConnectionView,
): DaemonState {
  const view = state.connections[connection] ?? emptyView(connection);
  return {
    ...state,
    connections: { ...state.connections, [connection]: update(view) },
  };
}

/** Drops a connection and moves the view choice to one that still exists. */
function withoutView(state: DaemonState, connection: string): DaemonState {
  const connections = { ...state.connections };
  delete connections[connection];
  const activeConnection =
    state.activeConnection === connection
      ? (Object.keys(connections)[0] ?? null)
      : state.activeConnection;
  return { ...state, connections, activeConnection };
}

/**
 * Folds one daemon frame into the UI state. Exported so the frame→state mapping can
 * be tested without a browser or a socket.
 */
export function apply(state: DaemonState, frame: ServerFrame): DaemonState {
  switch (frame.type) {
    case "hello": {
      // A reattach restores what the lease still owned: connections and subscriptions
      // survive the grace window. The GATT topology does not — it is a machine fact and
      // must be re-discovered — but a view this page already holds is kept as it is.
      const restored = frame.connections;
      const connections: Record<string, ConnectionView> = {};
      for (const id of restored) {
        const existing = state.connections[id];
        connections[id] = existing
          ? { ...existing, subscriptions: { ...existing.subscriptions } }
          : emptyView(id);
      }
      for (const record of frame.subscriptions) {
        const view = connections[record.connection];
        if (view) {
          view.subscriptions[record.characteristic] = record.subscription;
        }
      }
      const activeConnection =
        state.activeConnection && connections[state.activeConnection]
          ? state.activeConnection
          : (restored[0] ?? null);
      return {
        ...state,
        host: {
          client: frame.client_id,
          platform: frame.platform,
          contract: frame.contract_version,
        },
        adapter: adaptAdapter(frame.adapter),
        scanSession: scanSession(frame.scan),
        scanning: scanSession(frame.scan) !== null,
        pending: null,
        connections,
        activeConnection,
        note:
          restored.length > 0
            ? `reattached to connection ${restored.join(", ")} — discover GATT again`
            : state.note,
      };
    }
    case "adapter":
      return {
        ...state,
        adapter: adaptAdapter(frame.adapter),
        log: pushLog(
          state,
          `adapter: ${frame.adapter.state} (scan ${frame.adapter.scan_authorization})`,
        ),
      };
    case "adapter_set":
      return {
        ...state,
        log: pushLog(state, `radio ${frame.enabled ? "on" : "off"} requested`),
      };
    case "scan_started":
      return {
        ...state,
        scanning: true,
        scanSession: frame.session,
        note: `scanning (session ${frame.session})`,
        advertisements: [],
        log: pushLog(state, `scan started: session ${frame.session}`),
      };
    case "watching":
      return {
        ...state,
        scanning: true,
        scanSession: frame.session,
        note: `watching session ${frame.session}`,
        log: pushLog(state, `watching session ${frame.session}`),
      };
    case "busy":
      return {
        ...state,
        note: `scan is owned by ${frame.owner}`,
        log: pushLog(state, `scan busy: owner ${frame.owner}`),
      };
    case "event": {
      const index = state.advertisements.findIndex(
        (item) => item.peripheral === frame.peripheral,
      );
      const existing = index >= 0 ? state.advertisements[index] : undefined;
      const updated: Advertisement = {
        peripheral: frame.peripheral,
        name: frame.name ?? existing?.name ?? null,
        rssi: frame.rssi,
        services: frame.services.length > 0 ? frame.services : (existing?.services ?? []),
        count: (existing?.count ?? 0) + 1,
      };
      const advertisements =
        index >= 0
          ? state.advertisements.map((item, position) => (position === index ? updated : item))
          : [...state.advertisements, updated].slice(-MAX_ADVERTISEMENTS);
      return { ...state, advertisements };
    }
    case "scan_done":
      return {
        ...state,
        scanning: false,
        scanSession: null,
        note: "scan finished",
        log: pushLog(state, `scan finished: session ${frame.session}`),
      };
    case "stop_requested":
      return {
        ...state,
        note: "stop requested",
        log: pushLog(state, `stop requested: session ${frame.session}`),
      };
    case "connected":
      return {
        ...state,
        pending: null,
        // A new link always starts with an empty view: its GATT topology and ids are new.
        connections: { ...state.connections, [frame.connection]: emptyView(frame.connection) },
        activeConnection: frame.connection,
        log: pushLog(state, `connected: ${frame.connection}`),
      };
    case "cancel_result":
      return {
        ...state,
        // A refused cancel leaves the request in flight; an accepted one keeps `pending`
        // until the operation's own terminal arrives.
        pending: frame.cancelled ? state.pending : null,
        log: pushLog(
          state,
          frame.operation === null
            ? "cancel: nothing was in flight"
            : `cancel ${frame.operation}: ${frame.cancelled ? "accepted" : "refused"}`,
        ),
      };
    case "disconnected": {
      // The two carriers report one end differently: the daemon sends `disconnected` and
      // suppresses the operator end, while the Tauri bridge sends the retained `connection_end`
      // for the same command. Whichever arrives first is the fact; the second names a link this
      // page no longer shows, so counting or logging it would report one end twice.
      if (!(frame.connection in state.connections)) {
        return state;
      }
      return {
        ...withoutView(state, frame.connection),
        linkEnds: state.linkEnds + 1,
        log: pushLog(state, `disconnected: ${frame.connection}`),
      };
    }
    case "connection_ended": {
      if (!(frame.connection in state.connections)) {
        // Also covers a lease's replayed end on reattach: the link it names is already gone, and
        // resurrecting a log line or a counter tick for it would be a fact about the past.
        return state;
      }
      const detail = frame.message ? ` — ${frame.message}` : "";
      return {
        ...withoutView(state, frame.connection),
        pending: null,
        linkEnds: state.linkEnds + 1,
        // One requested end has one wording on both carriers: the daemon sends `disconnected`,
        // the Tauri bridge sends the operator end, and a person reading the log, a scene
        // waiting on it, or a receipt must not depend on which carrier produced the page.
        log: pushLog(
          state,
          frame.by === "operator"
            ? `disconnected: ${frame.connection}`
            : `link ended (${frame.by}): ${frame.connection}${detail}`,
        ),
      };
    }
    case "gatt":
      return {
        ...withView(state, frame.connection, (view) => ({
          ...view,
          gattSession: frame.session,
          services: frame.services,
        })),
        log: pushLog(
          state,
          `gatt: ${frame.services.length} service(s), session ${frame.session}`,
        ),
      };
    case "read":
      return {
        ...withView(state, frame.connection, (view) => ({
          ...view,
          values: { ...view.values, [`c${frame.characteristic}`]: describeValue(frame.value) },
        })),
        log: pushLog(state, `read ${frame.characteristic}: ${describeValue(frame.value)}`),
      };
    case "notification":
      return {
        ...withView(state, frame.connection, (view) => ({
          ...view,
          values: { ...view.values, [`c${frame.characteristic}`]: describeValue(frame.value) },
        })),
        log: pushLog(
          state,
          `notification ${frame.characteristic}: ${describeValue(frame.value)}`,
        ),
      };
    case "descriptor_read":
      return {
        ...withView(state, frame.connection, (view) => ({
          ...view,
          values: { ...view.values, [`d${frame.descriptor}`]: describeValue(frame.value) },
        })),
        log: pushLog(
          state,
          `descriptor ${frame.descriptor}: ${describeValue(frame.value)}`,
        ),
      };
    case "written":
      return {
        ...state,
        log: pushLog(state, `wrote ${frame.characteristic} (${frame.session})`),
      };
    case "descriptor_written":
      return {
        ...state,
        log: pushLog(state, `wrote descriptor ${frame.descriptor} (${frame.session})`),
      };
    case "rssi":
      return {
        ...withView(state, frame.connection, (view) => ({
          ...view,
          values: { ...view.values, rssi: `${frame.rssi} dBm` },
        })),
        log: pushLog(state, `rssi: ${frame.rssi} dBm`),
      };
    case "mtu":
      return {
        ...withView(state, frame.connection, (view) => ({
          ...view,
          values: { ...view.values, mtu: describeMtu(frame) },
        })),
        log: pushLog(state, `mtu: ${describeMtu(frame)}`),
      };
    case "priority_set":
      return {
        ...state,
        log: pushLog(state, `connection priority requested: ${frame.priority}`),
      };
    case "gatt_cache_refreshed":
      // The engine drops the discovered topology, so a stale tree (and its values)
      // would lie. Adapter/MTU/RSSI values are not topology and stay.
      return {
        ...withView(state, frame.connection, (view) => ({
          ...view,
          gattSession: null,
          services: [],
          subscriptions: {},
          values: Object.fromEntries(
            Object.entries(view.values).filter(
              ([key]) => !key.startsWith("c") && !key.startsWith("d"),
            ),
          ),
        })),
        log: pushLog(state, `gatt cache refreshed: ${frame.connection}`),
      };
    case "bond_state":
      return {
        ...withView(state, frame.connection, (view) => ({
          ...view,
          values: { ...view.values, bond: frame.state },
        })),
        log: pushLog(state, `bond state: ${frame.state}`),
      };
    case "devices":
      return {
        ...state,
        devices: frame.devices,
        devicesKind: frame.kind,
        log: pushLog(state, `${frame.kind} inventory: ${frame.devices.length} device(s)`),
      };
    case "peripheral_adopted":
      // The receipt says which request it answers, so a local admission and a backend resolution
      // stay two facts even when both are in flight.
      if (frame.source === "platform") {
        return {
          ...state,
          platformAdopt: {
            platformId: state.platformAdopt?.platformId ?? null,
            phase: "answered",
            key: frame.peripheral,
            detail: null,
          },
          log: pushLog(state, `adopted platform peer ${frame.peripheral}`),
        };
      }
      return {
        ...state,
        log: pushLog(state, `adopted peripheral ${frame.peripheral}`),
      };
    case "subscribed":
      return {
        ...withView(state, frame.connection, (view) => ({
          ...view,
          subscriptions: { ...view.subscriptions, [frame.characteristic]: frame.subscription },
        })),
        log: pushLog(
          state,
          `subscribed ${frame.characteristic} → ${frame.actual_mode ?? "platform default"}`,
        ),
      };
    case "unsubscribed": {
      // The frame names the subscription, not the connection: find where it lives.
      const connections: Record<string, ConnectionView> = {};
      for (const [id, view] of Object.entries(state.connections)) {
        const entries = Object.entries(view.subscriptions).filter(
          ([, subscription]) => subscription !== frame.subscription,
        );
        connections[id] =
          entries.length === Object.keys(view.subscriptions).length
            ? view
            : { ...view, subscriptions: Object.fromEntries(entries) };
      }
      return {
        ...state,
        connections,
        log: pushLog(state, `unsubscribed ${frame.subscription}`),
      };
    }
    case "notification_ended":
      return {
        ...state,
        log: pushLog(state, `notification ended: ${frame.subscription} (${frame.reason})`),
      };
    case "companion_associated":
      return {
        ...state,
        log: pushLog(
          state,
          "companion association accepted — the inventory is the list, not this receipt",
        ),
      };
    case "error": {
      // `category` says which boundary answered (a closed set); `code` is that boundary's own
      // finer code when it has one (an adapter's `scan_active`, …).
      const fatal = frame.category === "protocol" || frame.category === "identity";
      const what = frame.code === null ? frame.category : `${frame.category}/${frame.code}`;
      return {
        ...state,
        // An error frame is a terminal for the request in flight.
        pending: null,
        // A platform adoption has a wait, so the error that ends it is its refusal. The page asks
        // for one thing at a time; nothing else can be in flight here.
        platformAdopt:
          state.platformAdopt?.phase === "pending"
            ? { ...state.platformAdopt, phase: "failed", detail: frame.message }
            : state.platformAdopt,
        fatal: state.fatal || fatal,
        log: pushLog(state, `error [${what}]: ${frame.message}`),
      };
    }
    case "bye":
      return {
        ...state,
        pending: null,
        fatal: true,
        log: pushLog(state, "bye"),
      };
  }
}

function readToken(): string | null {
  const params = new URLSearchParams(location.hash.replace(/^#/, ""));
  const token = params.get("token");
  if (token) {
    // Keep the token out of the address bar, history and later navigations.
    history.replaceState(null, "", location.pathname);
  }
  return token;
}

function readClientId(): string {
  const key = "blehub.client-id";
  const stored = sessionStorage.getItem(key);
  if (stored) {
    return stored;
  }
  const id =
    typeof crypto.randomUUID === "function" ? crypto.randomUUID() : `web-${Date.now()}`;
  sessionStorage.setItem(key, id);
  return id;
}

export interface Daemon {
  token: string | null;
  state: DaemonState;
  send: (request: ClientRequest) => void;
  /**
   * Chooses which connection the Connection section shows. This is local view state: the
   * daemon owns every connection and receives no request for a selection.
   */
  select: (connection: string) => void;
}

export interface DaemonOptions {
  /** Overrides the URL fragment (a Tauri host has no fragment token). */
  token?: string | null;
  /**
   * How to reach the daemon. Defaults to the same-origin WebSocket. A Tauri host
   * passes a transport backed by `invoke`; nothing else in the UI changes.
   *
   * Must be stable across renders (module-level or `useCallback`).
   */
  transport?: TransportFactory;
}

/**
 * One connection to the daemon, with the identity kept in `sessionStorage` so a
 * dropped channel reattaches to the same lease instead of starting a new one.
 */
export function useDaemon(options: DaemonOptions = {}): Daemon {
  const token = useMemo(() => options.token ?? readToken(), [options.token]);
  const clientId = useMemo(readClientId, []);
  const [state, setState] = useState<DaemonState>(initialState);

  const transportRef = useRef<Transport | null>(null);
  const reconnectRef = useRef<number | null>(null);
  const attemptsRef = useRef(0);
  const fatalRef = useRef(false);
  fatalRef.current = state.fatal;

  const send = useCallback((request: ClientRequest) => {
    transportRef.current?.send(request);
    // Remember the one long wait the dashboard can issue, so the Connection section can
    // offer Cancel. The daemon accepts `cancel` for every operation kind.
    if (request.type === "connect") {
      setState((current) => ({ ...current, pending: "connect" }));
    }
    // `adopt_platform` is the one inventory request with a wait: the backend has to ask the
    // platform. Remember which identity was asked for, so the answer can be attributed to it.
    if (request.type === "adopt_platform") {
      setState((current) => ({
        ...current,
        platformAdopt: {
          platformId: request.platform_id,
          phase: "pending",
          key: null,
          detail: null,
        },
      }));
    }
  }, []);

  const select = useCallback((connection: string) => {
    setState((current) =>
      current.connections[connection]
        ? { ...current, activeConnection: connection }
        : current,
    );
  }, []);

  const customTransport = options.transport;
  const tauri = useMemo(isTauri, []);

  useEffect(() => {
    // Inside a Tauri webview there is no token: the plugin owns the host.
    if (!customTransport && !token && !tauri) {
      setState((current) => ({ ...current, phase: "rejected" }));
      return;
    }

    const factory: TransportFactory =
      customTransport ??
      ((events) =>
        tauri ? defaultTransport(token ?? "", events) : webSocketTransport(token ?? "", events));

    let disposed = false;

    const connect = () => {
      if (disposed) {
        return;
      }
      setState((current) => ({ ...current, phase: "connecting" }));

      const transport = factory({
        onOpen: () => {
          attemptsRef.current = 0;
          setState((current) => ({ ...current, phase: "connected" }));
          transport.send({
            type: "hello",
            protocol_version: PROTOCOL_VERSION,
            client_id: clientId,
          });
        },
        onFrame: (frame) => setState((current) => apply(current, frame)),
        onClose: (opened) => {
          transportRef.current = null;
          if (disposed) {
            return;
          }
          if (fatalRef.current) {
            setState((current) => ({ ...current, phase: "stopped" }));
            return;
          }
          if (!opened) {
            // The upgrade was refused (Host/Origin/token). Browsers do not expose the
            // status, so give up instead of retrying forever.
            attemptsRef.current += 1;
            if (attemptsRef.current >= HANDSHAKE_ATTEMPTS) {
              setState((current) => ({ ...current, phase: "rejected" }));
              return;
            }
          }
          setState((current) => ({ ...current, phase: "reconnecting" }));
          reconnectRef.current = window.setTimeout(connect, REATTACH_DELAY_MS);
        },
      });
      transportRef.current = transport;
    };

    connect();

    return () => {
      disposed = true;
      if (reconnectRef.current !== null) {
        window.clearTimeout(reconnectRef.current);
      }
      transportRef.current?.close();
      transportRef.current = null;
    };
  }, [token, clientId, customTransport, tauri]);

  return { token, state, send, select };
}
