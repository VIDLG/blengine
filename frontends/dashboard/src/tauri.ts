import {
  type AdapterView,
  type ConnectionEndedView,
  type NotificationEvent,
  type ScanEvent,
  type StartView,
} from "@blengine/tauri-bleng";
import * as bleng from "@blengine/tauri-bleng";

import { acceptsGatt, invalidateGatt, newerResourceId, type GattEpoch } from "@/gattEpoch";
import {
  PROTOCOL_VERSION,
  base64ToBytes,
  bytesToBase64,
  requestIdError,
  type ClientRequest,
  type ServerFrame,
} from "@/protocol";
import { observeRetained } from "@/observeRetained";
import type { Transport, TransportEvents, TransportFrame } from "@/transport";

function decodeBase64(encoded: string): Uint8Array {
  if (encoded.length === 0) return new Uint8Array(0);
  const bytes = base64ToBytes(encoded);
  if (!bytes) {
    throw new bleng.BlengError({
      domain: "input",
      code: "invalid_value",
      message: "value is not canonical base64",
    });
  }
  return bytes;
}

/**
 * The Tauri carrier for **this sample's frame-based dashboard**.
 *
 * The plugin's public surface is typed (`@blengine/tauri-bleng`): a promise per BLE fact and a callback
 * per lane. The dashboard predates it and speaks the daemon's frames, so this file is the only
 * place that translates one into the other — and it exists *here*, in the sample, precisely
 * because it is not part of the adapter's contract. A real Tauri app built on the plugin would
 * call `@blengine/tauri-bleng` directly and never synthesise a frame.
 *
 * It also demonstrates that the two carriers are one product: the browser talks to the daemon
 * over a WebSocket, the window talks to the plugin, and the components see the same reducer.
 */

const CLIENT_ID = "bleng-desktop-window";
const MAX_RETAINED_ENDS = 32;

/**
 * How long one pull waits before it counts as "nothing yet".
 *
 * The cursor's timeout is the page's own budget, not a failure: a scan with no peer and a
 * subscription whose peer is quiet are both normal, and the pump simply asks again.
 */
const SCAN_PULL_TIMEOUT_MS = 5_000;
const NOTIFICATION_PULL_TIMEOUT_MS = 5_000;

/** The hello frame a lease's snapshot becomes. */
type SubscriptionRecord = Extract<ServerFrame, { type: "hello" }>["subscriptions"][number];

function helloFrame(view: StartView, subscriptions: SubscriptionRecord[]): ServerFrame {
  return {
    type: "hello",
    protocolVersion: PROTOCOL_VERSION,
    contractVersion: view.contractVersion,
    // StartView exposes platform, not the host's backend choice.
    backend: "custom",
    platform: view.platform,
    adapter: view.adapter,
    clientId: CLIENT_ID,
    scan: view.scan,
    connections: view.connections.map((item) => item.connection),
    subscriptions,
  };
}

function adapterFrame(adapter: AdapterView): ServerFrame {
  return { type: "adapter", adapter };
}

function scanDone(session: string, failure?: bleng.Failure): ServerFrame {
  return { type: "scanDone", session, ...(failure ? { failure } : {}) };
}

function scanFrame(event: ScanEvent): ServerFrame {
  switch (event.kind) {
    case "advertisement":
      return {
        type: "event",
        peripheral: event.peripheral,
        rssi: event.rssi,
        name: event.name,
        services: event.services,
        manufacturerData: (event.manufacturerData ?? []).map((item) => ({
          companyId: item.companyId,
          payload: bytesToBase64(item.payload),
        })),
        serviceData: (event.serviceData ?? []).map((item) => ({
          serviceUuid: item.serviceUuid,
          payload: bytesToBase64(item.payload),
        })),
        connectable: event.connectable ?? null,
      };
    case "ended":
      return scanDone(event.session, event.failure);
  }
}

function notificationFrame(event: NotificationEvent): ServerFrame {
  switch (event.kind) {
    case "value":
      return {
        type: "notification",
        subscription: event.subscription,
        connection: event.connection,
        session: event.session,
        characteristic: event.characteristic,
        value: bytesToBase64(event.value),
      };
    case "ended":
      return { type: "notificationEnded", subscription: event.subscription, reason: event.reason };
  }
}

function endedFrame(end: ConnectionEndedView): ServerFrame {
  return {
    type: "connectionEnded",
    connection: end.connection,
    reason: end.reason,
    message: end.message,
  };
}

/**
 * A rejected promise is a frame the reducer can show, never a silent click.
 *
 * The failure's `message` is display text that deliberately carries no platform wording (the same
 * field the RN bridge exposes); the platform's own diagnosis (`platform`) travels structured and
 * the reducer renders it, so the ATT code a peer's refusal is proved by is never re-parsed out of
 * a sentence.
 */
function operationFailure(error: unknown): bleng.Failure {
  if (!bleng.isFailure(error)) {
    const detail = error as { message?: string } | null;
    return {
      domain: "lifecycle",
      code: "bleng.closed",
      message: detail?.message ?? "the plugin refused the request",
    };
  }
  return {
    domain: error.domain,
    code: error.code,
    message: error.message,
    ...(error.platform !== undefined ? { platform: error.platform } : {}),
  };
}

function failureFrame(error: unknown): Extract<ServerFrame, { type: "error" }> {
  return { type: "error", category: "adapter", ...operationFailure(error) };
}

const MAX_EARLY_TIMEOUTS = 3;

async function drainTerminal<T>(
  wait: () => Promise<T>,
  onResolved?: (value: T) => Promise<void> | void,
  onRejected?: (error: unknown) => void,
  budgetMs = bleng.DEFAULT_OPERATION_TIMEOUT_MS,
): Promise<void> {
  let earlyTimeouts = 0;
  while (true) {
    const startedAt = Date.now();
    try {
      const value = await wait();
      await onResolved?.(value);
      return;
    } catch (error) {
      if (bleng.isBlengTimeout(error)) {
        if (Date.now() - startedAt < budgetMs / 2) {
          earlyTimeouts += 1;
          if (earlyTimeouts < MAX_EARLY_TIMEOUTS) continue;
        } else {
          earlyTimeouts = 0;
          continue;
        }
      }
      onRejected?.(error);
      return;
    }
  }
}

