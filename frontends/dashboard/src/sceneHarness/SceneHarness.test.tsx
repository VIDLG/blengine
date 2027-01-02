import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { Ids, RUN_STATUS_KEYS } from "@blengine/scene-contract";
import type {
  Capability,
  ConnectionEndedView,
  DeviceRecord,
  Failure,
  GattService,
  NotificationEvent,
  ScanEvent,
  ScanLane,
  StartView,
  SubscriptionLane,
} from "@blengine/tauri/commands";
import type { TauriBlengClient } from "./client";
import { SceneHarnessController } from "./controller";
import { SceneHarnessView } from "./SceneHarness";

const SERVICE_UUID = "12345678-1234-5678-1234-56789abcdef0";
const CHAR_RW_UUID = "12345678-1234-5678-1234-56789abcdef1";
const CHAR_NOTIFY_UUID = "12345678-1234-5678-1234-56789abcdef2";
const CCCD_UUID = "00002902-0000-1000-8000-00805f9b34fb";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function cap<T>(value: T | Promise<T>, onCancel?: () => void): Capability<T> {
  return {
    operation: 1,
    wait: async () => await value,
    cancel: async () => {
      onCancel?.();
      return "requested";
    },
  };
}

function parseRunStatus(encoded: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const part of encoded.split(";")) {
    const eq = part.indexOf("=");
    expect(eq).toBeGreaterThan(0);
    out[part.slice(0, eq)] = part.slice(eq + 1);
  }
  expect(Object.keys(out)).toEqual([...RUN_STATUS_KEYS]);
  return out;
}

function createFakeClient(overrides: Partial<TauriBlengClient> = {}): {
  client: TauriBlengClient;
  endLink: (event: ConnectionEndedView) => void;
  pushNotification: (event: NotificationEvent) => void;
} {
  let linkEndGate = deferred<ConnectionEndedView>();
  let nextSession = 7;
  const notificationQueue: NotificationEvent[] = [];
  let notificationWaiter: ReturnType<typeof deferred<NotificationEvent>> | undefined;

  const services: GattService[] = [
    {
      id: "1",
      uuid: SERVICE_UUID,
      primary: true,
      characteristics: [
        {
          id: "10",
          uuid: CHAR_RW_UUID,
          properties: {
            readable: true,
            writableWithResponse: true,
            writableWithoutResponse: false,
            notifiable: false,
            indicatable: false,
          },
          descriptors: [],
        },
        {
          id: "11",
          uuid: CHAR_NOTIFY_UUID,
          properties: {
            readable: true,
            writableWithResponse: false,
            writableWithoutResponse: false,
            notifiable: true,
            indicatable: false,
          },
          descriptors: [
            { id: "100", uuid: CCCD_UUID },
            { id: "101", uuid: "00002901-0000-1000-8000-00805f9b34fb" },
          ],
        },
      ],
    },
  ];

  const devices: DeviceRecord[] = [
    {
      key: "42",
      platformId: "AA:BB:CC:DD:EE:FF",
      localName: "BlengPeer",
      connected: true,
      bonded: false,
    },
  ];

  const startView: StartView = {
    platform: "android",
    contractVersion: 1,
    adapter: {
      state: "poweredOn",
      scanAuthorization: "authorized",
      connectionAuthorization: "authorized",
      name: "Pixel BLE",
    },
    adapterVersion: 1,
    scan: { state: "idle" },
    connections: [],
    subscriptions: [],
  };

  const scanEvents: ScanEvent[] = [
    {
      kind: "advertisement",
      peripheral: "42",
      rssi: -48,
      name: "BlengPeer",
      services: [SERVICE_UUID],
      manufacturerData: [{ companyId: 89, payload: new Uint8Array([0x01, 0x02]) }],
      serviceData: [{ serviceUuid: SERVICE_UUID, payload: new Uint8Array([0xaa, 0xbb]) }],
      connectable: true,
    },
  ];

  const client: TauriBlengClient = {
    initialize: async () => startView,
    close: async () => ({
      active_scans: 0,
      active_connections: 0,
      active_subscriptions: 0,
    }),
    beginScan: async (): Promise<ScanLane> => ({
      operation: 1,
      waitUntilStarted: async () => ({ session: "1" }),
      cancelStart: async () => "requested",
      nextEvent: async () =>
        scanEvents.shift() ?? {
          kind: "advertisement",
          peripheral: "42",
          rssi: -49,
          name: "BlengPeer",
          services: [SERVICE_UUID],
        },
      nextEvents: async () => [
        scanEvents.shift() ?? {
          kind: "advertisement",
          peripheral: "42",
          rssi: -49,
          name: "BlengPeer",
          services: [SERVICE_UUID],
        },
      ],
      isScanning: true,
      events: async function* () {},
      beginStop: async () => cap(undefined),
      detach: async () => undefined,
    }),
    beginConnect: async () => cap({ connection: "99" }),
    beginAutoConnect: async () => cap({ connection: "100" }),
    connectionEnd: async () => linkEndGate.promise,
    beginDisconnect: async () => cap(undefined),
    beginDiscoverGatt: async () => cap({ session: String(nextSession++), services }),
    awaitGattInvalidated: () => new Promise<void>(() => {}),
    beginReadCharacteristic: async () => cap(new TextEncoder().encode("hi")),
    beginWriteCharacteristic: async () => cap(undefined),
    beginReadDescriptor: async () => cap(new Uint8Array([0x01, 0x00])),
    beginWriteDescriptor: async () => cap(undefined),
    beginReadRssi: async () => cap(-52),
    beginQueryMtu: async () =>
      cap({ mtu: 247, maximumWriteWithResponse: 244, maximumWriteWithoutResponse: 244 }),
    beginRequestMtu: async () =>
      cap({ mtu: 247, maximumWriteWithResponse: 244, maximumWriteWithoutResponse: 244 }),
    beginQueryPhy: async () => cap({ txPhy: "le1m", rxPhy: "le1m" }),
    beginRequestPhy: async () => cap({ txPhy: "le2m", rxPhy: "le2m" }),
    beginSetConnectionPriority: async () => cap(undefined),
    beginGattCacheRefresh: async () => cap(undefined),
    beginDeviceQuery: async () => cap(devices),
    adoptPeripheral: async (key) => ({ peripheral: key }),
    beginAdoptPlatform: async () => cap({ peripheral: "42" }),
    beginSubscription: async (): Promise<SubscriptionLane> => ({
      operation: 2,
      waitUntilEnabled: async () => ({
        subscription: "55",
        actualMode: "notification",
      }),
      cancelEnable: async () => "requested",
      events: async function* () {},
      nextEvent: async () => {
        const queued = notificationQueue.shift();
        if (queued !== undefined) return queued;
        notificationWaiter = deferred<NotificationEvent>();
        return notificationWaiter.promise;
      },
      nextEvents: async () => {
        const queued = notificationQueue.shift();
        if (queued !== undefined) return [queued];
        notificationWaiter = deferred<NotificationEvent>();
        return [await notificationWaiter.promise];
      },
      beginDisable: async () => cap(undefined),
      detach: async () => undefined,
    }),
    beginBond: async () => ({
      operation: 101,
      wait: async () => ({ state: "bonded" as const }),
      cancel: async () => "requested" as const,
      nextState: async () => ({ kind: "state" as const, state: "bonded" as const, ended: true }),
    }),
    beginRemoveBond: async () => ({
      operation: 102,
      wait: async () => ({ state: "none" as const }),
      cancel: async () => "requested" as const,
      nextState: async () => ({ kind: "state" as const, state: "none" as const, ended: true }),
    }),
    ...overrides,
  };

  return {
    client,
    endLink: (event) => {
      linkEndGate.resolve(event);
      linkEndGate = deferred<ConnectionEndedView>();
    },
    pushNotification: (event) => {
      if (notificationWaiter !== undefined) {
        const waiter = notificationWaiter;
        notificationWaiter = undefined;
        waiter.resolve(event);
      } else {
        notificationQueue.push(event);
      }
    },
  };
}

