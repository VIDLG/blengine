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
      return { type: "scanDone", session: event.session };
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
function failureFrame(error: unknown): Extract<ServerFrame, { type: "error" }> {
  if (!bleng.isFailure(error)) {
    const detail = error as { message?: string } | null;
    return {
      type: "error",
      category: "adapter",
      domain: "lifecycle",
      code: "bleng.closed",
      message: detail?.message ?? "the plugin refused the request",
    };
  }
  return {
    type: "error",
    category: "adapter",
    domain: error.domain,
    code: error.code,
    message: error.message,
    ...(error.platform !== undefined ? { platform: error.platform } : {}),
  };
}

/**
 * Submit and consume: the shape every request/response command has now.
 *
 * The plugin's `begin*` answers with a capability (`{ wait, cancel }`); this sample has no use for
 * the cancel half of a completed request, so it awaits the terminal in one line.
 */
async function run<T>(submitted: Promise<bleng.Capability<T>>): Promise<T> {
  const capability = await submitted;
  return capability.wait();
}

interface Link {
  connection: string;
  gatt: GattEpoch;
  lastRefresh: number;
  watcher?: Promise<(() => void) | undefined>;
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
  /** The scan lane this page is pumping, so `scan_stop` can stop the same one. */
  let scanLane: bleng.ScanLane | null = null;
  /** Subscription lanes, by id, so `unsubscribe` retires the lane it opened. */
  const subscriptions = new Map<string, { lane: bleng.SubscriptionLane; record: SubscriptionRecord }>();

  const frame = (value: TransportFrame | null) => {
    if (!disposed && value) {
      events.onFrame(value);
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
    project: (value: T) => ServerFrame,
    isTerminal: (value: T) => boolean,
    done?: (value: T) => void,
    active: () => boolean = () => true,
  ) => {
    while (!disposed && active()) {
      let value: T;
      try {
        value = await next();
      } catch (error) {
        if (disposed || !active()) {
          return;
        }
        if ((error as { code?: string } | null)?.code === "bleng.timeout") {
          continue;
        }
        frame(failureFrame(error));
        // A failed observation does not release the native stop or disable handle.
        return;
      }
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
    const activeScan = scanLane;
    scanLane = null;
    if (activeScan) void activeScan.detach().catch(() => {});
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

  const perform = async (request: ClientRequest): Promise<void> => {
    if ("connection" in request) return performLink(request);
    switch (request.type) {
      case "hello":
      case "status": {
        const version = ++snapshotVersion;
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
        frame(helloFrame(view, active));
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
        const lane = await bleng.beginScan({
          millis: request.millis ?? undefined,
          filters: request.filters,
        });
        scanLane = lane;
        // The start receipt is not a lane item: the scan is running once it is confirmed.
        let started: bleng.ScanStartedView;
        try {
          started = await lane.waitUntilStarted();
        } catch (error) {
          if (scanLane === lane) {
            scanLane = null;
          }
          throw error;
        }
        if (disposed || scanLane !== lane) {
          void lane.detach().catch(() => {});
          return;
        }
        frame({ type: "scanStarted", session: started.session });
        void pump(
          () => lane.nextEvent(SCAN_PULL_TIMEOUT_MS),
          scanFrame,
          (event) => event.kind === "ended",
          (event) => {
            if (scanLane === lane) {
              scanLane = null;
            }
            // scanDone clears the session. The wire carries diagnostics in a separate frame.
            if (event.kind === "ended" && event.failure) {
              frame(failureFrame(event.failure));
            }
          },
        );
        return;
      }
      case "scanWatch": {
        // There is one window and one owner here: `watch` is the same snapshot, not a new lease.
        const view = await bleng.status();
        if (view.scan.state === "active") {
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
        return;
      }
      case "scanStop": {
        const lane = scanLane;
        if (lane) {
          await run(lane.beginStop());
          if (scanLane === lane) {
            scanLane = null;
          }
          return;
        }
        // After webview reload or scanWatch, no local ScanLane exists; stop via session status.
        const view = await bleng.status();
        if (view.scan.state === "active") {
          const activeSession = view.scan.session;
          await run(bleng.beginStopScan(activeSession));
          frame({ type: "scanDone", session: activeSession });
        }
        return;
      }
      case "connect": {
        const started = snapshotVersion;
        const key = request.requestId ?? Symbol();
        const submission = request.autoConnect
          ? bleng.beginAutoConnect(request.peripheral)
          : bleng.beginConnect(request.peripheral);
        pending.set(key, submission);
        try {
          const op = await submission;
          const { connection } = await op.wait(request.timeoutMs ?? undefined);
          if (disposed) return;
          let confirmed = true;
          if (started < evictedThrough) {
            const version = snapshotVersion;
            const view = await bleng.status();
            if (disposed) return;
            confirmed = evictedThrough <= version && view.connections.some((item) => item.connection === connection);
          }
          if (!confirmed || (retiredDuringConnect.get(connection) ?? 0) > started) {
            throw new bleng.BlengError({ domain: "lifecycle", code: "no_connection", message: "Connection already ended" });
          }
          ownershipKnown = true;
          snapshotVersion++;
          linkFor(connection);
          frame({
            type: "connected",
            connection,
            ...(request.requestId != null ? { requestId: request.requestId } : {}),
          });
          if (!disposed) watchLinkEnd(connection);
        } finally {
          pending.delete(key);
          if (!pending.size) retiredDuringConnect.clear();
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
        const bond = await bondOp.wait(request.timeoutMs ?? undefined);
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
        const confirmed = await lane.waitUntilEnabled();
        if (current()) activateSession(link, request.session);
        else if (disposed || links.get(connection) !== link || link.gatt.unverifiedSession !== request.session) {
          void lane.detach().catch(() => {});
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
            void lane.detach().catch(() => {});
            return;
          }
          subscriptions.delete(id);
          void previous.lane.detach().catch(() => {});
        }
        const entry = { lane, record };
        snapshotVersion++;
        subscriptions.set(record.subscription, entry);
        frame({ type: "subscribed", ...record, actualMode: confirmed.actualMode });
        void pump(
          () => lane.nextEvent(NOTIFICATION_PULL_TIMEOUT_MS),
          (event) => {
            if (event.kind === "ended") {
              subscriptions.delete(record.subscription);
              if (event.reason === "gattInvalidated") invalidateSession(link);
            }
            return notificationFrame(event);
          },
          (event) => event.kind === "ended",
          undefined,
          () => current() && subscriptions.get(record.subscription) === entry,
        );
        return;
      }
      case "unsubscribe": {
        const entry = subscriptions.get(request.subscription);
        if (!entry || entry.record.connection !== request.connection || entry.record.session !== request.session) {
          throw new bleng.BlengError({ domain: "input", code: "no_subscription", message: "No matching subscription in this window" });
        }
        await run(entry.lane.beginDisable());
        if (!current() || subscriptions.get(request.subscription) !== entry) return;
        subscriptions.delete(request.subscription);
        frame({ type: "unsubscribed", subscription: request.subscription });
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