function isSubscriptionRetiredError(error: unknown): boolean {
  return (
    bleng.isFailure(error) &&
    (error.code === "no_subscription" || error.code === "bleng.not_ready.subscription_not_active")
  );
}

function isScanRetiredError(error: unknown): boolean {
  return (
    bleng.isFailure(error) &&
    (error.code === "no_scan" || error.code === "bleng.not_ready.scan_not_active")
  );
}

/**
 * Submit and consume: the shape every request/response command has now.
 *
 * The plugin's `begin*` answers with a capability (`{ wait, cancel }`); this sample has no use for
 * the cancel half of a completed request, so it awaits the terminal in one line.
 */
async function run<T>(submitted: Promise<bleng.Capability<T>>): Promise<T> {
  const capability = await submitted;
  try {
    return await capability.wait();
  } catch (error) {
    if (bleng.isBlengTimeout(error)) {
      void (async () => {
        await capability.cancel().catch(() => {});
        await drainTerminal(() => capability.wait());
      })();
    }
    throw error;
  }
}

interface Link {
  connection: string;
  gatt: GattEpoch;
  lastRefresh: number;
  watcher?: Promise<(() => void) | undefined>;
}

interface ScanEntry {
  lanePromise: Promise<bleng.ScanLane>;
  lane: bleng.ScanLane | null;
  session: string | null;
  startPromise: Promise<bleng.ScanStartedView> | null;
  stopRequested: boolean;
  stopPromise: Promise<void> | null;
  doneEmitted: boolean;
  pumpExited: boolean;
  pumpFailure?: bleng.Failure;
}

interface SubscriptionEntry {
  lane: bleng.SubscriptionLane;
  record: SubscriptionRecord;
  disabling: boolean;
  disablePromise: Promise<void> | null;
  endedEmitted: boolean;
  pumpRetired: boolean;
}

