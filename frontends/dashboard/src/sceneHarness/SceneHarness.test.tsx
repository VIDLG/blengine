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
} from "@blengine/tauri-bleng";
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
          descriptors: [{ id: "100", uuid: CCCD_UUID }],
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
    await ctrl.startSession();
    await ctrl.startScan();
    await ctrl.pullScan();
    await ctrl.connect();
    await ctrl.discoverGatt();
    ends[1]!.resolve(event);
    waits[1]!.reject(new Error("old owner"));
    await settle();
    expect(ctrl.getSnapshot().view).toMatchObject({ link: "connected", gatt: { session: "9" } });
    ends[2]!.resolve(event);
    await settle();
    expect(ctrl.getSnapshot().view).toMatchObject({ link: "disconnected", gatt: undefined });
    await ctrl.closeSession();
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

    ctrl.setPage("Probe");
    const probeHtml = renderToStaticMarkup(
      <SceneHarnessView controller={ctrl} snap={ctrl.getSnapshot()} />,
    );
    expect(probeHtml).toContain(`data-testid="${Ids.probe.console}"`);
    expect(probeHtml).toContain(`data-testid="${Ids.controls.autoConnect}"`);
    expect(probeHtml).toContain(`data-testid="${Ids.controls.adoptPlatform}"`);

    ctrl.setPage("Evidence");
    const evidenceHtml = renderToStaticMarkup(
      <SceneHarnessView controller={ctrl} snap={ctrl.getSnapshot()} />,
    );
    expect(evidenceHtml).toContain(`data-testid="${Ids.snapshot.adapterState("evidence-")}"`);
    expect(evidenceHtml).toContain(`data-testid="${Ids.workbench.lifecycleEvidence}"`);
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
});
