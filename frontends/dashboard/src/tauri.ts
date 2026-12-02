import {
  type AdapterView,
  type ConnectionEndedView,
  type NotificationEvent,
  type ScanEvent,
  type StartView,
} from "@blengine/tauri-bleng";
import * as bleng from "@blengine/tauri-bleng";

import { platformIdentity } from "@/failure";
import { PROTOCOL_VERSION, type ClientRequest, type ServerFrame } from "@/protocol";
import type { Transport, TransportEvents } from "@/transport";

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
    protocol_version: PROTOCOL_VERSION,
    contract_version: view.contract_version,
    platform: view.platform,
    adapter: view.adapter,
    client_id: CLIENT_ID,
    scan: view.scanning && view.scan_session
      ? { state: "active", session: view.scan_session }
      : { state: "idle" },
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
      };
    case "ended":
      return { type: "scan_done", session: event.session };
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
        value: event.value,
      };
    case "ended":
      return { type: "notification_ended", subscription: event.subscription, reason: event.reason };
  }
}

function endedFrame(end: ConnectionEndedView): ServerFrame {
  return {
    type: "connection_ended",
    connection: end.connection,
    by: end.by,
    message: end.error,
  };
}

/**
 * A rejected promise is a frame the reducer can show, never a silent click.
 *
 * The failure's `message` is display text that deliberately carries no platform wording (the same
 * field the RN bridge exposes), so the platform's own identity is appended from the structured
 * `platform` details — the ATT code a peer's refusal is proved by lives there and nowhere else.
 */