export function tauriTransport(events: TransportEvents): Transport {
  let disposed = false;
  let stops: Array<() => void> = [];
  // Object identity distinguishes calls still returning for an earlier owner of the same id.
  const links = new Map<string, Link>();
  let ownershipKnown = false;
  let snapshotVersion = 0;
  let submissionOrder = 0;
  // A status snapshot can expose a link before wait_connect replies. Retain end evidence
  // only while a connect is outstanding, and recheck the host for older receipts.
  const retiredDuringConnect = new Map<string, number>();
  let evictedThrough = 0;
  let opened = false;
  // Register at submission, before IPC resolves, so an immediate cancel can await its own handle.
  const pending = new Map<string | symbol, Promise<bleng.Capability<bleng.ConnectionView>>>();
  /** Subscription lanes, by id, so `unsubscribe` retires the lane it opened. */
  const subscriptions = new Map<string, SubscriptionEntry>();

  // Scan state: one local lane (`scan`), last UI-projected session (`observedScanSession`),
  // host-confirmed retired sessions + monotonic high-water mark so stopped non-detached host
  // lanes and older session IDs never resurrect, a single `scanEpoch` to fence `hello`/`status`
  // across scan transitions, and a serial queue so watch/fallback-stop queries never race.
  let scan: ScanEntry | null = null;
  let observedScanSession: string | null = null;
  let scanEpoch = 0;
  let highestScanSession: string | null = null;
  const retiredScans = new Set<string>();
  const pendingSessionStops = new Map<string, Promise<boolean>>();
  let scanControlQueue: Promise<void> = Promise.resolve();

  const isOlderScanSession = (candidate: string, reference: string): boolean =>
    /^[1-9]\d{0,19}$/.test(candidate) && newerResourceId(reference, candidate);

  const noteScanSession = (session: string) => {
    if (newerResourceId(session, highestScanSession ?? "0")) {
      highestScanSession = session;
    }
  };

  const markScanRetired = (session: string) => {
    noteScanSession(session);
    retiredScans.delete(session);
    retiredScans.add(session);
    if (retiredScans.size > MAX_RETAINED_ENDS) {
      const oldest = retiredScans.values().next().value!;
      retiredScans.delete(oldest);
    }
  };

  const isRetiredScan = (session: string): boolean =>
    retiredScans.has(session) ||
    (highestScanSession !== null && isOlderScanSession(session, highestScanSession));

  const enqueueScanControl = <T>(task: () => Promise<T>): Promise<T> => {
    const runNext = scanControlQueue.then(task, task);
    scanControlQueue = runNext.then(
      () => undefined,
      () => undefined,
    );
    return runNext;
  };

  const frame = (value: TransportFrame | null) => {
    if (!disposed && value) {
      if (value.type === "hello") {
        observedScanSession = value.scan.state === "active" ? value.scan.session : null;
        if (observedScanSession !== null) noteScanSession(observedScanSession);
      } else if (value.type === "scanStarted") {
        observedScanSession = value.session;
        noteScanSession(value.session);
        scanEpoch++;
      } else if (value.type === "watching") {
        observedScanSession = value.session;
        noteScanSession(value.session);
        scanEpoch++;
      } else if (value.type === "scanDone") {
        noteScanSession(value.session);
        if (observedScanSession === value.session) {
          observedScanSession = null;
        }
        scanEpoch++;
      }
      events.onFrame(value);
    }
  };

  /**
   * Stops a host scan session (detaching any unpumped local lane up front, coalescing concurrent
   * stop attempts, and draining timeouts in the background so the radio cannot leak).
   */
  const stopNativeScan = async (
    session: string,
    lane?: bleng.ScanLane | null,
  ): Promise<void> => {
    noteScanSession(session);
    if (lane) {
      await lane.detach().catch(() => {});
    }
    while (pendingSessionStops.has(session)) {
      const existing = pendingSessionStops.get(session)!;
      let stopped = false;
      try {
        stopped = await existing;
      } catch (error) {
        if (disposed) return;
        const next = pendingSessionStops.get(session);
        if ((next !== undefined && next !== existing) || bleng.isBlengTimeout(error)) {
          continue;
        }
        throw error;
      }
      if (disposed || stopped) return;
    }
    const task = (async (): Promise<boolean> => {
      let op: bleng.Capability<void>;
      try {
        op = await bleng.beginStopScan(session);
      } catch (error) {
        if (isScanRetiredError(error)) {
          markScanRetired(session);
          return true;
        }
        throw error;
      }
      try {
        await op.wait();
      } catch (error) {
        if (isScanRetiredError(error)) {
          markScanRetired(session);
          return true;
        }
        if (bleng.isBlengTimeout(error)) {
          let drainPromise!: Promise<boolean>;
          drainPromise = (async (): Promise<boolean> => {
            try {
              await op.cancel().catch(() => {});
              let settled = false;
              let retired = false;
              await drainTerminal(
                () => op.wait(),
                () => {
                  settled = true;
                },
                (drainError) => {
                  retired = isScanRetiredError(drainError);
                },
              );
              if (settled || retired) {
                markScanRetired(session);
                if (!disposed && scan !== null && scan.session === session) {
                  const entry = scan;
                  scan = null;
                  if (!entry.doneEmitted) {
                    entry.doneEmitted = true;
                    frame({ type: "scanDone", session });
                  }
                } else if (
                  !disposed &&
                  (scan === null || scan.session === null) &&
                  observedScanSession === session
                ) {
                  frame({ type: "scanDone", session });
                }
                return true;
              }
              if (scan !== null && scan.session === session) {
                scan = null;
              }
              return false;
            } finally {
              if (pendingSessionStops.get(session) === drainPromise) {
                pendingSessionStops.delete(session);
              }
            }
          })();
          pendingSessionStops.set(session, drainPromise);
        }
        throw error;
      }
      markScanRetired(session);
      return true;
    })();
    pendingSessionStops.set(session, task);
    try {
      await task;
    } finally {
      if (pendingSessionStops.get(session) === task) {
        pendingSessionStops.delete(session);
      }
    }
  };

  /**
   * Pumps one lane until its terminal.
   *
   * The plugin is a cursor, not a stream of callbacks, so the page owns this loop: a timeout is
   * the normal "nothing yet" answer and the loop continues, while any other failure ends it with
   * a frame the reducer can show. This is the sample's one place that turns a pull into the
   * dashboard's push model.
   */
  const pump = async <T>(
    next: () => Promise<T>,
    project: (value: T) => ServerFrame | null,
    isTerminal: (value: T) => boolean,
    done?: (value: T) => void,
    active: () => boolean = () => true,
    onError?: (error: unknown) => boolean | void,
    budgetMs = SCAN_PULL_TIMEOUT_MS,
  ) => {
    let earlyTimeouts = 0;
    while (!disposed && active()) {
      const startedAt = Date.now();
      let value: T;
      try {
        value = await next();
      } catch (error) {
        if (disposed || !active()) {
          return;
        }
        if ((error as { code?: string } | null)?.code === "bleng.timeout") {
          if (Date.now() - startedAt < budgetMs / 2) {
            earlyTimeouts += 1;
            if (earlyTimeouts < MAX_EARLY_TIMEOUTS) continue;
          } else {
            earlyTimeouts = 0;
            continue;
          }
        }
        if (onError?.(error) !== false) {
          frame(failureFrame(error));
        }
        return;
      }
      earlyTimeouts = 0;
      if (disposed || !active()) {
        return;
      }
      frame(project(value));
      if (isTerminal(value)) {
        done?.(value);
        return;
      }
    }
  };

  const guard = async (request: ClientRequest) => {
    try {
      await perform(request);
    } catch (error) {
      if (!disposed) {
        const failure = failureFrame(error);
        if (request.type === "connect" && request.requestId != null) {
          failure.requestId = request.requestId;
        }
        if (request.type === "cancel" && request.requestId != null) {
          failure.cancelRequestId = request.requestId;
        }
        frame(failure);
      }
    }
  };

  const start = async () => {
    const stopAdapter = await bleng.watchAdapter(
      (adapter) => !disposed && frame(adapterFrame(adapter)),
    );
    if (disposed) {
      stopAdapter();
      return;
    }
    stops = [stopAdapter];
    opened = true;
    events.onOpen();
  };
  void start().catch(() => {
    if (!disposed) events.onClose(false);
  });

  const linkFor = (connection: string): Link => {
    let link = links.get(connection);
    if (!link) {
      link = { connection, gatt: { gattSession: null }, lastRefresh: 0 };
      links.set(connection, link);
    }
    return link;
  };

  const clearSubscriptions = (link: Link) => {
    for (const [id, entry] of subscriptions) {
      if (entry.record.connection === link.connection) {
        subscriptions.delete(id);
        void entry.lane.detach().catch(() => {});
      }
    }
  };

  const invalidateSession = (link: Link) => {
    link.gatt = invalidateGatt(link.gatt);
    clearSubscriptions(link);
  };

  const activateSession = (link: Link, session: string) => {
    if (link.gatt.gattSession === session) return;
    clearSubscriptions(link);
    const { connection } = link;
    const epoch = { gattSession: session };
    link.gatt = epoch;
    void observeRetained(
      () => !disposed && links.get(connection) === link && link.gatt === epoch,
      (timeout) => bleng.awaitGattInvalidated(connection, session, timeout),
      () => {
        invalidateSession(link);
        frame({ type: "gattInvalidated", connection, session });
      },
      (error) => {
        // Losing observation withdraws the addresses but leaves native disable authority intact.
        link.gatt = { gattSession: null, unverifiedSession: session };
        frame({ ...failureFrame(error), lostGattObservation: { connection, session } });
      },
    );
  };

  const retire = (link: Link) => {
    snapshotVersion++;
    if (pending.size) {
      retiredDuringConnect.delete(link.connection);
      retiredDuringConnect.set(link.connection, snapshotVersion);
      if (retiredDuringConnect.size > MAX_RETAINED_ENDS) {
        const [oldest, version] = retiredDuringConnect.entries().next().value!;
        retiredDuringConnect.delete(oldest);
        evictedThrough = version;
      }
    }
    links.delete(link.connection);
    clearSubscriptions(link);
    // Even a retained end can precede the watcher's stop handle.
    void link.watcher?.then((stop) => stop?.());
  };

  const release = () => {
    if (disposed) return;
    disposed = true;
    pending.clear();
    retiredDuringConnect.clear();
    pendingSessionStops.clear();
    retiredScans.clear();
    highestScanSession = null;
    const activeScan = scan;
    scan = null;
    if (activeScan?.lane) {
      if (activeScan.session === null) {
        void activeScan.lane.cancelStart().catch(() => {});
      } else {
        void activeScan.lane.detach().catch(() => {});
      }
    }
    for (const entry of subscriptions.values()) {
      void entry.lane.detach().catch(() => {});
    }
    subscriptions.clear();
    stops.forEach((stop) => stop());
    stops = [];
    for (const link of links.values()) retire(link);
    if (opened) events.onClose(true);
  };

  const watchLinkEnd = (connection: string) => {
    const link = linkFor(connection);
    link.watcher ??= bleng.watchEnd(connection, (event) => {
      if (disposed || links.get(connection) !== link) return;
      retire(link);
      frame(endedFrame(event));
    }).catch(() => {
      delete link.watcher;
      return undefined;
    });
  };

  const drainScanStart = async (target: ScanEntry, lane: bleng.ScanLane): Promise<string | null> => {
    const startPromise = (target.startPromise ??= lane.waitUntilStarted());
    let resolvedSession: string | null = target.session;
    try {
      const started = await startPromise;
      resolvedSession = started.session;
      target.session = started.session;
      noteScanSession(started.session);
      return resolvedSession;
    } catch (error) {
      if (!bleng.isBlengTimeout(error)) {
        return resolvedSession;
      }
    }
    await drainTerminal(
      () => lane.waitUntilStarted(),
      (started) => {
        resolvedSession = started.session;
        target.session = started.session;
        noteScanSession(started.session);
      },
    );
    return resolvedSession;
  };

  const stopFallbackScan = (): Promise<void> =>
    enqueueScanControl(async () => {
      if (disposed || (scan !== null && scan.session !== null)) return;
      const startedScanEpoch = scanEpoch;
      const view = await bleng.status();
      if (disposed || (scan !== null && scan.session !== null) || scanEpoch !== startedScanEpoch) {
        return;
      }
      if (view.scan.state === "active") {
        const session = view.scan.session;
        if (isRetiredScan(session)) {
          if (observedScanSession === session) {
            frame({ type: "scanDone", session });
          }
          return;
        }
        // If an unconfirmed local `scanStart` raced this fallback stop, wait for `begin_scan`
        // acceptance so an accepted new scan is not cancelled while a rejected one still lets us
        // stop the pre-existing host scan.
        if (scan !== null && scan.session === null) {
          const racing = scan;
          const accepted =
            racing.lane !== null ||
            (await racing.lanePromise.then(
              () => true,
              () => false,
            ));
          if (disposed || (scan !== null && scan.session !== null)) return;
          if (accepted) {
            if (observedScanSession !== null && observedScanSession !== session) {
              frame({ type: "scanDone", session: observedScanSession });
            }
            return;
          }
        }
        const hadObserved = observedScanSession;
        await stopNativeScan(session);
        if (disposed || (scan !== null && scan.session !== null)) return;
        if (observedScanSession !== null && observedScanSession !== session) {
          frame({ type: "scanDone", session: observedScanSession });
        }
        if (
          observedScanSession === session ||
          (observedScanSession === null && hadObserved !== session)
        ) {
          frame({ type: "scanDone", session });
        }
      } else if (observedScanSession !== null) {
        frame({ type: "scanDone", session: observedScanSession });
      }
    });

  const perform = async (request: ClientRequest): Promise<void> => {
    if ("connection" in request) return performLink(request);
    switch (request.type) {
      case "hello":
      case "status": {
        const version = ++snapshotVersion;
        const startedScanEpoch = scanEpoch;
        const view = await (request.type === "hello" ? bleng.initialize() : bleng.status());
        if (disposed || version !== snapshotVersion) return;
        ownershipKnown = true;
        const restored = new Set(view.connections.map((item) => item.connection));
        for (const link of links.values()) {
          if (!restored.has(link.connection)) retire(link);
        }
        for (const connection of restored) watchLinkEnd(connection);
        // The plugin lists IDs only. Project addresses for cursors this window still owns.
        const active = view.subscriptions.flatMap(({ subscription }) => {
          const entry = subscriptions.get(subscription);
          return entry ? [entry.record] : [];
        });
        const scanView: StartView["scan"] =
          scan !== null && scan.session !== null
            ? { state: "active", session: scan.session }
            : scanEpoch !== startedScanEpoch
              ? observedScanSession !== null && !isRetiredScan(observedScanSession)
                ? { state: "active", session: observedScanSession }
                : { state: "idle" }
              : view.scan.state === "active" && isRetiredScan(view.scan.session)
                ? { state: "idle" }
                : view.scan;
        frame(helloFrame({ ...view, scan: scanView }, active));
        return;
      }
      case "cancel": {
        const key = request.requestId ?? Array.from(pending.keys()).at(-1);
        const correlation = typeof key === "string" ? { requestId: key } : {};
        const submission = key === undefined ? undefined : pending.get(key);
        const op = await submission?.catch(() => undefined);
        if (!op || (request.operation != null && request.operation !== "connect")) {
          frame({
            type: "cancelResult",
            ...correlation,
            operation: op ? "connect" : null,
            outcome: "notInFlight",
          });
          return;
        }
        const outcome = await op.cancel();
        frame({ type: "cancelResult", ...correlation, operation: "connect", outcome });
        return;
      }
      case "scanStart": {
        if (scan !== null) {
          throw new bleng.BlengError({
            domain: "lifecycle",
            code: "scan_active",
            message: "a scan is already active in this window",
          });
        }
        const lanePromise = bleng.beginScan({
          millis: request.millis ?? undefined,
          filters: request.filters,
        });
        const entry: ScanEntry = {
          lanePromise,
          lane: null,
          session: null,
          startPromise: null,
          stopRequested: false,
          stopPromise: null,
          doneEmitted: false,
          pumpExited: false,
        };
        scan = entry;
        const retireUnstarted = async (lane: bleng.ScanLane): Promise<void> => {
          await lane.cancelStart().catch(() => {});
          const resolvedSession = await drainScanStart(entry, lane);
          if (resolvedSession !== null && !entry.doneEmitted) {
            await stopNativeScan(resolvedSession, lane);
            if (!disposed && (scan === null || scan.session === null) && observedScanSession === resolvedSession) {
              frame({ type: "scanDone", session: resolvedSession });
            }
          } else if (resolvedSession !== null) {
            await lane.detach().catch(() => {});
          }
        };
        let lane: bleng.ScanLane;
        try {
          lane = await lanePromise;
        } catch (error) {
          if (scan === entry) scan = null;
          if (disposed || entry.stopRequested) return;
          throw error;
        }
        entry.lane = lane;
        // Host accepted `begin_scan`, proving any pre-existing scan already ended natively.
        if (!disposed && observedScanSession !== null) {
          frame({ type: "scanDone", session: observedScanSession });
        }
        if (entry.stopRequested) {
          // `scanStop` is awaiting `entry.lanePromise` and owns cancelling/stopping this lane.
          return;
        }
        if (disposed || scan !== entry) {
          void retireUnstarted(lane).catch(() => {});
          return;
        }
        // The start receipt is not a lane item: the scan is running once it is confirmed.
        const startPromise = (entry.startPromise ??= lane.waitUntilStarted());
        let started: bleng.ScanStartedView;
        try {
          started = await startPromise;
        } catch (error) {
          const wasCurrent = scan === entry && !entry.stopRequested;
          if (wasCurrent) scan = null;
          if (bleng.isBlengTimeout(error) && !entry.stopRequested) {
            void retireUnstarted(lane).catch(() => {});
          } else if (!disposed && wasCurrent && observedScanSession !== null) {
            frame({ type: "scanDone", session: observedScanSession });
          }
          if (disposed || entry.stopRequested) return;
          throw error;
        }
        entry.session = started.session;
        noteScanSession(started.session);
        if (entry.stopRequested) {
          // `scanStop` is awaiting `entry.startPromise` and owns stopping this exact session.
          return;
        }
        if (disposed || scan !== entry) {
          void stopNativeScan(started.session, lane).catch(() => {});
          return;
        }
        frame({ type: "scanStarted", session: started.session });
        void pump(
          () => lane.nextEvent(SCAN_PULL_TIMEOUT_MS),
          (event) => {
            if (event.kind === "ended") {
              if (event.session !== started.session) return null;
              markScanRetired(event.session);
              if (scan === entry) scan = null;
              if (entry.doneEmitted) return null;
              entry.doneEmitted = true;
            }
            return scanFrame(event);
          },
          (event) => event.kind === "ended" && event.session === started.session,
          undefined,
          () => !disposed && scan === entry && !entry.doneEmitted,
          (error) => {
            entry.pumpExited = true;
            const overflowed =
              bleng.isBlengError(error) &&
              error.domain === "delivery" &&
              error.code.endsWith("_overflow");
            if (entry.stopRequested) {
              // The stop owns the terminal; retain unexpected delivery failures on that session.
              const detachedByStop =
                bleng.isFailure(error) &&
                (error.code === "delivery.detached" || error.code === "no_scan");
              if (!detachedByStop) entry.pumpFailure = operationFailure(error);
              return false;
            }
            if (overflowed) {
              // Overflow detaches local observation while native scanning stays active; stop it so
              // the next scanStart does not collide with a leaked radio scan.
              void stopNativeScan(started.session).catch(() => {});
            }
            const wasCurrent = scan === entry;
            if (wasCurrent) scan = null;
            if (wasCurrent && !entry.doneEmitted) {
              entry.doneEmitted = true;
              frame(scanDone(started.session, operationFailure(error)));
            }
            return false;
          },
          SCAN_PULL_TIMEOUT_MS,
        );
        return;
      }
      case "scanWatch": {
        // There is one window and one owner here: `watch` is the same snapshot, not a new lease.
        if (scan !== null && scan.session !== null) {
          frame({ type: "watching", session: scan.session });
          return;
        }
        await enqueueScanControl(async () => {
          if (disposed) return;
          if (scan !== null && scan.session !== null) {
            frame({ type: "watching", session: scan.session });
            return;
          }
          const startedScanEpoch = scanEpoch;
          const view = await bleng.status();
          if (disposed || (scan !== null && scan.session !== null) || scanEpoch !== startedScanEpoch) {
            return;
          }
          if (view.scan.state === "active" && !isRetiredScan(view.scan.session)) {
            frame({ type: "watching", session: view.scan.session });
          } else {
            frame({
              type: "error",
              category: "request",
              domain: "input",
              code: "no_scan",
              message: "no scan is running in this window",
            });
          }
        });
        return;
      }
      case "scanStop": {
        const entry = scan;
        if (entry) {
          while (entry.stopPromise) {
            const current = entry.stopPromise;
            try {
              await current;
            } catch (error) {
              if (disposed) return;
              if (entry.stopPromise !== null && entry.stopPromise !== current) {
                continue;
              }
              if (scan !== entry) {
                if (bleng.isBlengTimeout(error) && (scan === null || scan.lane === null)) {
                  await stopFallbackScan();
                }
                return;
              }
              if (entry.stopPromise === null && bleng.isBlengTimeout(error)) {
                continue;
              }
              throw error;
            }
            if (disposed) return;
            if (scan !== entry) {
              if (entry.session !== null && !entry.doneEmitted && !isRetiredScan(entry.session)) {
                // Startup-phase timeout drain ended non-retiring and cleared `scan`; retry stop.
                await stopNativeScan(entry.session);
                if (!disposed && !entry.doneEmitted) {
                  entry.doneEmitted = true;
                  frame({ type: "scanDone", session: entry.session });
                }
              }
              return;
            }
          }
          entry.stopRequested = true;
          const stopTask = (async () => {
            let lane = entry.lane;
            if (lane === null) {
              try {
                lane = await entry.lanePromise;
                entry.lane = lane;
                if (!disposed && observedScanSession !== null) {
                  frame({ type: "scanDone", session: observedScanSession });
                }
              } catch {
                if (scan === entry) scan = null;
                if (!disposed) {
                  await stopFallbackScan();
                }
                return;
              }
            }
            if (entry.session === null) {
              await lane.cancelStart().catch(() => {});
              const resolvedSession = await drainScanStart(entry, lane);
              if (resolvedSession !== null && !entry.doneEmitted) {
                try {
                  await stopNativeScan(resolvedSession, lane);
                } catch (error) {
                  const drainPromise = pendingSessionStops.get(resolvedSession);
                  if (bleng.isBlengTimeout(error) && drainPromise !== undefined) {
                    entry.stopPromise = drainPromise.then(() => undefined);
                  } else if (scan === entry) {
                    scan = null;
                  }
                  throw error;
                }
                const wasCurrent = scan === entry;
                if (wasCurrent) scan = null;
                if ((wasCurrent || (scan === null && observedScanSession === resolvedSession)) && !entry.doneEmitted) {
                  entry.doneEmitted = true;
                  frame({ type: "scanDone", session: resolvedSession });
                }
              } else {
                if (resolvedSession !== null) {
                  await lane.detach().catch(() => {});
                }
                const wasCurrent = scan === entry;
                if (wasCurrent) scan = null;
                if (!disposed && wasCurrent && resolvedSession === null && observedScanSession !== null) {
                  frame({ type: "scanDone", session: observedScanSession });
                }
              }
              return;
            }
            const finishActiveStop = async () => {
              markScanRetired(entry.session!);
              await lane.detach().catch(() => {});
              const wasCurrent = scan === entry;
              if (wasCurrent) scan = null;
              if (wasCurrent && !entry.doneEmitted) {
                entry.doneEmitted = true;
                frame(scanDone(entry.session!, entry.pumpFailure));
              }
            };
            const handleActiveStopFailure = async (error: unknown) => {
              if (entry.pumpExited) {
                await lane.detach().catch(() => {});
                const wasCurrent = scan === entry;
                if (wasCurrent) scan = null;
                if (entry.pumpFailure?.domain === "delivery" && entry.pumpFailure.code.endsWith("_overflow")) {
                  void stopNativeScan(entry.session!).catch(() => {});
                }
                if (wasCurrent && !entry.doneEmitted) {
                  entry.doneEmitted = true;
                  frame(scanDone(entry.session!, entry.pumpFailure ?? operationFailure(error)));
                }
              } else {
                entry.stopRequested = false;
                entry.stopPromise = null;
              }
            };
            // Keep `scan === entry` until `beginStop()` settles so a transient stop error does
            // not detach or kill the pump and strand the UI in `scanning: true`.
            let stopOp: bleng.Capability<void>;
            try {
              stopOp = await lane.beginStop();
            } catch (error) {
              if (isScanRetiredError(error)) {
                await finishActiveStop();
                return;
              }
              await handleActiveStopFailure(error);
              throw error;
            }
            try {
              await stopOp.wait();
            } catch (error) {
              if (isScanRetiredError(error)) {
                await finishActiveStop();
                return;
              }
              if (bleng.isBlengTimeout(error)) {
                const drainTask = (async () => {
                  await stopOp.cancel().catch(() => {});
                  let settled = false;
                  let retired = false;
                  let stopError = error;
                  await drainTerminal(
                    () => stopOp.wait(),
                    () => {
                      settled = true;
                    },
                    (drainError) => {
                      stopError = drainError;
                      retired = isScanRetiredError(drainError);
                    },
                  );
                  if (settled || retired) {
                    markScanRetired(entry.session!);
                    await lane.detach().catch(() => {});
                    const wasCurrent = scan === entry;
                    if (wasCurrent) scan = null;
                    if (wasCurrent && !entry.doneEmitted) {
                      entry.doneEmitted = true;
                      frame(scanDone(entry.session!, entry.pumpFailure));
                    } else if (!disposed && scan === null && observedScanSession === entry.session) {
                      frame(scanDone(entry.session!, entry.pumpFailure));
                    }
                  } else {
                    await handleActiveStopFailure(stopError);
                  }
                })();
                entry.stopPromise = drainTask;
                throw error;
              }
              await handleActiveStopFailure(error);
              throw error;
            }
            await finishActiveStop();
          })();
          entry.stopPromise = stopTask;
          await stopTask;
          return;
        }
        await stopFallbackScan();
        return;
      }
      case "connect": {
        const started = snapshotVersion;
        const key = request.requestId ?? Symbol();
        const submission = request.autoConnect
          ? bleng.beginAutoConnect(request.peripheral)
          : bleng.beginConnect(request.peripheral);
        pending.set(key, submission);
        const clearPending = () => {
          if (pending.get(key) === submission) {
            pending.delete(key);
            if (!pending.size) retiredDuringConnect.clear();
          }
        };
        let op: bleng.Capability<bleng.ConnectionView> | undefined;
        try {
          op = await submission;
          const { connection } = await op.wait(request.timeoutMs ?? undefined);
          if (disposed) return;
          let confirmed = true;
          if (started < evictedThrough) {
            const version = snapshotVersion;
            const view = await bleng.status();
            if (disposed) return;
            if (view.scan.state === "active") noteScanSession(view.scan.session);
            confirmed = evictedThrough <= version && view.connections.some((item) => item.connection === connection);
          }
          if (!confirmed || (retiredDuringConnect.get(connection) ?? 0) > started) {
            throw new bleng.BlengError({ domain: "lifecycle", code: "no_connection", message: "Connection already ended" });
          }
          ownershipKnown = true;
          snapshotVersion++;
          const link = linkFor(connection);
          clearPending();
          frame({
            type: "connected",
            connection,
            ...(request.requestId != null ? { requestId: request.requestId } : {}),
          });
          if (!disposed && links.get(connection) === link) watchLinkEnd(connection);
        } catch (error) {
          if (op && bleng.isBlengTimeout(error)) {
            const pendingOp = op;
            void (async () => {
              await pendingOp.cancel().catch(() => {});
              await drainTerminal(
                () => pendingOp.wait(),
                async (late) => {
                  await run(bleng.beginDisconnect(late.connection)).catch(() => {});
                },
              );
            })();
          }
          throw error;
        } finally {
          clearPending();
        }
        return;
      }
      case "queryDevices": {
        const devices = await run(
          bleng.beginDeviceQuery(request.kind, request.services ?? []),
        );
        frame({ type: "devices", kind: request.kind, devices });
        return;
      }
      case "adoptPeripheral": {
        // Adoption is validation plus a receipt: nothing is connected, and the key is already the
        // id every later request uses. The plugin refuses a key that is not one.
        const { peripheral } = await bleng.adoptPeripheral(request.key);
        frame({ type: "peripheralAdopted", peripheral, source: "key" });
        return;
      }
      case "adoptPlatform": {
        // Unlike an inventory key, a platform identity is the backend's to resolve: the adapter
        // asks the platform and answers with a peripheral id, or a typed refusal. Nothing is
        // connected here either; the frame says `platform` so a client can tell the two answers
        // apart without depending on request order.
        const { peripheral } = await run(bleng.beginAdoptPlatform(request.platformId));
        frame({ type: "peripheralAdopted", peripheral, source: "platform" });
        return;
      }
      case "quit": {
        await bleng.close();
        frame({ type: "bye" });
        release();
        return;
      }
    }
  };

  const performLink = async (request: Extract<ClientRequest, { connection: string }>): Promise<void> => {
    const { connection } = request;
    if (ownershipKnown && !links.has(connection)) {
      throw new bleng.BlengError({ domain: "input", code: "no_connection", message: "Connection is no longer live" });
    }
    const link = linkFor(connection);
    // A reattached window can have an address before discovery. Once invalidated, no address
    // is usable until discovery establishes the next session. Never retarget a stale click.
    const matches = () => !("session" in request) || request.session === link.gatt.gattSession ||
      (request.type === "unsubscribe" && request.session === link.gatt.unverifiedSession) ||
      (link.gatt.gattSession === null && link.gatt.invalidatedThrough === undefined &&
        link.gatt.unverifiedSession === undefined && acceptsGatt(link.gatt, request.session));
    if (!matches()) {
      throw new bleng.BlengError({ domain: "input", code: "stale_session", message: "GATT session changed" });
    }
    const current = () => !disposed && links.get(connection) === link && matches();
    const publish = (value: ServerFrame) => {
      if (current()) frame(value);
    };
    switch (request.type) {
      case "disconnect": {
        await run(bleng.beginDisconnect(connection));
        if (!current()) return;
        ownershipKnown = true;
        retire(link);
        frame({ type: "disconnected", connection });
        return;
      }
      case "discoverGatt": {
        const order = ++submissionOrder;
        const gatt = await run(bleng.beginDiscoverGatt(connection));
        if (!current() || order < link.lastRefresh || !acceptsGatt(link.gatt, gatt.session)) return;
        activateSession(link, gatt.session);
        frame({ type: "gatt", connection, session: gatt.session, services: gatt.services });
        return;
      }
      case "readCharacteristic": {
        const value = await run(
          bleng.beginReadCharacteristic({
            connection,
            session: request.session,
            characteristic: request.characteristic,
          }),
        );
        publish({
          type: "read",
          connection: request.connection,
          session: request.session,
          characteristic: request.characteristic,
          value: bytesToBase64(value),
        });
        return;
      }
      case "writeCharacteristic": {
        await run(
          bleng.beginWriteCharacteristic(
            {
              connection,
              session: request.session,
              characteristic: request.characteristic,
            },
            decodeBase64(request.value),
            request.writeType,
          ),
        );
        publish({
          type: "written",
          connection: request.connection,
          session: request.session,
          characteristic: request.characteristic,
        });
        return;
      }
      case "readDescriptor": {
        const value = await run(
          bleng.beginReadDescriptor({
            connection,
            session: request.session,
            characteristic: request.characteristic,
            descriptor: request.descriptor,
          }),
        );
        publish({
          type: "descriptorRead",
          connection: request.connection,
          session: request.session,
          characteristic: request.characteristic,
          descriptor: request.descriptor,
          value: bytesToBase64(value),
        });
        return;
      }
      case "writeDescriptor": {
        await run(
          bleng.beginWriteDescriptor(
            {
              connection,
              session: request.session,
              characteristic: request.characteristic,
              descriptor: request.descriptor,
            },
            decodeBase64(request.value),
          ),
        );
        publish({
          type: "descriptorWritten",
          connection: request.connection,
          session: request.session,
          characteristic: request.characteristic,
          descriptor: request.descriptor,
        });
        return;
      }
      case "readRssi": {
        const rssi = await run(bleng.beginReadRssi(request.connection));
        publish({ type: "rssi", connection, rssi });
        return;
      }
      case "queryMtu":
      case "requestMtu": {
        const mtu =
          request.type === "queryMtu"
            ? await run(bleng.beginQueryMtu(request.connection))
            : await run(bleng.beginRequestMtu(request.connection, request.mtu));
        publish({
          type: "mtu",
          connection: request.connection,
          mtu: mtu.mtu,
          maximumWriteWithResponse: mtu.maximumWriteWithResponse,
          maximumWriteWithoutResponse: mtu.maximumWriteWithoutResponse,
        });
        return;
      }
      case "queryPhy":
      case "requestPhy": {
        const phy =
          request.type === "queryPhy"
            ? await run(bleng.beginQueryPhy(request.connection))
            : await run(bleng.beginRequestPhy(request.connection, request.preference));
        publish({
          type: "phy",
          connection: request.connection,
          txPhy: phy.txPhy,
          rxPhy: phy.rxPhy,
        });
        return;
      }
      case "setConnectionPriority": {
        await run(bleng.beginSetConnectionPriority(request.connection, request.priority));
        publish({
          type: "prioritySet",
          connection: request.connection,
          priority: request.priority,
        });
        return;
      }
      case "refreshGattCache": {
        // The receipt has no session. Capture its target before even the begin IPC can yield.
        const target = link.gatt;
        const order = ++submissionOrder;
        await run(bleng.beginGattCacheRefresh(connection));
        if (!current()) return;
        // If the retained wait won, keep the submission barrier without clearing twice.
        const session = target.gattSession ?? target.unverifiedSession;
        const alreadyInvalidated = session !== undefined && link.gatt.invalidatedThrough === session;
        const lost = session !== undefined && link.gatt.unverifiedSession === session;
        if (link.gatt !== target && !alreadyInvalidated && !lost) return;
        link.lastRefresh = Math.max(link.lastRefresh, order);
        if (alreadyInvalidated) return;
        invalidateSession(link);
        frame({ type: "gattCacheRefreshed", connection });
        return;
      }
      case "createBond": {
        const bondOp = await bleng.beginBond(request.connection, request.pin ?? undefined);
        let bond: bleng.BondView;
        try {
          bond = await bondOp.wait(request.timeoutMs ?? undefined);
        } catch (error) {
          if (bleng.isBlengTimeout(error)) {
            void (async () => {
              await bondOp.cancel().catch(() => {});
              await drainTerminal(() => bondOp.wait());
            })();
          }
          throw error;
        }
        publish({ type: "bondState", connection, state: bond.state });
        return;
      }
      case "removeBond": {
        const bond = await run(bleng.beginRemoveBond(connection));
        publish({ type: "bondState", connection, state: bond.state });
        return;
      }
      case "subscribe": {
        const lane = await bleng.beginSubscription(
          {
            connection,
            session: request.session,
            characteristic: request.characteristic,
          },
          request.mode,
        );
        let confirmed: bleng.SubscriptionView;
        try {
          confirmed = await lane.waitUntilEnabled();
        } catch (error) {
          if (bleng.isBlengTimeout(error)) {
            void (async () => {
              await lane.cancelEnable().catch(() => {});
              await drainTerminal(
                () => lane.waitUntilEnabled(),
                async () => {
                  try {
                    await run(lane.beginDisable()).catch(() => {});
                  } finally {
                    await lane.detach().catch(() => {});
                  }
                },
              );
            })();
          }
          throw error;
        }
        if (current()) activateSession(link, request.session);
        else if (disposed || links.get(connection) !== link || link.gatt.unverifiedSession !== request.session) {
          void run(lane.beginDisable())
            .catch(() => {})
            .finally(() => {
              void lane.detach().catch(() => {});
            });
          return;
        }
        const record = {
          connection,
          session: request.session,
          characteristic: request.characteristic,
          subscription: confirmed.subscription,
        };
        for (const [id, previous] of subscriptions) {
          if (previous.record.connection !== connection || previous.record.characteristic !== request.characteristic) continue;
          if (!newerResourceId(record.subscription, id)) {
            void run(lane.beginDisable())
              .catch(() => {})
              .finally(() => {
                void lane.detach().catch(() => {});
              });
            return;
          }
          subscriptions.delete(id);
          void previous.lane.detach().catch(() => {});
        }
        const entry: SubscriptionEntry = {
          lane,
          record,
          disabling: false,
          disablePromise: null,
          endedEmitted: false,
          pumpRetired: false,
        };
        snapshotVersion++;
        subscriptions.set(record.subscription, entry);
        frame({ type: "subscribed", ...record, actualMode: confirmed.actualMode });
        void pump(
          () => lane.nextEvent(NOTIFICATION_PULL_TIMEOUT_MS),
          (event) => {
            if (event.kind === "ended") {
              if (subscriptions.get(record.subscription) === entry) {
                subscriptions.delete(record.subscription);
              }
              if (event.reason === "gattInvalidated") invalidateSession(link);
              if (entry.endedEmitted) return null;
              entry.endedEmitted = true;
            }
            return notificationFrame(event);
          },
          (event) => event.kind === "ended",
          undefined,
          () => !disposed && links.get(connection) === link && subscriptions.get(record.subscription) === entry && !entry.endedEmitted,
          (error) => {
            const retired =
              bleng.isFailure(error) &&
              (error.code === "delivery.detached" || error.code === "no_subscription");
            if (retired) {
              entry.pumpRetired = true;
            }
            if (entry.disabling && retired) {
              // Host `retire_subscription_and_detach` completes before `wait_operation` replies;
              // suppress the expected pull error and let `unsubscribe` (or its drain) emit once.
              return false;
            }
            if (retired) {
              const wasCurrent = subscriptions.get(record.subscription) === entry;
              if (wasCurrent) {
                subscriptions.delete(record.subscription);
              }
              if (wasCurrent && !entry.endedEmitted) {
                entry.endedEmitted = true;
                frame({ type: "unsubscribed", subscription: record.subscription });
              }
              return false;
            }
            return true;
          },
          NOTIFICATION_PULL_TIMEOUT_MS,
        );
        return;
      }
      case "unsubscribe": {
        const entry = subscriptions.get(request.subscription);
        if (!entry || entry.record.connection !== request.connection || entry.record.session !== request.session) {
          throw new bleng.BlengError({ domain: "input", code: "no_subscription", message: "No matching subscription in this window" });
        }
        while (entry.disablePromise) {
          const current = entry.disablePromise;
          try {
            await current;
          } catch (error) {
            if (
              disposed ||
              links.get(connection) !== link ||
              subscriptions.get(request.subscription) !== entry
            ) {
              return;
            }
            if (
              entry.disablePromise !== current &&
              (entry.disablePromise !== null || bleng.isBlengTimeout(error))
            ) {
              continue;
            }
            throw error;
          }
          if (
            disposed ||
            links.get(connection) !== link ||
            subscriptions.get(request.subscription) !== entry
          ) {
            return;
          }
        }
        entry.disabling = true;
        const finishUnsubscribed = () => {
          void entry.lane.detach().catch(() => {});
          const wasCurrent = subscriptions.get(request.subscription) === entry;
          if (wasCurrent) {
            subscriptions.delete(request.subscription);
          }
          if (wasCurrent && !disposed && links.get(connection) === link && !entry.endedEmitted) {
            entry.endedEmitted = true;
            frame({ type: "unsubscribed", subscription: request.subscription });
          }
        };
        const task = (async () => {
          let disableOp: bleng.Capability<void>;
          try {
            disableOp = await entry.lane.beginDisable();
          } catch (error) {
            if (entry.pumpRetired || isSubscriptionRetiredError(error)) {
              finishUnsubscribed();
            } else {
              entry.disabling = false;
              entry.disablePromise = null;
            }
            throw error;
          }
          try {
            await disableOp.wait();
          } catch (error) {
            if (bleng.isBlengTimeout(error)) {
              const drainTask = (async () => {
                await disableOp.cancel().catch(() => {});
                let settled = false;
                let retiredByError = false;
                await drainTerminal(
                  () => disableOp.wait(),
                  () => {
                    settled = true;
                  },
                  (drainError) => {
                    retiredByError = isSubscriptionRetiredError(drainError);
                  },
                );
                if (settled || entry.pumpRetired || retiredByError) {
                  finishUnsubscribed();
                } else {
                  entry.disabling = false;
                  entry.disablePromise = null;
                }
              })();
              entry.disablePromise = drainTask;
            } else if (entry.pumpRetired || isSubscriptionRetiredError(error)) {
              finishUnsubscribed();
            } else {
              entry.disabling = false;
              entry.disablePromise = null;
            }
            throw error;
          }
          finishUnsubscribed();
        })();
        entry.disablePromise = task;
        await task;
        return;
      }

      default: {
        const unreachable: never = request;
        throw new Error(`unhandled request: ${JSON.stringify(unreachable)}`);
      }
    }
  };

  return {
    send(request) {
      if (disposed) {
        return false;
      }
      const rejection = requestIdError(request, (id) => pending.has(id));
      if (rejection) {
        frame(rejection);
        return false;
      }
      void guard(request);
      return true;
    },
    close: release,
  };
}
