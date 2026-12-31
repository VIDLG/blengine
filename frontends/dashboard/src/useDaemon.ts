import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  PROTOCOL_VERSION,
  describeMtu,
  describePhy,
  describeValue,
  isValidWsToken,
  requestIdError,
  scanSession,
  type ClientRequest,
  type DeviceRecord,
  type GattService,
  type ServerFrame,
  type AdapterSnapshot,
} from "@/protocol";
import { platformIdentity } from "@/failure";
import { acceptsGatt, invalidateGatt, newerResourceId, type GattEpoch } from "@/gattEpoch";
import { defaultTransport, isTauri, type Transport, type TransportFactory, type TransportFrame } from "@/transport";

export type Phase = "idle" | "connecting" | "connected" | "reconnecting" | "rejected" | "stopped";

export interface Advertisement {
  peripheral: string;
  name: string | null;
  rssi: number | null;
  services: string[];
  count: number;
}

/**
 * The adapter snapshot as this page's table wants it: the wire's own `AdapterSnapshot`, with the two
 * long authorisation names shortened for the column headings. `hello` and `adapter` both carry an
 * `AdapterSnapshot`, so both go through here.
 */
function adaptAdapter(snapshot: AdapterSnapshot): DaemonState["adapter"] {
  return {
    state: snapshot.state,
    scanAuth: snapshot.scanAuthorization,
    linkAuth: snapshot.connectionAuthorization,
    name: snapshot.name,
  };
}