function failureFrame(error: unknown): ServerFrame {
  if (!bleng.isFailure(error)) {
    const detail = error as { message?: string } | null;
    return {
      type: "error",
      category: "adapter",
      code: "bleng.closed",
      message: detail?.message ?? "the plugin refused the request",
    };
  }
  const identity = platformIdentity(error.platform);
  return {
    type: "error",
    category: "adapter",
    code: error.code,
    message: identity === null ? error.message : `${error.message} [${identity}]`,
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
    const stop = await bleng.watchEnd(connection, (event) => {
      if (disposed) {
        return;
      }
      ends.delete(connection);
      frame(endedFrame(event));
    });
    // A retained end can arrive before this promise settles; then the entry is already gone.
    if (disposed || !ends.has(connection)) {
      stop();
      return;
    }
    ends.set(connection, stop);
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
          frame({ type: "cancel_result", operation: null, cancelled: false });
          return;
        }
        const result = await pending.cancel();
        // The daemon frame carries a boolean; the plugin answers with the typed outcome, and only
        // `requested` means a controller accepted the request.
        frame({
          type: "cancel_result",
          operation: "connect",
          cancelled: result.outcome === "requested",
        });
        return;
      }
      case "scan_start": {
        const lane = await bleng.beginScan({
          millis: request.millis ?? undefined,
          filters: request.filters,
        });
        scanLane = lane;
        // The start receipt is not a lane item: the scan is running once it is confirmed.
        const started = await lane.waitUntilStarted();
        frame({ type: "scan_started", session: started.session });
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
      case "scan_watch": {
        // There is one window and one owner here: `watch` is the same snapshot, not a new lease.
        const view = await bleng.status();
        if (view.scanning && view.scan_session) {
          frame({ type: "watching", session: view.scan_session });
        } else {
          frame({
            type: "error",
            category: "scan",
            code: "no_scan",
            message: "no scan is running in this window",
          });
        }
        return;
      }
      case "scan_stop": {
        const lane = scanLane;
        scanLane = null;
        if (lane) {
          await run(lane.beginStop());
        }
        return;
      }
      case "connect": {
        pending = request.auto_connect
          ? await bleng.beginAutoConnect(request.peripheral)
          : await bleng.beginConnect(request.peripheral);
        try {
          // The receipt names the link; the end is its own retained pull, so it can never
          // overtake the connect this frame announces.
          const { connection } = await pending.wait();
          pending = null;
          frame({ type: "connected", connection });
          void watchLinkEnd(connection);
        } catch (error) {
          pending = null;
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
      case "discover_gatt": {
        await discover(request.connection);
        return;
      }
      case "read_characteristic": {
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
          value,
        });
        return;
      }
      case "write_characteristic": {
        await run(
          bleng.beginWriteCharacteristic(
            {
              connection: request.connection,
              session: sessionOf(request.connection, request.session),
              characteristic: request.characteristic,
            },
            request.value,
            request.write_type,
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
      case "read_descriptor": {
        const value = await run(
          bleng.beginReadDescriptor({
            connection: request.connection,
            session: sessionOf(request.connection, request.session),
            characteristic: request.characteristic,
            descriptor: request.descriptor,
          }),
        );
        frame({
          type: "descriptor_read",
          connection: request.connection,
          session: request.session,
          characteristic: request.characteristic,
          descriptor: request.descriptor,
          value,
        });
        return;
      }
      case "write_descriptor": {
        await run(
          bleng.beginWriteDescriptor(
            {
              connection: request.connection,
              session: sessionOf(request.connection, request.session),
              characteristic: request.characteristic,
              descriptor: request.descriptor,
            },
            request.value,
          ),
        );
        frame({
          type: "descriptor_written",
          connection: request.connection,
          session: request.session,
          characteristic: request.characteristic,
          descriptor: request.descriptor,
        });
        return;
      }
      case "read_rssi": {
        const rssi = await run(bleng.beginReadRssi(request.connection));
        frame({ type: "rssi", connection: request.connection, rssi });
        return;
      }
      case "query_mtu":
      case "request_mtu": {
        const mtu =
          request.type === "query_mtu"
            ? await run(bleng.beginQueryMtu(request.connection))
            : await run(bleng.beginRequestMtu(request.connection, request.mtu));
        frame({
          type: "mtu",
          connection: request.connection,
          mtu: mtu.mtu,
          max_write_with_response: mtu.maximum_write_with_response,
          max_write_without_response: mtu.maximum_write_without_response,
        });
        return;
      }
      case "set_connection_priority": {
        await run(bleng.beginSetConnectionPriority(request.connection, request.priority));
        frame({
          type: "priority_set",
          connection: request.connection,
          priority: request.priority,
        });
        return;
      }
      case "refresh_gatt_cache": {
        await run(bleng.beginGattCacheRefresh(request.connection));
        sessions.delete(request.connection);
        frame({ type: "gatt_cache_refreshed", connection: request.connection });
        return;
      }
      case "create_bond": {
        const bond = await run(
          bleng.beginBond(request.connection, request.pin ?? undefined),
        );
        frame({ type: "bond_state", connection: request.connection, state: bond.state });
        return;
      }
      case "remove_bond": {
        const bond = await run(bleng.beginRemoveBond(request.connection));
        frame({ type: "bond_state", connection: request.connection, state: bond.state });
        return;
      }
      case "query_devices": {
        const devices = await run(
          bleng.beginDeviceQuery(request.kind, request.services ?? []),
        );
        frame({ type: "devices", kind: request.kind, devices });
        return;
      }
      case "adopt_peripheral": {
        // Adoption is validation plus a receipt: nothing is connected, and the key is already the
        // id every later request uses. The plugin refuses a key that is not one.
        const { peripheral } = await bleng.adoptPeripheral(request.key);
        frame({ type: "peripheral_adopted", peripheral, source: "key" });
        return;
      }
      case "adopt_platform": {
        // Unlike an inventory key, a platform identity is the backend's to resolve: the adapter
        // asks the platform and answers with a peripheral id, or a typed refusal. Nothing is
        // connected here either; the frame says `platform` so a client can tell the two apart
        // without relying on request order.
        const { peripheral } = await run(bleng.adoptPlatform(request.platform_id));
        frame({ type: "peripheral_adopted", peripheral, source: "platform" });
        return;
      }
      case "associate_companion": {
        await run(
          bleng.beginCompanionAssociation(request.service_uuids, request.display_name ?? undefined),
        );
        frame({ type: "companion_associated" });
        return;
      }
      case "set_adapter_enabled": {
        await run(bleng.beginAdapterControl(request.enabled));
        frame({ type: "adapter_set", enabled: request.enabled });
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
          actual_mode: confirmed.actual_mode,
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
        subscriptions.delete(request.subscription);
        if (lane) {
          await run(lane.beginDisable());
        }
        frame({ type: "unsubscribed", subscription: request.subscription });
        return;
      }
      case "quit": {
        await bleng.shutdown();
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
