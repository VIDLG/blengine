import {
  type AdapterView,
  type ConnectionEndedView,
  type NotificationEvent,
  type ScanEvent,
  type StartView,
} from "@blengine/tauri-bleng";
import * as bleng from "@blengine/tauri-bleng";

import { PROTOCOL_VERSION, bytesToBase64, type ClientRequest, type ServerFrame } from "@/protocol";
import type { Transport, TransportEvents } from "@/transport";

function base64ToBytes(encoded: string): Uint8Array {
  if (encoded.length === 0) return new Uint8Array(0);
  const binary = atob(encoded);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    out[i] = binary.charCodeAt(i);
  }
  return out;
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

/**
 * How long one pull waits before it counts as "nothing yet".
 *
 * The cursor's timeout is the page's own budget, not a failure: a scan with no peer and a
 * subscription whose peer is quiet are both normal, and the pump simply asks again.
 */
const SCAN_PULL_TIMEOUT_MS = 5_000;
const NOTIFICATION_PULL_TIMEOUT_MS = 5_000;

/** The hello frame a lease's snapshot becomes. */
function helloFrame(view: StartView): ServerFrame {
  return {
    type: "hello",
    protocolVersion: PROTOCOL_VERSION,
    contractVersion: view.contractVersion,
    platform: view.platform,
    adapter: view.adapter,
    clientId: CLIENT_ID,
    scan: view.scan,
    connections: view.connections.map((item) => item.connection),
    // The topology itself is not restorable, so a reattach re-discovers it; only the ids matter.
    subscriptions: [],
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
function failureFrame(error: unknown): ServerFrame {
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

export function tauriTransport(events: TransportEvents): Transport {
  let disposed = false;
  let stops: Array<() => void> = [];
  /** Per-link end watchers, so a live end reaches the page exactly once. */
  const ends = new Map<string, (() => void) | undefined>();
  let opened = false;
  /** The connect whose terminal this page is waiting for, so `cancel` can name it. */
  let pending: bleng.Capability<bleng.ConnectionView> | null = null;
  /** The scan lane this page is pumping, so `scan_stop` can stop the same one. */
  let scanLane: bleng.ScanLane | null = null;
  /** Subscription lanes, by id, so `unsubscribe` retires the lane it opened. */
  const subscriptions = new Map<string, bleng.SubscriptionLane>();
  /** The GATT session of each link, because `subscribe`/`read` must echo it back. */
  const sessions = new Map<string, string>();

  const frame = (value: ServerFrame | null) => {
    if (value) {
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
    done?: () => void,
  ) => {
    while (!disposed) {
      let value: T;
      try {
        value = await next();
      } catch (error) {
        if (disposed) {
          return;
        }
        if ((error as { code?: string } | null)?.code === "bleng.timeout") {
          continue;
        }
        frame(failureFrame(error));
        done?.();
        return;
      }
      if (disposed) {
        return;
      }
      frame(project(value));
      if (isTerminal(value)) {
        done?.();
        return;
      }
    }
  };

  const guard = async (work: () => Promise<void>) => {
    try {
      await work();
    } catch (error) {
      if (!disposed) {
        frame(failureFrame(error));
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
  void start().catch(() => events.onClose(false));

  const discover = async (connection: string) => {
    const gatt = await run(bleng.beginDiscoverGatt(connection));
    sessions.set(connection, gatt.session);
    frame({ type: "gatt", connection, session: gatt.session, services: gatt.services });
  };

  /**
   * Watch one link's retained end. A link that already ended answers on the first read, so a
   * reloaded page observes the same fact; a live link is reported once when it ends.
   */
  const watchLinkEnd = async (connection: string): Promise<void> => {
    if (ends.has(connection)) {
      return;
    }
    ends.set(connection, undefined);
    try {
      const stop = await bleng.watchEnd(connection, (event) => {
        if (disposed) {
          return;
        }
        ends.delete(connection);
        sessions.delete(connection);
        frame(endedFrame(event));
      });
      // A retained end can arrive before this promise settles; then the entry is already gone.
      if (disposed || !ends.has(connection)) {
        stop();
        return;
      }
      ends.set(connection, stop);
    } catch {
      ends.delete(connection);
    }
  };

  const sessionOf = (connection: string, announced: string): string => {
    // The page's own session id wins when it has one: a stale click must not invent a session.
    return sessions.get(connection) ?? announced;
  };

  const perform = async (request: ClientRequest): Promise<void> => {
    switch (request.type) {
      case "hello":
      case "status": {
        const view = await bleng.initialize();
        for (const link of view.connections) {
          sessions.delete(link.connection);
          // A link can end while no page is listening (a reload between the end and this call).
          // `watchEnd` answers a retained end at once and otherwise reports the live end.
          void watchLinkEnd(link.connection);
        }
        // A fresh window owns no cursor until it asks: a reattach lists what the owner still
        // holds, and this page pulls those afresh.
        scanLane = null;
        subscriptions.clear();
        frame(helloFrame(view));
        return;
      }
      case "cancel": {
        if (!pending) {
          frame({ type: "cancelResult", operation: null, outcome: "notInFlight" });
          return;
        }
        const result = await pending.cancel();
        // The daemon frame carries a boolean; the plugin answers with the typed outcome, and only
        // `requested` means a controller accepted the request.
        frame({
          type: "cancelResult",
          operation: "connect",
          outcome: result.outcome,
        });
        return;
      }
      case "scanStart": {
        const lane = await bleng.beginScan({
          millis: request.millis ?? undefined,
          filters: request.filters,
        });
        scanLane = lane;
        // The start receipt is not a lane item: the scan is running once it is confirmed.
        const started = await lane.waitUntilStarted();
        frame({ type: "scanStarted", session: started.session });
        void pump(
          () => lane.nextEvent(SCAN_PULL_TIMEOUT_MS),
          scanFrame,
          (event) => event.kind === "ended",
          () => {
            if (scanLane === lane) {
              scanLane = null;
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
        }
        return;
      }
      case "connect": {
        const op = request.autoConnect
          ? await bleng.beginAutoConnect(request.peripheral)
          : await bleng.beginConnect(request.peripheral);
        pending = op;
        try {
          // The receipt names the link; the end is its own retained pull, so it can never
          // overtake the connect this frame announces.
          const { connection } = await op.wait(request.timeoutMs ?? undefined);
          if (pending === op) {
            pending = null;
          }
          frame({ type: "connected", connection });
          void watchLinkEnd(connection);
        } catch (error) {
          if (pending === op) {
            pending = null;
          }
          // The error frame is the request's terminal, and the reducer clears `pending` on it.
          throw error;
        }
        return;
      }
      case "disconnect": {
        await run(bleng.beginDisconnect(request.connection));
        sessions.delete(request.connection);
        frame({ type: "disconnected", connection: request.connection });
        return;
      }
      case "discoverGatt": {
        await discover(request.connection);
        return;
      }
      case "readCharacteristic": {
        const value = await run(
          bleng.beginReadCharacteristic({
            connection: request.connection,
            session: sessionOf(request.connection, request.session),
            characteristic: request.characteristic,
          }),
        );
        frame({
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
              connection: request.connection,
              session: sessionOf(request.connection, request.session),
              characteristic: request.characteristic,
            },
            base64ToBytes(request.value),
            request.writeType,
          ),
        );
        frame({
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
            connection: request.connection,
            session: sessionOf(request.connection, request.session),
            characteristic: request.characteristic,
            descriptor: request.descriptor,
          }),
        );
        frame({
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
              connection: request.connection,
              session: sessionOf(request.connection, request.session),
              characteristic: request.characteristic,
              descriptor: request.descriptor,
            },
            base64ToBytes(request.value),
          ),
        );
        frame({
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
        frame({ type: "rssi", connection: request.connection, rssi });
        return;
      }
      case "queryMtu":
      case "requestMtu": {
        const mtu =
          request.type === "queryMtu"
            ? await run(bleng.beginQueryMtu(request.connection))
            : await run(bleng.beginRequestMtu(request.connection, request.mtu));
        frame({
          type: "mtu",
          connection: request.connection,
          mtu: mtu.mtu,
          maximumWriteWithResponse: mtu.maximumWriteWithResponse,
          maximumWriteWithoutResponse: mtu.maximumWriteWithoutResponse,
        });
        return;
      }
      case "setConnectionPriority": {
        await run(bleng.beginSetConnectionPriority(request.connection, request.priority));
        frame({
          type: "prioritySet",
          connection: request.connection,
          priority: request.priority,
        });
        return;
      }
      case "refreshGattCache": {
        await run(bleng.beginGattCacheRefresh(request.connection));
        sessions.delete(request.connection);
        frame({ type: "gattCacheRefreshed", connection: request.connection });
        return;
      }
      case "createBond": {
        const bondOp = await bleng.beginBond(request.connection, request.pin ?? undefined);
        const bond = await bondOp.wait(request.timeoutMs ?? undefined);
        frame({ type: "bondState", connection: request.connection, state: bond.state });
        return;
      }
      case "removeBond": {
        const bond = await run(bleng.beginRemoveBond(request.connection));
        frame({ type: "bondState", connection: request.connection, state: bond.state });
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
        // connected here either; the frame says `platform` so a client can tell the two apart
        // without relying on request order.
        const { peripheral } = await run(bleng.adoptPlatform(request.platformId));
        frame({ type: "peripheralAdopted", peripheral, source: "platform" });
        return;
      }
      case "subscribe": {
        const lane = await bleng.beginSubscription(
          {
            connection: request.connection,
            session: sessionOf(request.connection, request.session),
            characteristic: request.characteristic,
          },
          request.mode,
        );
        const confirmed = await lane.waitUntilEnabled();
        subscriptions.set(confirmed.subscription, lane);
        frame({
          type: "subscribed",
          connection: request.connection,
          session: request.session,
          characteristic: request.characteristic,
          subscription: confirmed.subscription,
          actualMode: confirmed.actualMode,
        });
        void pump(
          () => lane.nextEvent(NOTIFICATION_PULL_TIMEOUT_MS),
          notificationFrame,
          (event) => event.kind === "ended",
          () => subscriptions.delete(confirmed.subscription),
        );
        return;
      }
      case "unsubscribe": {
        const lane = subscriptions.get(request.subscription);
        if (lane) {
          await run(lane.beginDisable());
          subscriptions.delete(request.subscription);
        }
        frame({ type: "unsubscribed", subscription: request.subscription });
        return;
      }
      case "quit": {
        await bleng.close();
        frame({ type: "bye" });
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
        return;
      }
      void guard(() => perform(request));
    },
    close() {
      disposed = true;
      stops.forEach((stop) => stop());
      stops = [];
      for (const stop of ends.values()) {
        stop?.();
      }
      ends.clear();
      if (opened) {
        events.onClose(true);
      }
    },
  };
}
