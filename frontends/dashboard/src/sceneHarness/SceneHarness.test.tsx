import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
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
    beginDiscoverGatt: async () => cap({ session: "7", services }),
    beginReadCharacteristic: async () => cap(new TextEncoder().encode("hi")),
    beginWriteCharacteristic: async () => cap(undefined),
    beginReadDescriptor: async () => cap(new Uint8Array([0x01, 0x00])),
    beginWriteDescriptor: async () => cap(undefined),
    beginReadRssi: async () => cap(-52),
    beginQueryMtu: async () =>
      cap({ mtu: 247, maximumWriteWithResponse: 244, maximumWriteWithoutResponse: 244 }),
    beginRequestMtu: async () =>
      cap({ mtu: 247, maximumWriteWithResponse: 244, maximumWriteWithoutResponse: 244 }),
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

describe("Tauri RN-aligned SceneHarness", () => {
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
    await ctrl.requestHighPriority();
    await ctrl.refreshGattCache();
    status = parseRunStatus(ctrl.getSnapshot().runStatus);
    expect(status.mtu).toBe("done");
    expect(status.mtuWrites).toBe("244/244");
    expect(status.mtuQueryTotal).toBe("2");
    expect(status.mtuRequest).toBe("done");
    expect(status.priority).toBe("done");
    expect(status.refresh).toBe("done");

    await ctrl.createBond();
    expect(parseRunStatus(ctrl.getSnapshot().runStatus).bond).toBe("bonded");
    await ctrl.removeBond();
    expect(parseRunStatus(ctrl.getSnapshot().runStatus).bond).toBe("removed");

    ctrl.setGattTarget(CHAR_NOTIFY_UUID);
    await ctrl.enableNotifications();
    fake.pushNotification({
      kind: "value",
      connection: "99",
      session: "7",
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
    expect(status.state).toBe("closed");
    expect(ctrl.getSnapshot().actionLedger).toContain("|close|succeeded|");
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
    expect(parseRunStatus(ctrl.getSnapshot().runStatus).state).toBe("closedWithError");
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
});