/** Everything this page knows about one connection the lease owns. */
export interface ConnectionView extends GattEpoch {
  connection: string;
  /** True only after this page observed a `gatt` topology frame for the active session. */
  discovered?: boolean;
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
  host: { client: string; backend: string; platform: string; contract: number } | null;
  adapter: { state: string; scanAuth: string; linkAuth: string; name: string | null } | null;
  scanning: boolean;
  scanSession: string | null;
  advertisements: Advertisement[];
  /** One entry per attempt, including concurrent standing connects to different peers. */
  pending: Array<{ requestId: string; peripheral: string }>;
  /** After the first lifecycle fact, only hello and connected can introduce a link. */
  ownershipKnown: boolean;
  /** Every connection this lease owns, keyed by the daemon's connection id. */
  connections: Record<string, ConnectionView>;
  /** The connection the Connection section shows; a view choice, not a daemon request. */
  activeConnection: string | null;
  devices: DeviceRecord[];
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
    pending: [],
    ownershipKnown: false,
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

export function ownGet<T>(record: Record<string, T> | undefined, key: string): T | undefined {
  if (!record || typeof key !== "string" || !Object.prototype.hasOwnProperty.call(record, key)) {
    return undefined;
  }
  return record[key];
}

function ownSet<T>(record: Record<string, T>, key: string, value: T): void {
  Object.defineProperty(record, key, {
    value,
    enumerable: true,
    writable: true,
    configurable: true,
  });
}

function emptyView(connection: string): ConnectionView {
  return {
    connection,
    gattSession: null,
    services: [],
    subscriptions: {},
    values: {},
  };
}

function clearGatt(view: ConnectionView, epoch: GattEpoch = invalidateGatt(view)): ConnectionView {
  return {
    ...emptyView(view.connection),
    ...epoch,
    values: Object.fromEntries(
      Object.entries(view.values).filter(([key]) => !key.startsWith("c") && !key.startsWith("d")),
    ),
  };
}

function withView(
  state: DaemonState,
  connection: string,
  update: (view: ConnectionView) => ConnectionView,
): DaemonState {
  const view = ownGet(state.connections, connection);
  if (!view) return state;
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
  return { ...state, ownershipKnown: true, connections, activeConnection };
}

/** The lease may survive a gap, but invalidations and operation terminals can be lost. */
export function transportLost(state: DaemonState): DaemonState {
  return {
    ...state,
    phase: state.fatal ? "stopped" : "reconnecting",
    note: "",
    scanning: false,
    scanSession: null,
    pending: [],
    platformAdopt: state.platformAdopt?.phase === "pending" ? null : state.platformAdopt,
    // Forget the views without marking their sessions invalid. Hello can still attest to
    // a surviving subscription on the same session, but cannot attest to its topology.
    ownershipKnown: true,
    connections: {},
    activeConnection: null,
  };
}

/**
 * Folds one daemon frame into the UI state. Exported so the frame→state mapping can
 * be tested without a browser or a socket.
 */
export function apply(state: DaemonState, frame: TransportFrame): DaemonState {
  if (state.phase === "stopped") return state;
  if ("connection" in frame && frame.type !== "connected") {
    const view = ownGet(state.connections, frame.connection);
    if (frame.type === "gatt") {
      if (!acceptsGatt(view ?? { gattSession: null }, frame.session)) return state;
    } else if ("session" in frame && view?.gattSession !== frame.session &&
        !((frame.type === "subscribed" || frame.type === "gattInvalidated") && view?.unverifiedSession === frame.session)) {
      // Attribute ids may repeat after rediscovery, including on write receipts.
      return state;
    }
    if (frame.type === "subscribed" &&
        !newerResourceId(frame.subscription, ownGet(view?.subscriptions, frame.characteristic))) return state;
    if (frame.type === "notification" &&
        (!frame.subscription || ownGet(view?.subscriptions, frame.characteristic) !== frame.subscription)) return state;
    if (!view) {
      if (state.ownershipKnown) return state;
      if (frame.type === "disconnected" || frame.type === "connectionEnded") {
        return { ...state, ownershipKnown: true };
      }
      // Standalone facts can precede the initial snapshot. Once ownership is known, the live
      // table alone gates late results, even after arbitrarily many link ends.
      if (
        frame.type !== "gatt" &&
        frame.type !== "mtu" &&
        frame.type !== "phy" &&
        frame.type !== "rssi" &&
        frame.type !== "bondState"
      ) {
        return state;
      }
      state = {
        ...state,
        connections: { ...state.connections, [frame.connection]: emptyView(frame.connection) },
      };
    }
  }
  switch (frame.type) {
    case "hello": {
      // Status uses the same frame as reattachment. Only an uninterrupted transport
      // can still have a local topology here.
      const restored = frame.connections;
      const connections: Record<string, ConnectionView> = {};
      const byLink = new Map<string, typeof frame.subscriptions>();
      for (const record of frame.subscriptions) {
        const records = byLink.get(record.connection);
        if (records) records.push(record);
        else byLink.set(record.connection, [record]);
      }
      for (const id of restored) {
        const existing = ownGet(state.connections, id) ?? emptyView(id);
        const records = byLink.get(id) ?? [];
        let view: ConnectionView = { ...existing, subscriptions: {} };
        let accepted = false;
        for (const record of records) {
          if (view.unverifiedSession !== record.session) {
            if (!acceptsGatt(view, record.session)) continue;
            if (view.gattSession !== record.session) view = clearGatt(view, { gattSession: record.session });
          }
          const prior = ownGet(view.subscriptions, record.characteristic) ??
            (existing.gattSession === record.session ? ownGet(existing.subscriptions, record.characteristic) : undefined);
          if (newerResourceId(record.subscription, prior)) ownSet(view.subscriptions, record.characteristic, record.subscription);
          else if (prior) ownSet(view.subscriptions, record.characteristic, prior);
          accepted = true;
        }
        // An empty snapshot retires subscriptions. A snapshot from an older session cannot.
        ownSet(connections, id, records.length > 0 && !accepted ? existing : view);
      }
      const activeConnection =
        state.activeConnection && ownGet(connections, state.activeConnection)
          ? state.activeConnection
          : (restored[0] ?? null);
      return {
        ...state,
        host: {
          client: frame.clientId,
          backend: frame.backend,
          platform: frame.platform,
          contract: frame.contractVersion,
        },
        adapter: adaptAdapter(frame.adapter),
        scanSession: scanSession(frame.scan),
        scanning: scanSession(frame.scan) !== null,
        ownershipKnown: true,
        connections,
        activeConnection,
        note:
          restored.some((id) => !ownGet(state.connections, id))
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
          `adapter: ${frame.adapter.state} (scan ${frame.adapter.scanAuthorization})`,
        ),
      };
    case "scanStarted":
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
    case "scanDone":
      if (state.scanSession !== null && state.scanSession !== frame.session) {
        return state;
      }
      if (frame.failure) {
        const { domain, code, message, platform } = frame.failure;
        const identity = platformIdentity(platform);
        const detail = identity === null ? message : `${message} [${identity}]`;
        return {
          ...state,
          scanning: false,
          scanSession: null,
          note: `scan failed: ${detail}`,
          log: pushLog(state, `scan failed: session ${frame.session} [${domain}/${code}]: ${detail}`),
        };
      }
      return {
        ...state,
        scanning: false,
        scanSession: null,
        note: "scan finished",
        log: pushLog(state, `scan finished: session ${frame.session}`),
      };
    case "stopRequested":
      // The session terminal can beat its command receipt.
      if (state.scanSession !== frame.session) return state;
      return {
        ...state,
        note: "stop requested",
        log: pushLog(state, `stop requested: session ${frame.session}`),
      };
    case "connected":
      return {
        ...state,
        pending: state.pending.filter((item) => item.requestId !== frame.requestId),
        // A status snapshot can announce the same link before the connect receipt arrives.
        ownershipKnown: true,
        connections: {
          ...state.connections,
          [frame.connection]: ownGet(state.connections, frame.connection) ?? emptyView(frame.connection),
        },
        activeConnection: frame.connection,
        log: pushLog(state, `connected: ${frame.connection}`),
      };
    case "cancelResult":
      return {
        ...state,
        // Even notInFlight can race submission or a terminal already on its way.
        log: pushLog(
          state,
          frame.operation === null
            ? "cancel: nothing was in flight"
            : `cancel ${frame.operation}: ${frame.outcome}`,
        ),
      };
    case "disconnected": {
      // The two carriers report one end differently: the daemon sends `disconnected` and
      // suppresses the operator end, while the Tauri bridge sends the retained `connection_end`
      // for the same command. Whichever arrives first is the fact; the second names a link this
      // page no longer shows, so counting or logging it would report one end twice.
      return {
        ...withoutView(state, frame.connection),
        linkEnds: state.linkEnds + 1,
        log: pushLog(state, `disconnected: ${frame.connection}`),
      };
    }
    case "connectionEnded": {
      const detail = frame.message ? ` — ${frame.message}` : "";
      return {
        ...withoutView(state, frame.connection),
        linkEnds: state.linkEnds + 1,
        // One requested end has one wording on both carriers: the daemon sends `disconnected`,
        // the Tauri bridge sends the operator end, and a person reading the log, a scene
        // waiting on it, or a receipt must not depend on which carrier produced the page.
        log: pushLog(
          state,
          frame.reason === "requested"
            ? `disconnected: ${frame.connection}`
            : `link ended (${frame.reason}): ${frame.connection}${detail}`,
        ),
      };
    }
    case "gatt":
      return {
        ...withView(state, frame.connection, (view) => ({
          ...(view.gattSession === frame.session ? view : clearGatt(view, { gattSession: frame.session })),
          discovered: true,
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
    case "descriptorRead":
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
    case "descriptorWritten":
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
    case "phy":
      return {
        ...withView(state, frame.connection, (view) => ({
          ...view,
          values: { ...view.values, phy: describePhy(frame) },
        })),
        log: pushLog(state, `phy: ${describePhy(frame)}`),
      };
    case "prioritySet":
      return {
        ...state,
        log: pushLog(state, `connection priority requested: ${frame.priority}`),
      };
    case "gattInvalidated":
    case "gattCacheRefreshed":
      // A retained invalidation can precede the refresh receipt for the same database.
      if (ownGet(state.connections, frame.connection)?.invalidatedThrough !== undefined) return state;
      return {
        ...withView(state, frame.connection, clearGatt),
        log: pushLog(state, frame.type === "gattInvalidated"
          ? `gatt invalidated: ${frame.connection}, session ${frame.session} — discover GATT again`
          : `gatt cache refreshed: ${frame.connection}`),
      };
    case "bondState":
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
    case "peripheralAdopted":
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
          `subscribed ${frame.characteristic} → ${frame.actualMode ?? "platform default"}`,
        ),
      };
    case "unsubscribed":
    case "notificationEnded": {
      const invalidated = frame.type === "notificationEnded" && frame.reason === "gattInvalidated";
      for (const view of Object.values(state.connections)) {
        const match = Object.entries(view.subscriptions).find(([, id]) => id === frame.subscription);
        if (!match) continue;
        const subscriptions = { ...view.subscriptions };
        delete subscriptions[match[0]];
        return {
          ...withView(state, view.connection, () => invalidated ? clearGatt(view) : { ...view, subscriptions }),
          // The retained disabled end can beat the unsubscribe receipt. The first frame
          // removes the route, so both orders must describe that same transition.
          log: pushLog(state, frame.type === "unsubscribed" || frame.reason === "disabled"
            ? `unsubscribed ${frame.subscription}`
            : `notification ended: ${frame.subscription} (${frame.reason})`),
        };
      }
      return state;
    }
    case "error": {
      // `category` says which conversation answered (a closed set); `domain` is the shared
      // operation path when a host produced the failure (`null` for a carrier refusal); `code` is
      // the producer's finer word. The platform's own diagnosis travels structured, so the same
      // words are rendered from one field, not re-parsed from the message.
      if (frame.lostGattObservation) {
        const { connection, session } = frame.lostGattObservation;
        if (ownGet(state.connections, connection)?.gattSession !== session) return state;
        return {
          ...withView(state, connection, (view) => ({
            ...clearGatt(view, { gattSession: null, unverifiedSession: session }),
            subscriptions: view.subscriptions,
          })),
          log: pushLog(state, `GATT observation lost for ${connection}, session ${session} [${frame.code}] ${frame.message}`),
        };
      }
      const fatal = frame.category === "protocol" || frame.category === "identity";
      const idRejected = frame.category === "request" &&
        (frame.code === "invalid_request_id" || frame.code === "duplicate_request_id");
      const unrelatedToPlatformAdopt =
        idRejected ||
        frame.requestId != null ||
        frame.cancelRequestId != null ||
        frame.domain === "delivery" ||
        frame.code === "no_scan" ||
        frame.code === "no_connection" ||
        frame.code === "no_subscription" ||
        frame.code === "stale_session" ||
        frame.code.startsWith("gatt.") ||
        frame.code.startsWith("scan.") ||
        frame.code.startsWith("bond.") ||
        frame.code.startsWith("link.");
      const what = [frame.category, frame.domain, frame.code]
        .filter((part): part is string => part !== null)
        .join("/");
      const platform = platformIdentity(frame.platform);
      const message = platform === null ? frame.message : `${frame.message} [${platform}]`;
      return {
        ...state,
        pending: fatal ? [] : state.pending.filter((item) => item.requestId !== frame.requestId),
        platformAdopt:
          !unrelatedToPlatformAdopt &&
          state.platformAdopt?.phase === "pending"
            ? { ...state.platformAdopt, phase: "failed", detail: message }
            : state.platformAdopt,
        fatal: state.fatal || fatal,
        log: pushLog(state, `error [${what}]: ${message}`),
      };
    }
    case "bye":
      return {
        ...initialState(),
        phase: "stopped",
        ownershipKnown: true,
        fatal: true,
        linkEnds: state.linkEnds,
        log: pushLog(state, "bye"),
      };
  }
}

function readToken(): string | null {
  const key = "bleng.ws-token";
  const params = new URLSearchParams(location.hash.replace(/^#/, ""));
  const token = params.get("token");
  if (token !== null) {
    // Keep the token out of the address bar, history and later navigations while preserving query params.
    history.replaceState(null, "", `${location.pathname}${location.search}`);
    if (isValidWsToken(token)) {
      sessionStorage.setItem(key, token);
      return token;
    }
    sessionStorage.removeItem(key);
    return null;
  }
  const stored = sessionStorage.getItem(key);
  if (stored !== null && !isValidWsToken(stored)) {
    sessionStorage.removeItem(key);
    return null;
  }
  return stored;
}

function readClientId(): string {
  const key = "bleng.client-id";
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

function isFatalFrame(frame: ServerFrame): boolean {
  return (
    frame.type === "bye" ||
    (frame.type === "error" && (frame.category === "protocol" || frame.category === "identity"))
  );
}

export function sendRequest(
  transport: Transport,
  request: ClientRequest,
  setState: (update: (current: DaemonState) => DaemonState) => void,
) {
  if (request.type === "connect") {
    // A previous page can leave a standing connect on a reattached lease.
    const requestId = request.requestId ?? crypto.getRandomValues(new Uint32Array(4)).join("-");
    const tagged = { ...request, requestId };
    if (!transport.send(tagged)) return;
    setState((current) => {
      // The transport reports the refusal. Do not add a second Cancel for the same id.
      if (requestIdError(tagged, (id) => current.pending.some((item) => item.requestId === id))) {
        return current;
      }
      const attempt = { requestId, peripheral: tagged.peripheral };
      return { ...current, pending: [...current.pending, attempt] };
    });
    return;
  }
  if (!transport.send(request)) return;
  if (request.type === "adoptPlatform") {
    setState((current) => ({
      ...current,
      platformAdopt: {
        platformId: request.platformId,
        phase: "pending",
        key: null,
        detail: null,
      },
    }));
  }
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
  useEffect(() => {
    fatalRef.current = state.fatal;
  }, [state.fatal]);

  const send = useCallback((request: ClientRequest) => {
    if (!transportRef.current) {
      return;
    }
    sendRequest(transportRef.current, request, setState);
  }, []);

  const select = useCallback((connection: string) => {
    setState((current) =>
      ownGet(current.connections, connection)
        ? { ...current, activeConnection: connection }
        : current,
    );
  }, []);

  const customTransport = options.transport;
  const tauri = useMemo(isTauri, []);

  useEffect(() => {
    attemptsRef.current = 0;
    fatalRef.current = false;
    // Inside a Tauri webview there is no token: the plugin owns the host.
    if (!customTransport && !token && !tauri) {
      setState((current) => ({ ...current, phase: "rejected" }));
      return;
    }

    const factory: TransportFactory =
      customTransport ?? ((events) => defaultTransport(token ?? "", events));

    let disposed = false;

    const connect = () => {
      if (disposed) {
        return;
      }
      setState((current) => ({ ...current, phase: "connecting" }));

      const transport = factory({
        onOpen: () => {
          if (disposed || transportRef.current !== transport) return;
          attemptsRef.current = 0;
          setState((current) => ({ ...current, phase: "connected" }));
          transport.send({
            type: "hello",
            protocolVersion: PROTOCOL_VERSION,
            clientId: clientId,
          });
        },
        onFrame: (frame) => {
          if (disposed || transportRef.current !== transport) return;
          if (isFatalFrame(frame)) {
            fatalRef.current = true;
          }
          setState((current) => apply(current, frame));
        },
        onClose: (opened) => {
          if (disposed || transportRef.current !== transport) return;
          transportRef.current = null;
          setState(transportLost);
          if (fatalRef.current) return;
          if (!opened) {
            // The upgrade was refused (Host/Origin/token). Browsers do not expose the
            // status, so give up instead of retrying forever.
            attemptsRef.current += 1;
            if (attemptsRef.current >= HANDSHAKE_ATTEMPTS) {
              setState((current) => ({ ...current, phase: "rejected" }));
              return;
            }
          }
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