async function connectedScene(client: TauriBlengClient) {
  const ctrl = new SceneHarnessController(client);
  await ctrl.startSession();
  await ctrl.startScan();
  await ctrl.pullScan();
  await ctrl.connect();
  ctrl.setGattTarget(CHAR_RW_UUID);
  return ctrl;
}

const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

describe("Tauri RN-aligned SceneHarness", () => {
  it("retries an idle wait and retires just the invalidated database without a subscription", async () => {
    const expired = deferred<void>();
    const watch = vi.fn<TauriBlengClient["awaitGattInvalidated"]>()
      .mockRejectedValueOnce({ domain: "observation", code: "bleng.timeout", message: "idle" })
      .mockReturnValue(expired.promise);
    const { client } = createFakeClient({ awaitGattInvalidated: watch });
    const read = vi.spyOn(client, "beginReadCharacteristic");
    const ctrl = await connectedScene(client);
    await ctrl.discoverGatt();
    expect(watch.mock.calls.map(([link, session]) => [link, session])).toEqual([["99", "7"], ["99", "7"]]);
    expect(ctrl.getSnapshot().canReadGatt).toBe(true);
    expired.resolve();
    await settle();
    expect(ctrl.getSnapshot().view).toMatchObject({ link: "connected", gattPhase: "none", gatt: undefined });
    expect(ctrl.getSnapshot().canReadGatt).toBe(false);
    await ctrl.readGatt();
    expect(read).not.toHaveBeenCalled();
    await ctrl.closeSession();
  });

  it("does not revive a subscription confirmed after retained invalidation", async () => {
    const expired = deferred<void>();
    const { client } = createFakeClient({ awaitGattInvalidated: () => expired.promise });
    const begin = client.beginSubscription;
    const enabled = deferred<Awaited<ReturnType<SubscriptionLane["waitUntilEnabled"]>>>();
    client.beginSubscription = async (...args) => ({
      ...await begin(...args), waitUntilEnabled: () => enabled.promise,
    });
    const ctrl = await connectedScene(client);
    await ctrl.discoverGatt();
    const enabling = ctrl.enableNotifications(CHAR_NOTIFY_UUID);
    await settle();
    expired.resolve();
    await settle();
    enabled.resolve({ subscription: "55", actualMode: "notification" });
    await enabling;
    expect(ctrl.getSnapshot()).toMatchObject({
      canPullNotification: false, canDisableNotifications: false,
      view: { notifyPhase: "ended", gattPhase: "none", link: "connected" },
    });
    expect(ctrl.getSnapshot().actionLedger).toContain("|notify-enable-wait|succeeded|");
    await ctrl.closeSession();
  });

  it("keeps stale read and descriptor receipts out of the replacement database", async () => {
    const bytes = deferred<Uint8Array>();
    const { client } = createFakeClient({
      beginReadCharacteristic: async () => cap(bytes.promise),
      beginReadDescriptor: async () => cap(bytes.promise),
    });
    const ctrl = await connectedScene(client);
    await ctrl.discoverGatt();
    ctrl.setGattTarget(CHAR_NOTIFY_UUID);
    const reading = ctrl.readGatt();
    const descriptor = ctrl.readDescriptor();
    await settle();
    await ctrl.discoverGatt();
    bytes.resolve(new Uint8Array([1, 0]));
    await Promise.all([reading, descriptor]);
    expect(ctrl.getSnapshot()).toMatchObject({
      canWriteDescriptor: false,
      view: { gatt: { session: "8" }, gattResult: undefined, descriptorValue: undefined },
    });
    expect(ctrl.getSnapshot().actionLedger).toContain("|descriptor-read-wait|succeeded|");
    await ctrl.closeSession();
  });

  it("settles a late descriptor submission without lending its bytes to the new CCCD", async () => {
    const { client } = createFakeClient();
    const submitted = deferred<Capability<Uint8Array>>();
    const cancelled = vi.fn();
    client.beginReadDescriptor = vi.fn(client.beginReadDescriptor).mockReturnValueOnce(submitted.promise);
    const write = vi.spyOn(client, "beginWriteDescriptor");
    const ctrl = await connectedScene(client);
    await ctrl.discoverGatt();
    ctrl.setGattTarget(CHAR_NOTIFY_UUID);
    ctrl.setDescriptorTarget("2901");
    const reading = ctrl.readDescriptor();
    ctrl.setDescriptorTarget("2902");
    expect(ctrl.getSnapshot().canReadDescriptor).toBe(false);
    submitted.resolve(cap(new Uint8Array([0x41, 0x42]), cancelled));
    await reading;
    expect(cancelled).not.toHaveBeenCalled();
    expect(ctrl.getSnapshot().actionLedger).toContain("|descriptor-read-wait|succeeded|");
    expect(parseRunStatus(ctrl.getSnapshot().runStatus)).toMatchObject({
      descriptor: "none", descriptorValue: "none", descriptorReadTotal: "0",
    });
    expect(ctrl.getSnapshot().canWriteDescriptor).toBe(false);
    await ctrl.writeDescriptor();
    expect(write).not.toHaveBeenCalled();
    await ctrl.readDescriptor();
    await ctrl.writeDescriptor();
    expect(write).toHaveBeenCalledWith(expect.objectContaining({ descriptor: "100" }), new Uint8Array([1, 0]));
    await ctrl.closeSession();
  });

  it.each(["characteristic", "descriptor"])("fences a descriptor read across %s A → B → A", async (field) => {
    const bytes = deferred<Uint8Array>();
    const { client } = createFakeClient({ beginReadDescriptor: async () => cap(bytes.promise) });
    const ctrl = await connectedScene(client);
    await ctrl.discoverGatt();
    ctrl.setGattTarget(CHAR_NOTIFY_UUID);
    const reading = ctrl.readDescriptor();
    await settle();
    if (field === "characteristic") {
      ctrl.setGattTarget(CHAR_RW_UUID);
      ctrl.setGattTarget(CHAR_NOTIFY_UUID);
    } else {
      ctrl.setDescriptorTarget("2901");
      ctrl.setDescriptorTarget(CCCD_UUID);
    }
    bytes.resolve(new Uint8Array([1, 0]));
    await reading;
    expect(ctrl.getSnapshot().actionLedger).toContain("|descriptor-read-wait|succeeded|");
    expect(ctrl.getSnapshot()).toMatchObject({
      canReadDescriptor: true, canWriteDescriptor: false,
      view: { descriptorPhase: "none", descriptorValue: undefined },
    });
    await ctrl.closeSession();
  });

  it("records a failed descriptor write after retargeting without publishing its failure", async () => {
    const submitted = deferred<Capability<void>>();
    const { client } = createFakeClient();
    const ctrl = await connectedScene(client);
    await ctrl.discoverGatt();
    ctrl.setGattTarget(CHAR_NOTIFY_UUID);
    await ctrl.readDescriptor();
    await ctrl.writeDescriptor();
    client.beginWriteDescriptor = () => submitted.promise;
    const writing = ctrl.writeDescriptor();
    ctrl.setDescriptorTarget("2901");
    ctrl.setDescriptorTarget(CCCD_UUID);
    submitted.resolve({ ...cap<void>(undefined), wait: async () => { throw new Error("old write"); } });
    await writing;
    expect(ctrl.getSnapshot().actionLedger).toContain("|descriptor-write-wait|failed|old write");
    expect(parseRunStatus(ctrl.getSnapshot().runStatus)).toMatchObject({
      descriptor: "none", descriptorWrite: "none", descriptorValue: "none", failure: "none",
    });
    expect(ctrl.getSnapshot().canReadDescriptor).toBe(true);
    await ctrl.closeSession();
  });

  it("reports a lost observation separately and keeps an existing disable handle", async () => {
    const lost = deferred<void>();
    const watch = vi.fn(() => lost.promise);
    const { client } = createFakeClient({ awaitGattInvalidated: watch });
    const ctrl = await connectedScene(client);
    await ctrl.discoverGatt();
    ctrl.setGattTarget(CHAR_NOTIFY_UUID);
    await ctrl.enableNotifications();
    lost.reject(new Error("observer unavailable"));
    await settle();
    expect(watch).toHaveBeenCalledTimes(1);
    expect(ctrl.getSnapshot()).toMatchObject({
      canReadGatt: false, canEnableNotifications: false, canDisableNotifications: true,
      view: { gattPhase: "failed", gatt: undefined, notifyPhase: "unverified", link: "connected" },
    });
    expect(ctrl.getSnapshot().view.gattError).toContain("observer unavailable");
    await ctrl.disableNotifications();
    expect(ctrl.getSnapshot().view.notifyPhase).toBe("ended");
    await ctrl.closeSession();
  });

  it.each(["before", "after"])("preserves rediscovery when the old watch finishes %s the new receipt", async (when) => {
    const old = deferred<void>();
    const fresh = deferred<void>();
    const refresh = deferred<void>();
    const { client } = createFakeClient({
      awaitGattInvalidated: (_, session) => session === "7" ? old.promise : fresh.promise,
      beginGattCacheRefresh: async () => cap(refresh.promise),
    });
    const ctrl = await connectedScene(client);
    await ctrl.discoverGatt();
    const refreshing = ctrl.refreshGattCache();
    if (when === "before") old.resolve();
    await ctrl.discoverGatt();
    if (when === "after") old.resolve();
    refresh.resolve();
    await refreshing;
    expect(ctrl.getSnapshot().view.gatt?.session).toBe("8");
    expect(ctrl.getSnapshot().canReadGatt).toBe(true);
    fresh.resolve();
    await settle();
    expect(ctrl.getSnapshot().canReadGatt).toBe(false);
    await ctrl.closeSession();
  });

  it.each(["refresh", "reconnect"])("ignores a delayed discovery after %s", async (change) => {
    const { client } = createFakeClient();
    const first = await client.beginDiscoverGatt("99");
    const delayed = deferred<Awaited<ReturnType<typeof first.wait>>>();
    const begin = client.beginDiscoverGatt;
    client.beginDiscoverGatt = vi.fn(begin).mockResolvedValueOnce(cap(delayed.promise));
    const watch = vi.fn(client.awaitGattInvalidated);
    const ctrl = await connectedScene({ ...client, awaitGattInvalidated: watch });
    const discovering = ctrl.discoverGatt();
    if (change === "refresh") await ctrl.refreshGattCache();
    else {
      await ctrl.disconnect();
      await ctrl.autoConnect();
    }
    await ctrl.discoverGatt();
    delayed.resolve(await first.wait());
    await discovering;
    expect(ctrl.getSnapshot().view.gatt?.session).toBe("8");
    expect(watch).toHaveBeenCalledTimes(1);
    expect(watch).toHaveBeenCalledWith(change === "refresh" ? "99" : "100", "8", expect.any(Number));
    await ctrl.closeSession();
  });

  it("ignores old link and GATT waits across reconnect and owner replacement with reused IDs", async () => {
    const ends = [deferred<ConnectionEndedView>(), deferred<ConnectionEndedView>(), deferred<ConnectionEndedView>()];
    const waits = [deferred<void>(), deferred<void>(), deferred<void>()];
    let link = 0;
    let session = 0;
    const { client } = createFakeClient({
      connectionEnd: () => ends[link++]!.promise,
      awaitGattInvalidated: () => waits[session++]!.promise,
    });
    const ctrl = await connectedScene(client);
    await ctrl.discoverGatt();
    await ctrl.disconnect();
    await ctrl.connect();
    await ctrl.discoverGatt();
    const event = { connection: "99", reason: "unrequested", message: null } as const;
    ends[0]!.resolve(event);
    waits[0]!.resolve();
    await settle();
    expect(ctrl.getSnapshot().view).toMatchObject({ link: "connected", gatt: { session: "8" } });
    await ctrl.closeSession();
    ctrl.dispose();
    // The batch host reopens the native owner and remounts the harness with a new epoch.
    const next = await connectedScene(client);
    await next.discoverGatt();
    ends[1]!.resolve(event);
    waits[1]!.reject(new Error("old owner"));
    await settle();
    expect(ctrl.getSnapshot().state).toBe("closed");
    expect(next.getSnapshot().view).toMatchObject({ link: "connected", gatt: { session: "9" } });
    ends[2]!.resolve(event);
    await settle();
    expect(next.getSnapshot().view).toMatchObject({ link: "disconnected", gatt: undefined });
    await next.closeSession();
  });
  it("records the structured scan failure after a successful start", async () => {
    const { client } = createFakeClient();
    const lane = await client.beginScan();
    const failure: Failure = {
      domain: "operation", code: "ble.backend", message: "scanner failed",
      platform: { platform: "android", code: "3", status: 3, name: null, message: null, attCode: null },
    };
    const ctrl = new SceneHarnessController({
      ...client,
      beginScan: async () => ({
        ...lane,
        nextEvent: async () => ({ kind: "ended", session: "1", reason: "failed", failure, error: failure.message }),
      }),
    });
    await ctrl.startSession();
    await ctrl.startScan();
    await ctrl.pullScan();
    expect(ctrl.getSnapshot().view).toMatchObject({
      phase: "failed", ended: "failed", retained: false,
      error: "operation/ble.backend: scanner failed [android/3]",
    });
    expect(ctrl.getSnapshot().actionLedger).toContain("|scan-pull|failed|");
  });
  it("runs scan, GATT I/O, notifications, CCCD, link facts, inventory, adopt, and clean close", async () => {
    const fake = createFakeClient();
    const ctrl = new SceneHarnessController(fake.client);

    expect(parseRunStatus(ctrl.getSnapshot().runStatus).state).toBe("idle");

    await ctrl.startSession();
    let status = parseRunStatus(ctrl.getSnapshot().runStatus);
    expect(status.state).toBe("started");
    expect(status.page).toBe("Current run");

    ctrl.setFilterText(SERVICE_UUID);
    await ctrl.startScan();
    await ctrl.pullScan();
    expect(ctrl.getSnapshot().view.samples[0]).toContain('name="BlengPeer"');
    expect(ctrl.getSnapshot().view.samples[0]).toContain(SERVICE_UUID);
    expect(ctrl.getSnapshot().view.samples[0]).toContain(
      `service=${SERVICE_UUID}: 2 bytes [aa bb]`,
    );
    expect(ctrl.getSnapshot().view.samples[0]).toContain("company=89: 2 bytes [01 02]");
    expect(ctrl.getSnapshot().view.samples[0]).toContain("connectable=true");
    await ctrl.stopScan();

    await ctrl.connect();
    await ctrl.discoverGatt();
    ctrl.setGattTarget(CHAR_RW_UUID);
    status = parseRunStatus(ctrl.getSnapshot().runStatus);
    expect(status.gatt).toBe("ready");
    expect(status.gattMatch).toBe("one");
    expect(status.gattProps).toBe("read,write");

    await ctrl.readGatt();
    expect(ctrl.getSnapshot().view.gattResult).toBe(`${CHAR_RW_UUID}: 2 bytes [68 69]`);
    expect(parseRunStatus(ctrl.getSnapshot().runStatus).gattReadTotal).toBe("1");

    ctrl.setWriteText("01");
    await ctrl.writeGatt();
    expect(ctrl.getSnapshot().view.gattResult).toBe(
      `${CHAR_RW_UUID}: wrote 2 bytes (withResponse)`,
    );

    await ctrl.readRssi();
    expect(ctrl.getSnapshot().view.rssi).toBe(-52);

    await ctrl.queryMtu();
    expect(parseRunStatus(ctrl.getSnapshot().runStatus).mtuQueryTotal).toBe("1");
    await ctrl.requestMtu();
    await ctrl.queryMtu();
    await ctrl.queryPhy();
    expect(parseRunStatus(ctrl.getSnapshot().runStatus).phyQueryTotal).toBe("1");
    await ctrl.requestPhy();
    await ctrl.queryPhy();
    await ctrl.requestHighPriority();
    await ctrl.refreshGattCache();
    status = parseRunStatus(ctrl.getSnapshot().runStatus);
    expect(status.mtu).toBe("done");
    expect(status.mtuWrites).toBe("244/244");
    expect(status.mtuQueryTotal).toBe("2");
    expect(status.mtuRequest).toBe("done");
    expect(status.phy).toBe("done");
    expect(status.phyValue).toBe("le1m/le1m");
    expect(status.phyQueryTotal).toBe("2");
    expect(status.phyRequest).toBe("done");
    expect(status.priority).toBe("done");
    expect(status.refresh).toBe("done");
    expect(status.gatt).toBe("none");
    expect(ctrl.getSnapshot().canReadGatt).toBe(false);
    await ctrl.discoverGatt();
    expect(ctrl.getSnapshot().view.gatt?.session).toBe("8");

    await ctrl.createBond();
    expect(parseRunStatus(ctrl.getSnapshot().runStatus).bond).toBe("bonded");
    await ctrl.removeBond();
    expect(parseRunStatus(ctrl.getSnapshot().runStatus).bond).toBe("removed");

    ctrl.setGattTarget(CHAR_NOTIFY_UUID);
    await ctrl.enableNotifications();
    fake.pushNotification({
      kind: "value",
      connection: "99",
      session: "8",
      subscription: "55",
      characteristic: "11",
      value: new Uint8Array([0xde, 0xad]),
    });
    await ctrl.pullNotification();
    expect(ctrl.getSnapshot().view.notifySamples[0]).toBe("2 bytes [de ad]");

    await ctrl.readDescriptor();
    await ctrl.writeDescriptor();
    status = parseRunStatus(ctrl.getSnapshot().runStatus);
    expect(status.descriptor).toBe("done");
    expect(status.descriptorValue).toBe("0100");
    expect(status.descriptorWrite).toBe("done");
    expect(status.descriptorReadTotal).toBe("1");

    await ctrl.disableNotifications();
    expect(parseRunStatus(ctrl.getSnapshot().runStatus).notify).toBe("ended");

    await ctrl.queryDevices("connected");
    await ctrl.adoptPeripheral();
    await ctrl.adoptPlatform();
    status = parseRunStatus(ctrl.getSnapshot().runStatus);
    expect(status.devices).toBe("done");
    expect(status.devicesCount).toBe("1");
    expect(status.devicesPeer).toBe("yes");
    expect(status.adopt).toBe("done");
    expect(status.platformAdopt).toBe("done");
    expect(status.platformAdoptMatches).toBe("yes");

    await ctrl.disconnect();
    status = parseRunStatus(ctrl.getSnapshot().runStatus);
    expect(status.link).toBe("disconnected");
    expect(status.linkEnd).toBe("requested");

    await ctrl.closeSession();
    status = parseRunStatus(ctrl.getSnapshot().runStatus);
    expect(status).toMatchObject({ state: "closed", link: "disconnected", linkEnd: "requested" });
    expect(ctrl.getSnapshot().actionLedger).toContain("|close|succeeded|");
  });

  it.each(["subscribed", "ended"] as const)(
    "retires the live link on close with notifications %s and keeps run evidence",
    async (notify) => {
      const fake = createFakeClient();
      const ctrl = new SceneHarnessController(fake.client);
      await ctrl.startSession();
      await ctrl.startScan();
      await ctrl.pullScan();
      await ctrl.stopScan();
      await ctrl.connect();
      await ctrl.discoverGatt();
      ctrl.setGattTarget(CHAR_NOTIFY_UUID);
      await ctrl.enableNotifications();
      await ctrl.readGatt();
      fake.pushNotification({
        kind: "value", connection: "99", session: "7", subscription: "55",
        characteristic: "11", value: new Uint8Array([0xef]),
      });
      await ctrl.pullNotification();
      if (notify === "ended") await ctrl.disableNotifications();
      const before = ctrl.getSnapshot();
      expect(parseRunStatus(before.runStatus)).toMatchObject({ link: "connected", notify });

      await ctrl.closeSession();
      const closed = ctrl.getSnapshot();
      expect(parseRunStatus(closed.runStatus)).toMatchObject({
        state: "closed", scan: "ownerClosed", link: "none", linkEnd: "none",
        notify: notify === "ended" ? "ended" : "none", notifyMode: "notification", notifyTotal: "1",
      });
      expect(closed.view.gattResult).toBe(`${CHAR_NOTIFY_UUID}: 2 bytes [68 69]`);
      expect(closed.view.notifySamples).toEqual(["1 bytes [ef]"]);
      expect(closed.actionLedger).toContain(before.actionLedger);
      expect(closed.actionLedger).toContain("|close|succeeded|");
      expect(closed.actionLedger).not.toContain("|disconnect|");
    },
  );

  it.each([0, 1])("prevents manual restart after shutdown with %i remaining resources", async (remaining) => {
    const { client } = createFakeClient({ close: async () => ({ active_connections: remaining }) });
    const initialize = vi.spyOn(client, "initialize");
    const ctrl = new SceneHarnessController(client);
    await ctrl.startSession();
    await ctrl.closeSession();
    const closed = ctrl.getSnapshot();
    expect(closed.state).toBe(remaining ? "closedWithError" : "closed");
    expect(closed.canStartSession).toBe(false);
    const html = renderToStaticMarkup(<SceneHarnessView controller={ctrl} snap={closed} />);
    expect(html).toMatch(/data-testid="start-session"[^>]* disabled=""/);
    expect(html).toContain("Manual Start is unavailable");
    if (remaining) expect(html).toContain("Non-zero resource counts");
    await ctrl.startSession();
    expect(initialize).toHaveBeenCalledTimes(1);
    expect(ctrl.getSnapshot().actionLedger).toBe(closed.actionLedger);
    expect(ctrl.getSnapshot().state).toBe(closed.state);
  });

  it("does not treat an idle close or failed initialization as native retirement", async () => {
    const { client } = createFakeClient();
    vi.spyOn(client, "initialize").mockRejectedValueOnce(new Error("not ready"));
    const close = vi.spyOn(client, "close");
    const ctrl = new SceneHarnessController(client);
    await ctrl.closeSession();
    expect(close).not.toHaveBeenCalled();
    expect(ctrl.getSnapshot().canStartSession).toBe(true);
    await ctrl.startSession();
    expect(ctrl.getSnapshot()).toMatchObject({ state: "failed", canStartSession: true });
    await ctrl.startSession();
    expect(ctrl.getSnapshot().state).toBe("started");
    await ctrl.closeSession();
  });

  it("retires the link only once a retry confirms logical close despite cleanup failure", async () => {
    let attempts = 0;
    const fake = createFakeClient({
      close: async () => {
        if (++attempts === 1) throw new Error("close blocked");
        return { active_connections: 1 };
      },
    });
    const ctrl = new SceneHarnessController(fake.client);
    await ctrl.startSession();
    await ctrl.startScan();
    await ctrl.pullScan();
    await ctrl.connect();
    await ctrl.closeSession();
    expect(parseRunStatus(ctrl.getSnapshot().runStatus)).toMatchObject({
      state: "failed", link: "connected", linkEnd: "none",
    });
    await ctrl.closeSession();
    expect(parseRunStatus(ctrl.getSnapshot().runStatus)).toMatchObject({
      state: "closedWithError", link: "none", linkEnd: "none",
    });
    expect(ctrl.getSnapshot().actionLedger).toContain("|close|failed|close blocked");
  });

  it("reports cancelled queued read, passive disconnect, and closedWithError honestly", async () => {
    const readWait = deferred<Uint8Array>();
    const fake = createFakeClient({
      beginReadCharacteristic: async () => ({
        operation: 7,
        wait: () => readWait.promise,
        cancel: async () => {
          readWait.reject({
            domain: "operation",
            code: "bleng.cancelled",
            message: "cancelled",
          } satisfies Failure);
          return "requested" as const;
        },
      }),
      close: async () => ({ active_connections: 1 }),
    });
    const ctrl = new SceneHarnessController(fake.client);
    await ctrl.startSession();
    await ctrl.startScan();
    await ctrl.pullScan();
    await ctrl.connect();
    await ctrl.discoverGatt();
    ctrl.setGattTarget(CHAR_RW_UUID);

    const reading = ctrl.readGatt();
    await Promise.resolve();
    await Promise.resolve();
    expect(parseRunStatus(ctrl.getSnapshot().runStatus).gattRead).toBe("waiting");
    await ctrl.cancelRead();
    await reading;
    expect(parseRunStatus(ctrl.getSnapshot().runStatus).gattRead).toBe("cancelled");

    fake.endLink({ connection: "99", reason: "unrequested", message: null });
    await new Promise((resolve) => setTimeout(resolve, 0));
    const afterDrop = parseRunStatus(ctrl.getSnapshot().runStatus);
    expect(afterDrop.link).toBe("disconnected");
    expect(afterDrop.linkEnd).toBe("unrequested");

    await ctrl.closeSession();
    expect(parseRunStatus(ctrl.getSnapshot().runStatus)).toMatchObject({
      state: "closedWithError", link: "disconnected", linkEnd: "unrequested",
    });
  });

  it("renders all pinned Ids across Current run, Probe, and Evidence pages", async () => {
    const fake = createFakeClient();
    const ctrl = new SceneHarnessController(fake.client);
    await ctrl.startSession();

    const currentHtml = renderToStaticMarkup(
      <SceneHarnessView controller={ctrl} snap={ctrl.getSnapshot()} />,
    );
    expect(currentHtml).toContain(`data-testid="${Ids.workbench.runStatus}"`);
    expect(currentHtml).toContain(`data-testid="${Ids.workbench.actionLedger}"`);
    expect(currentHtml).toContain(`data-testid="${Ids.controls.startScan}"`);
    expect(currentHtml).toContain(`data-testid="${Ids.controls.gattSubscribe}"`);
    expect(currentHtml).toContain(`data-testid="${Ids.snapshot.adapterState()}"`);
    expect(currentHtml).toContain("INIT — NOT LIVE");
    expect(currentHtml).toContain("Pixel BLE");
    expect(currentHtml).not.toMatch(/<style\b|\sstyle=/i);
    expect(currentHtml).toMatch(/<button[^>]*data-testid="workbench-current"[^>]*aria-selected="true"/);
    expect(currentHtml).toMatch(/<button[^>]*data-testid="start-session"[^>]* disabled=""/);
    expect(currentHtml).toContain('aria-label="Read CCCD"');
    const pinned = [
      Ids.workbench.sessionControls, Ids.scan.primaryControls, Ids.link.controls,
      Ids.controls.gattTarget, Ids.gatt.actionStrip, Ids.command.outcome,
      Ids.notify.actionStrip, Ids.workbench.actionLedger, Ids.workbench.content,
    ].map((id) => currentHtml.indexOf(`data-testid="${id}"`));
    expect(pinned.every((position) => position !== -1)).toBe(true);
    expect(pinned).toEqual([...pinned].sort((a, b) => a - b));

    ctrl.setPage("Probe");
    const probeHtml = renderToStaticMarkup(
      <SceneHarnessView controller={ctrl} snap={ctrl.getSnapshot()} />,
    );
    expect(probeHtml).toContain(`data-testid="${Ids.probe.console}"`);
    expect(probeHtml).toContain(`data-testid="${Ids.controls.autoConnect}"`);
    expect(probeHtml).toContain(`data-testid="${Ids.controls.adoptPlatform}"`);
    expect(probeHtml).not.toContain(`data-testid="${Ids.command.console}"`);

    ctrl.setPage("Evidence");
    const evidenceHtml = renderToStaticMarkup(
      <SceneHarnessView controller={ctrl} snap={ctrl.getSnapshot()} />,
    );
    expect(evidenceHtml).toContain(`data-testid="${Ids.snapshot.adapterState("evidence-")}"`);
    expect(evidenceHtml).toContain(`data-testid="${Ids.workbench.lifecycleEvidence}"`);
    expect(evidenceHtml).toContain("1. start: succeeded");
    expect(evidenceHtml).not.toContain(`data-testid="${Ids.snapshot.adapterState()}"`);
  });

  it("allows adoptPlatform without a prior scan and matches short 2902 descriptor while clearing stale values", async () => {
    const fake = createFakeClient({
      beginDeviceQuery: async () => ({
        operation: 11,
        wait: async () => [
          { key: "7", platformId: "platform-peer-7", localName: "DK-A", connected: false, bonded: true },
        ],
        cancel: async () => "notCancellable" as const,
      }),
      beginAdoptPlatform: async () => ({
        operation: 12,
        wait: async () => ({ peripheral: "7" }),
        cancel: async () => "notCancellable" as const,
      }),
    });
    const ctrl = new SceneHarnessController(fake.client);
    await ctrl.startSession();
    // Query bonded inventory with no prior scan -> adoptPlatform must be enabled and succeed.
    await ctrl.queryDevices("bonded");
    expect(ctrl.getSnapshot().canAdoptPlatform).toBe(true);
    await ctrl.adoptPlatform();
    expect(parseRunStatus(ctrl.getSnapshot().runStatus).platformAdopt).toBe("done");

    // Short 16-bit UUID "2902" matches canonical CCCD, and changing descriptorTarget clears stale descriptorValue.
    await ctrl.connect();
    await ctrl.discoverGatt();
    ctrl.setGattTarget(CHAR_NOTIFY_UUID);
    ctrl.setDescriptorTarget("2902");
    await ctrl.readDescriptor();
    expect(ctrl.getSnapshot().view.descriptorPhase).toBe("done");
    expect(ctrl.getSnapshot().view.descriptorValue).toBeDefined();
    ctrl.setDescriptorTarget("2901");
    expect(ctrl.getSnapshot().view.descriptorValue).toBeUndefined();

    // Switching gattTarget also clears stale descriptorValue and rejects non-SIG prefix collisions.
    ctrl.setDescriptorTarget("00002902");
    await ctrl.readDescriptor();
    expect(ctrl.getSnapshot().view.descriptorValue).toBeDefined();
    ctrl.setGattTarget("11111111-2222-3333-4444-555555555555");
    expect(ctrl.getSnapshot().view.descriptorValue).toBeUndefined();
    const { isCccdDescriptorTarget, matchesDescriptorUuid } = await import(
      "../../../scene-contract/gattProjection"
    );
    expect(
      isCccdDescriptorTarget("00002902-1234-5678-9abc-def012345678", "00002902-0000-1000-8000-00805f9b34fb"),
    ).toBe(false);
    expect(
      matchesDescriptorUuid("00002902-0000-1000-8000-00805f9b34fb", "0000290", ""),
    ).toBe(false);
    expect(
      matchesDescriptorUuid("00002902-0000-1000-8000-00805f9b34fb", "", ""),
    ).toBe(false);
    expect(
      matchesDescriptorUuid("00002902-0000-1000-8000-00805f9b34fb", "00002902", ""),
    ).toBe(true);
  });

  it("guards concurrent startScan submissions and detaches orphaned scans after closeSession", async () => {
    const scanGate = deferred<ScanLane>();
    let beginScanCalls = 0;
    const detachMock = vi.fn(async () => {});
    const fake = createFakeClient({
      beginScan: async () => {
        beginScanCalls += 1;
        return scanGate.promise;
      },
    });
    const ctrl = new SceneHarnessController(fake.client);
    await ctrl.startSession();

    const first = ctrl.startScan();
    expect(ctrl.getSnapshot().canStartScan).toBe(false);
    // A second overlapping call must be ignored while beginScan is in flight.
    await ctrl.startScan();
    expect(beginScanCalls).toBe(1);

    // Closing the session while beginScan is in flight must detach the resolved scan
    // and never resurrect a ScanRun on the closed owner.
    await ctrl.closeSession();
    scanGate.resolve({
      operation: 1,
      isScanning: false,
      waitUntilStarted: async () => ({ session: "1" }),
      cancelStart: async () => "notInFlight",
      nextEvent: async () => ({
        kind: "ended",
        session: "1",
        reason: "requested",
        error: null,
      }),
      nextEvents: async () => [
        { kind: "ended", session: "1", reason: "requested", error: null },
      ],
      events: async function* () {},
      beginStop: async () => ({
        operation: 1,
        wait: async () => {},
        cancel: async () => "notInFlight",
      }),
      detach: detachMock,
    });
    await first;
    expect(detachMock).toHaveBeenCalledTimes(1);
    expect(parseRunStatus(ctrl.getSnapshot().runStatus).state).toBe("closed");
  });

  it("re-enables canStartScan and notifies listeners after beginScan fails", async () => {
    const fake = createFakeClient({
      beginScan: async () => {
        throw {
          domain: "operation",
          code: "adapter.powered_off",
          message: "radio powered off",
        } satisfies Failure;
      },
    });
    const ctrl = new SceneHarnessController(fake.client);
    await ctrl.startSession();
    const notifications: boolean[] = [];
    ctrl.subscribe(() => {
      notifications.push(ctrl.getSnapshot().canStartScan);
    });

    await ctrl.startScan();
    expect(ctrl.getSnapshot().canStartScan).toBe(true);
    expect(notifications[notifications.length - 1]).toBe(true);
    expect(ctrl.getSnapshot().view.phase).toBe("failed");
  });

  it("closes a late initialize after dispose and fences post-begin cancellation", async () => {
    const initGate = deferred<{
      adapter: {
        state: "poweredOn";
        scanAuthorization: "authorized";
        connectionAuthorization: "authorized";
        name: string;
      };
    }>();
    const closeSpy = vi.fn(async () => ({}));
    const fake = createFakeClient({
      initialize: () => initGate.promise as never,
      close: closeSpy,
    });
    const ctrl = new SceneHarnessController(fake.client);
    const starting = ctrl.startSession();
    ctrl.dispose();
    initGate.resolve({
      adapter: {
        state: "poweredOn",
        scanAuthorization: "authorized",
        connectionAuthorization: "authorized",
        name: "Fake",
      },
    });
    await starting;
    expect(closeSpy).toHaveBeenCalledTimes(1);
    expect(ctrl.getSnapshot().state).toBe("starting");

    // Also verify `canCancelGattRead` gates on actual queued reads, not stale view state.
    const fake2 = createFakeClient();
    const ctrl2 = await connectedScene(fake2.client);
    await ctrl2.discoverGatt();
    ctrl2.setGattTarget(CHAR_RW_UUID);
    expect(ctrl2.getSnapshot().canCancelGattRead).toBe(false);
    await ctrl2.closeSession();
  });

  it("supports StrictMode dispose+mount, pre-scan adoptPeripheral, live-link rescan guard, and non-CCCD empty-write guard", async () => {
    const fake = createFakeClient();
    const ctrl = new SceneHarnessController(fake.client);
    let emits = 0;
    const unsub = ctrl.subscribe(() => {
      emits += 1;
    });
    // StrictMode unmount + remount must keep active subscribers alive.
    ctrl.dispose();
    ctrl.mount();
    await ctrl.startSession();
    expect(emits).toBeGreaterThan(0);

    // Pre-scan inventory + adoptPeripheral must allow connecting without a prior scan.
    await ctrl.queryDevices("bonded");
    await ctrl.adoptPeripheral();
    expect(ctrl.getSnapshot().canConnect).toBe(true);
    await ctrl.connect();
    expect(ctrl.getSnapshot().view.link).toBe("connected");

    // Re-scanning while a live link exists must be blocked.
    expect(ctrl.getSnapshot().canStartScan).toBe(false);

    // Non-CCCD descriptor target with empty writeText must disable descriptor write instead of
    // echoing stale CCCD bytes.
    await ctrl.discoverGatt();
    ctrl.setGattTarget(CHAR_NOTIFY_UUID);
    await ctrl.readDescriptor();
    expect(ctrl.getSnapshot().view.descriptorValue).toBe("0100");
    ctrl.setDescriptorTarget("00002901-0000-1000-8000-00805f9b34fb");
    ctrl.setWriteText("");
    expect(ctrl.getSnapshot().canWriteDescriptor).toBe(false);

    unsub();
    await ctrl.closeSession();
  });

  it("preserves running phase on transient scan-pull timeout and clears stale scan/notify errors on next event", async () => {
    const fake = createFakeClient();
    const baseScan = await fake.client.beginScan();
    const ad = await baseScan.nextEvent(5000);
    let scanCalls = 0;
    const baseSub = await fake.client.beginSubscription(
      { connection: "99", session: "7", characteristic: "200" },
      "platformDefault",
    );
    const firstVal = {
      kind: "value" as const,
      connection: "99",
      session: "7",
      characteristic: "200",
      subscription: "55",
      value: new Uint8Array([0x42]),
    };
    let subCalls = 0;
    const ctrl = new SceneHarnessController({
      ...fake.client,
      beginScan: async () => ({
        ...baseScan,
        nextEvent: async () => {
          scanCalls += 1;
          if (scanCalls === 1) {
            throw { domain: "observation", code: "bleng.timeout", message: "idle" } as Failure;
          }
          return ad;
        },
      }),
      beginSubscription: async () => ({
        ...baseSub,
        nextEvent: async () => {
          subCalls += 1;
          if (subCalls === 1) {
            throw { domain: "observation", code: "bleng.timeout", message: "idle" } as Failure;
          }
          return firstVal;
        },
      }),
    });

    await ctrl.startSession();
    await ctrl.startScan();
    expect(ctrl.getSnapshot().view.phase).toBe("running");
    await ctrl.pullScan();
    expect(ctrl.getSnapshot().view.phase).toBe("running");
    expect(ctrl.getSnapshot().view.error).toContain("observation/bleng.timeout");
    await ctrl.pullScan();
    expect(ctrl.getSnapshot().view.phase).toBe("running");
    expect(ctrl.getSnapshot().view.error).toBeUndefined();

    await ctrl.connect();
    await ctrl.discoverGatt();
    await ctrl.enableNotifications(CHAR_NOTIFY_UUID);
    await ctrl.pullNotification();
    expect(ctrl.getSnapshot().view.notifyPhase).toBe("subscribed");
    expect(ctrl.getSnapshot().view.notifyError).toContain("observation/bleng.timeout");
    await ctrl.pullNotification();
    expect(ctrl.getSnapshot().view.notifyPhase).toBe("subscribed");
    expect(ctrl.getSnapshot().view.notifyError).toBeUndefined();

    // Overlapping read + failed cancelRead: subsequent read completion clears stale gattError.
    const readGate = deferred<Uint8Array>();
    const fake2 = createFakeClient({
      beginReadCharacteristic: async () => ({
        operation: 77,
        wait: () => readGate.promise,
        cancel: async () => {
          throw { domain: "operation", code: "ble.backend", message: "cancel refused" } as Failure;
        },
      }),
    });
    const ctrl2 = await connectedScene(fake2.client);
    await ctrl2.discoverGatt();
    ctrl2.setGattTarget(CHAR_RW_UUID);
    const pendingRead = ctrl2.readGatt();
    await settle();
    await ctrl2.cancelRead();
    expect(ctrl2.getSnapshot().view.gattError).toContain("cancel refused");
    readGate.resolve(new Uint8Array([0xab]));
    await pendingRead;
    expect(ctrl2.getSnapshot().view.gattRead).toBe("done");
    expect(ctrl2.getSnapshot().view.gattError).toBeUndefined();
    await ctrl2.closeSession();

    // Late waitUntilStarted resolution after a failed stopScan must preserve error & failed phase,
    // and late waitUntilStarted rejection during stopPending must not clobber stopPending.
    const fake3 = createFakeClient();
    const baseScan3 = await fake3.client.beginScan({});
    type StartedView = Awaited<ReturnType<typeof baseScan3.waitUntilStarted>>;
    const startGate1 = deferred<StartedView>();
    const ctrl3 = new SceneHarnessController({
      ...fake3.client,
      beginScan: async () => ({
        ...baseScan3,
        waitUntilStarted: () => startGate1.promise,
        beginStop: async () => ({
          operation: 88,
          wait: async () => {
            throw { domain: "operation", code: "ble.backend", message: "stop rejected" } as Failure;
          },
          cancel: async () => "requested" as const,
        }),
      }),
    });
    await ctrl3.startSession();
    const pendingStart1 = ctrl3.startScan();
    await settle();
    await ctrl3.stopScan();
    expect(ctrl3.getSnapshot().view.phase).toBe("failed");
    expect(ctrl3.getSnapshot().view.error).toContain("stop rejected");
    startGate1.resolve(await baseScan3.waitUntilStarted());
    await pendingStart1;
    expect(ctrl3.getSnapshot().view.phase).toBe("failed");
    expect(ctrl3.getSnapshot().view.error).toContain("stop rejected");
    await ctrl3.closeSession();

    const startGate2 = deferred<StartedView>();
    const beginStopGate = deferred<Awaited<ReturnType<typeof baseScan3.beginStop>>>();
    const ctrl4 = new SceneHarnessController({
      ...fake3.client,
      beginScan: async () => ({
        ...baseScan3,
        waitUntilStarted: () => startGate2.promise,
        beginStop: () => beginStopGate.promise,
      }),
    });
    await ctrl4.startSession();
    const pendingStart2 = ctrl4.startScan();
    await settle();
    const pendingStop2 = ctrl4.stopScan();
    await settle();
    expect(ctrl4.getSnapshot().view.phase).toBe("stopPending");
    startGate2.reject({ domain: "operation", code: "ble.backend", message: "late start fail" } as Failure);
    await pendingStart2;
    expect(ctrl4.getSnapshot().view.phase).toBe("stopPending");
    beginStopGate.resolve({
      operation: 89,
      wait: async () => {},
      cancel: async () => "requested" as const,
    });
    await pendingStop2;
    expect(ctrl4.getSnapshot().view.phase).toBe("stopped");
    await ctrl4.closeSession();

    // Clean GATT invalidation retires an active subscription to `ended` and clears stale notifyError.
    const invalidatedGate = deferred<void>();
    const fake5 = createFakeClient({
      awaitGattInvalidated: () => invalidatedGate.promise,
    });
    const baseSub5 = await fake5.client.beginSubscription(
      { connection: "99", session: "7", characteristic: "200" },
      "platformDefault",
    );
    const ctrl5 = await connectedScene({
      ...fake5.client,
      beginSubscription: async () => ({
        ...baseSub5,
        nextEvent: async () => {
          throw { domain: "observation", code: "bleng.timeout", message: "pull idle" } as Failure;
        },
      }),
    });
    await ctrl5.discoverGatt();
    await ctrl5.enableNotifications(CHAR_NOTIFY_UUID);
    await ctrl5.pullNotification();
    expect(ctrl5.getSnapshot().view.notifyError).toContain("pull idle");
    invalidatedGate.resolve();
    await settle();
    expect(ctrl5.getSnapshot().view.notifyPhase).toBe("ended");
    expect(ctrl5.getSnapshot().view.notifyError).toBeUndefined();
    await ctrl5.closeSession();

    // 1. startScan in-flight IPC blocks concurrent inventory/adopt controls and never clobbers a link.
    const beginScanGate = deferred<typeof baseScan3>();
    const fake6 = createFakeClient({
      beginScan: () => beginScanGate.promise,
    });
    const ctrl6 = new SceneHarnessController(fake6.client);
    await ctrl6.startSession();
    await ctrl6.queryDevices("bonded");
    expect(ctrl6.getSnapshot().canAdopt).toBe(true);
    const pendingScanStart = ctrl6.startScan();
    await settle();
    expect(ctrl6.getSnapshot().canAdopt).toBe(false);
    expect(ctrl6.getSnapshot().canAdoptPlatform).toBe(false);
    expect(ctrl6.getSnapshot().canQueryInventory).toBe(false);
    beginScanGate.resolve(baseScan3);
    await pendingScanStart;
    await ctrl6.closeSession();

    // 2. Disconnect during in-flight beginSubscription settles notifyPhase to `ended` (not stranded `enabling`).
    const beginSubGate = deferred<typeof baseSub5>();
    const connEndGate = deferred<ConnectionEndedView>();
    const fake7 = createFakeClient({
      beginSubscription: () => beginSubGate.promise,
      connectionEnd: () => connEndGate.promise,
    });
    const ctrl7 = await connectedScene(fake7.client);
    await ctrl7.discoverGatt();
    const pendingEnable = ctrl7.enableNotifications(CHAR_NOTIFY_UUID);
    await settle();
    expect(ctrl7.getSnapshot().view.notifyPhase).toBe("enabling");
    connEndGate.resolve({ connection: "99", reason: "unrequested", message: null });
    await settle();
    expect(ctrl7.getSnapshot().view.link).toBe("disconnected");
    expect(ctrl7.getSnapshot().view.notifyPhase).toBe("ended");
    beginSubGate.resolve(baseSub5);
    await pendingEnable;
    expect(ctrl7.getSnapshot().view.notifyPhase).toBe("ended");
    await ctrl7.closeSession();

    // 3. pullScan ended resolving after stopScan already settled `stopped` preserves `stopped`.
    const pullGate8 = deferred<Awaited<ReturnType<typeof baseScan3.nextEvent>>>();
    const fake8 = createFakeClient();
    const baseScan8 = await fake8.client.beginScan({});
    const ctrl8 = new SceneHarnessController({
      ...fake8.client,
      beginScan: async () => ({
        ...baseScan8,
        nextEvent: () => pullGate8.promise,
      }),
    });
    await ctrl8.startSession();
    await ctrl8.startScan();
    const pendingPull8 = ctrl8.pullScan();
    await settle();
    await ctrl8.stopScan();
    expect(ctrl8.getSnapshot().view.phase).toBe("stopped");
    pullGate8.resolve({
      kind: "ended",
      session: "1",
      error: "late end",
      reason: "failed",
      failure: { domain: "operation", code: "ble.backend", message: "late end" },
    });
    await pendingPull8;
    expect(ctrl8.getSnapshot().view.phase).toBe("stopped");
    expect(ctrl8.getSnapshot().view.error).toBeUndefined();
    await ctrl8.closeSession();

    // 4. Late waitUntilStarted resolution after beginStop rejects before assigning run.stop keeps failed.
    const startGate9 = deferred<StartedView>();
    const ctrl9 = new SceneHarnessController({
      ...fake8.client,
      beginScan: async () => ({
        ...baseScan8,
        waitUntilStarted: () => startGate9.promise,
        beginStop: async () => {
          throw { domain: "operation", code: "ble.backend", message: "beginStop refused" } as Failure;
        },
      }),
    });
    await ctrl9.startSession();
    const pendingStart9 = ctrl9.startScan();
    await settle();
    await ctrl9.stopScan();
    expect(ctrl9.getSnapshot().view.phase).toBe("failed");
    expect(ctrl9.getSnapshot().view.error).toContain("beginStop refused");
    startGate9.resolve(await baseScan8.waitUntilStarted());
    await pendingStart9;
    expect(ctrl9.getSnapshot().view.phase).toBe("failed");
    expect(ctrl9.getSnapshot().view.error).toContain("beginStop refused");
    await ctrl9.closeSession();

    // 5. GATT observation loss clears link.reads (canCancelGattRead === false), and a stale
    //    rejected cancelRead from an invalidated GATT session must not overwrite gattError.
    const invGate10 = deferred<void>();
    const readGate10 = deferred<Uint8Array>();
    const cancelReadGate10 = deferred<"requested">();
    const fake10 = createFakeClient({
      awaitGattInvalidated: () => invGate10.promise,
      beginReadCharacteristic: async () => ({
        operation: 101,
        wait: () => readGate10.promise,
        cancel: () => cancelReadGate10.promise,
      }),
    });
    const ctrl10 = await connectedScene(fake10.client);
    await ctrl10.discoverGatt();
    ctrl10.setGattTarget(CHAR_RW_UUID);
    const pendingRead10 = ctrl10.readGatt();
    await settle();
    const pendingCancelRead10 = ctrl10.cancelRead();
    await settle();
    expect(ctrl10.getSnapshot().canCancelGattRead).toBe(false);
    invGate10.reject({ domain: "observation", code: "ble.backend", message: "observer failed" } as Failure);
    await settle();
    expect(ctrl10.getSnapshot().view.gattPhase).toBe("failed");
    expect(ctrl10.getSnapshot().view.gattRead).toBe("none");
    expect(ctrl10.getSnapshot().runStatus).toContain("gattReads=0");
    expect(ctrl10.getSnapshot().canCancelGattRead).toBe(false);
    cancelReadGate10.reject({ domain: "operation", code: "ble.backend", message: "stale cancelRead err" } as Failure);
    await pendingCancelRead10;
    expect(ctrl10.getSnapshot().view.gattError).toContain("observer failed");
    expect(ctrl10.getSnapshot().view.gattError).not.toContain("stale cancelRead err");
    readGate10.reject({ domain: "operation", code: "bleng.cancelled", message: "cancelled" } as Failure);
    await pendingRead10;
    await ctrl10.closeSession();

    // 6. Late rejected cancelConnect after connect succeeded must not clobber live link error.
    const connectGate11 = deferred<{ connection: string }>();
    const cancelConnectGate11 = deferred<"requested">();
    const fake11 = createFakeClient({
      beginConnect: async () => ({
        operation: 111,
        wait: () => connectGate11.promise,
        cancel: () => cancelConnectGate11.promise,
      }),
    });
    const ctrl11 = new SceneHarnessController(fake11.client);
    await ctrl11.startSession();
    await ctrl11.startScan();
    await ctrl11.pullScan();
    await ctrl11.stopScan();
    const pendingConnect11 = ctrl11.connect();
    await settle();
    const pendingCancelConn11 = ctrl11.cancelConnect();
    await settle();
    connectGate11.resolve({ connection: "99" });
    await pendingConnect11;
    expect(ctrl11.getSnapshot().view.link).toBe("connected");
    cancelConnectGate11.reject({ domain: "operation", code: "ble.backend", message: "stale cancelConnect" } as Failure);
    await pendingCancelConn11;
    expect(ctrl11.getSnapshot().view.link).toBe("connected");
    expect(ctrl11.getSnapshot().view.error).toBeUndefined();
    await ctrl11.closeSession();

    // 7. Racing cancelRead rejection after read already settled on the SAME GATT session must not
    //    poison gattError; closing session while a read is waiting withdraws gattRead to `none`.
    const readGate12 = deferred<Uint8Array>();
    const cancelReadGate12 = deferred<"requested">();
    const fake12 = createFakeClient({
      beginReadCharacteristic: async () => ({
        operation: 121,
        wait: () => readGate12.promise,
        cancel: () => cancelReadGate12.promise,
      }),
    });
    const ctrl12 = await connectedScene(fake12.client);
    await ctrl12.discoverGatt();
    ctrl12.setGattTarget(CHAR_RW_UUID);
    const pendingRead12 = ctrl12.readGatt();
    await settle();
    const pendingCancelRead12 = ctrl12.cancelRead();
    await settle();
    readGate12.resolve(new Uint8Array([0x55]));
    await pendingRead12;
    expect(ctrl12.getSnapshot().view.gattRead).toBe("done");
    cancelReadGate12.reject({ domain: "input", code: "unknown_operation", message: "already finished" } as Failure);
    await pendingCancelRead12;
    expect(ctrl12.getSnapshot().view.gattError).toBeUndefined();

    // Closing while another read is waiting withdraws gattRead from `waiting` to `none`.
    const hangingRead = deferred<Uint8Array>();
    const fake13 = createFakeClient({
      beginReadCharacteristic: async () => ({
        operation: 131,
        wait: () => hangingRead.promise,
        cancel: async () => "requested" as const,
      }),
    });
    const ctrl13 = await connectedScene(fake13.client);
    await ctrl13.discoverGatt();
    ctrl13.setGattTarget(CHAR_RW_UUID);
    const pendingRead13 = ctrl13.readGatt();
    await settle();
    expect(ctrl13.getSnapshot().view.gattRead).toBe("waiting");
    await ctrl13.closeSession();
    expect(ctrl13.getSnapshot().view.gattRead).toBe("none");
    hangingRead.reject({ domain: "operation", code: "bleng.closed", message: "closed" } as Failure);
    await pendingRead13;

    // 8. ownerClosed withdraws owner-scoped pending probes even when runRef is undefined,
    //    and settleEnd withdraws in-flight link-scoped phases (e.g. refreshPhase = "pending").
    const queryGate14 = deferred<import("@blengine/bleng-core").DeviceRecord[]>();
    const fake14 = createFakeClient({
      beginDeviceQuery: async () => ({
        operation: 141,
        wait: () => queryGate14.promise,
        cancel: async () => "requested" as const,
      }),
    });
    const ctrl14 = new SceneHarnessController(fake14.client);
    await ctrl14.startSession();
    const pendingQuery14 = ctrl14.queryDevices("bonded");
    await settle();
    expect(ctrl14.getSnapshot().view.deviceQueryPhase).toBe("pending");
    await ctrl14.closeSession();
    expect(ctrl14.getSnapshot().view.deviceQueryPhase).toBe("none");
    queryGate14.reject({ domain: "operation", code: "bleng.closed", message: "closed" } as Failure);
    await pendingQuery14;

    const refreshGate15 = deferred<void>();
    const endGate15 = deferred<ConnectionEndedView>();
    const fake15 = createFakeClient({
      beginGattCacheRefresh: async () => ({
        operation: 151,
        wait: () => refreshGate15.promise,
        cancel: async () => "requested" as const,
      }),
      connectionEnd: () => endGate15.promise,
    });
    const ctrl15 = await connectedScene(fake15.client);
    const pendingRefresh15 = ctrl15.refreshGattCache();
    await settle();
    expect(ctrl15.getSnapshot().view.refreshPhase).toBe("pending");
    endGate15.resolve({ connection: "99", reason: "unrequested", message: null });
    await settle();
    expect(ctrl15.getSnapshot().view.link).toBe("disconnected");
    expect(ctrl15.getSnapshot().view.refreshPhase).toBe("none");
    refreshGate15.reject({ domain: "operation", code: "ble.disconnected", message: "lost" } as Failure);
    await pendingRefresh15;
    await ctrl15.closeSession();

    await ctrl12.closeSession();
    await ctrl.closeSession();
  });
});
