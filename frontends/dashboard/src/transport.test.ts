import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ClientRequest, ServerFrame } from "@/protocol";

import { defaultTransport, isTauri, webSocketTransport } from "./transport";

/**
 * The Tauri half of the sample's transport contract.
 *
 * The plugin's own surface is typed (`@blengine/tauri-bleng`); `src/tauri.ts` is the sample-level
 * adapter that folds typed answers back into this dashboard's frames. These tests drive it
 * through a stubbed `window.__TAURI_INTERNALS__`, so the real `@tauri-apps/api` code path runs
 * (command name composition, argument shape, channel plumbing) without a webview.
 */

let invoke: ReturnType<typeof vi.fn>;
/**
 * The callbacks `@tauri-apps/api` registered through `transformCallback`, by id.
 *
 * Tauri delivers an event by calling one of these with `{ event, id, payload }`; driving them is
 * how a test emits a plugin topic without a Rust side.
 */
const callbacks = new Map<number, (event: unknown) => void>();
/** The queued answers for `scan_next`, so a test decides what the lane delivers. */
const pulls: unknown[] = [];

const startView = {
  platform: "test",
  contractVersion: 1,
  adapter: {
    state: "poweredOn",
    scanAuthorization: "authorized",
    connectionAuthorization: "authorized",
    name: "FakeAdapter",
  },
  adapterVersion: 1,
  scan: { state: "idle" },
  connections: [],
  subscriptions: [],
} as const;

beforeEach(() => {
  callbacks.clear();
  pulls.length = 0;
  invoke = vi.fn(async (command: string, args?: Record<string, unknown>) => {
    if (command === "plugin:event|listen") {
      return 1;
    }
    if (command === "plugin:event|unlisten") {
      return null;
    }
    if (command.startsWith("plugin:bleng|")) {
      const name = command.slice("plugin:bleng|".length);
      switch (name) {
        case "initialize":
        case "status":
          return startView;
        case "adapter_next":
          // A quiet radio: the watcher stays parked until the test overrides this.
          return new Promise(() => {});
        case "begin_connect":
          return { operation: 7 };
        case "wait_connect":
          return { connection: "1" };
        case "begin_discover_gatt":
          return { operation: 3 };
        case "begin_scan":
          return { operation: 4 };
        case "begin_read_characteristic":
          return { operation: 8 };
        case "wait_scan_started":
          return { session: "5" };
        case "wait_operation":
          // One discovery's topology is the only projected answer these tests consume.
          return { session: "3", services: [] };
        case "adopt_peripheral":
          return { peripheral: args?.key };
        case "connection_end":
          // A live link: the end watcher stays parked until the test overrides this.
          return new Promise(() => {});
        case "scan_next":
          // One advertisement, then the terminal: the page pumps until it sees the end.
          return pulls.shift() ?? { kind: "ended", session: "5", reason: "requested", error: null };
        default:
          return null;
      }
    }
    return null;
  });
  vi.stubGlobal("window", {
    __TAURI_INTERNALS__: {
      invoke,
      transformCallback: vi.fn((callback: (event: unknown) => void) => {
        const id = callbacks.size + 1;
        callbacks.set(id, callback);
        return id;
      }),
    },
    __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: vi.fn() },
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

function transport() {
  const frames: ServerFrame[] = [];
  const opened = vi.fn();
  const channel = defaultTransport("unused-in-tauri", {
    onOpen: opened,
    onFrame: (frame) => frames.push(frame),
    onClose: vi.fn(),
  });
  return { channel, frames, opened };
}

/** The arguments of one plugin command call (the `invoke` options slot is irrelevant here). */
function argsOf(command: string): unknown {
  return invoke.mock.calls.find(([name]) => name === `plugin:bleng|${command}`)?.[1];
}

async function send(request: ClientRequest) {
  const { channel, frames, opened } = transport();
  await vi.waitFor(() => expect(opened).toHaveBeenCalledTimes(1));
  channel.send(request);
  return { channel, frames };
}

describe("the typed Tauri surface", () => {
  it("calls the plugin's commands, not a protocol tunnel", async () => {
    const { channel, frames } = await send({ type: "hello", protocolVersion: 10, clientId: null });

    await vi.waitFor(() => expect(frames).toHaveLength(1));
    // The plugin command carries its arguments; there is no request frame anywhere.
    expect(argsOf("initialize")).toEqual({});
    expect(frames[0]).toMatchObject({
      type: "hello",
      platform: "test",
      adapter: { state: "poweredOn", name: "FakeAdapter" },
      scan: { state: "idle" },
    });
    channel.close();
  });

  it("pumps the scan lane and stops pumping at its terminal", async () => {
    pulls.push(
      { kind: "advertisement", peripheral: "1", rssi: -50, name: "FakePeripheral", services: ["fff0"] },
      { kind: "ended", session: "5", reason: "requested", error: null },
    );
    const { channel, frames } = await send({
      type: "scanStart",
      millis: 5_000,
      filters: {
        serviceUuids: [],
        namePrefix: null,
        exactName: null,
        minRssi: null,
        companyId: null,
        manufacturerData: null,
        android: null,
        allowDuplicates: false,
      },
    });

    await vi.waitFor(() => expect(frames.some((f) => f.type === "scanDone")).toBe(true));
    expect(frames[0]).toEqual({ type: "scanStarted", session: "5" });
    expect(frames).toContainEqual({
      type: "event",
      peripheral: "1",
      rssi: -50,
      name: "FakePeripheral",
      services: ["fff0"],
      manufacturerData: [],
      serviceData: [],
      connectable: null,
    });
    // The lane is a cursor: the page asks again only because the last answer was an item, and
    // it stops on the terminal instead of polling a dead lane forever.
    const asked = invoke.mock.calls.filter(([name]) => name === "plugin:bleng|scan_next");
    expect(asked).toHaveLength(2);
    channel.close();
  });

  it("recovers an end that happened before this page listened", async () => {
    invoke.mockImplementation(async (command: string) => {
      if (command === "plugin:event|listen") return 1;
      if (command === "plugin:event|unlisten") return null;
      if (command === "plugin:bleng|initialize" || command === "plugin:bleng|status") {
        return { ...startView, connections: [{ connection: "9" }] };
      }
      if (command === "plugin:bleng|adapter_next") {
        return new Promise(() => {});
      }
      if (command === "plugin:bleng|connection_end") {
        return { connection: "9", reason: "unrequested", message: null };
      }
      return null;
    });
    const { channel, frames } = await send({ type: "hello", protocolVersion: 10, clientId: null });

    // The retained end is read per restored link; a live link parks the watcher instead.
    await vi.waitFor(() =>
      expect(argsOf("connection_end")).toEqual({ connection: "9", timeoutMs: 30000 }),
    );
    await vi.waitFor(() => expect(frames.some((f) => f.type === "connectionEnded")).toBe(true));
    channel.close();
  });

  it("takes `connected` from the connect receipt and the end from its own pull", async () => {
    const { channel, frames } = await send({ type: "connect", peripheral: "1", autoConnect: false });

    await vi.waitFor(() =>
      expect(argsOf("wait_connect")).toEqual({ operation: 7, timeoutMs: undefined }),
    );
    // The receipt names the link; the page announces it before an end can be observed, because
    // the end arrives on its own retained pull rather than a separate carrier.
    await vi.waitFor(() => expect(frames.some((f) => f.type === "connected")).toBe(true));
    expect(argsOf("begin_connect")).toEqual({ peripheral: "1" });
    expect(frames.some((f) => f.type === "connectionEnded")).toBe(false);
    channel.close();
  });

  it("forwards optional timeoutMs on connect and createBond", async () => {
    invoke.mockImplementation(async (command: string) => {
      if (command === "plugin:event|listen") return 1;
      if (command === "plugin:event|unlisten") return null;
      if (command === "plugin:bleng|initialize" || command === "plugin:bleng|status") {
        return startView;
      }
      if (command === "plugin:bleng|adapter_next" || command === "plugin:bleng|connection_end") {
        return new Promise(() => {});
      }
      if (command === "plugin:bleng|begin_connect") return { operation: 7 };
      if (command === "plugin:bleng|wait_connect") return { connection: "1" };
      if (command === "plugin:bleng|begin_bond") return { operation: 12 };
      if (command === "plugin:bleng|wait_operation") return { state: "bonded" };
      return null;
    });
    const { channel, frames } = await send({
      type: "connect",
      peripheral: "1",
      autoConnect: false,
      timeoutMs: 45_000,
    });
    await vi.waitFor(() =>
      expect(argsOf("wait_connect")).toEqual({ operation: 7, timeoutMs: 45_000 }),
    );
    channel.send({ type: "createBond", connection: "1", pin: null, timeoutMs: 60_000 });
    await vi.waitFor(() =>
      expect(argsOf("wait_operation")).toEqual({ operation: 12, timeoutMs: 60_000 }),
    );
    await vi.waitFor(() => expect(frames.some((f) => f.type === "bondState")).toBe(true));
    channel.close();
  });

  it("keeps the plugin's order when the link ends inside the connect", async () => {
    invoke.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
      if (command === "plugin:bleng|initialize" || command === "plugin:bleng|status") {
        return startView;
      }
      if (command === "plugin:bleng|adapter_next") {
        return new Promise(() => {});
      }
      if (command === "plugin:bleng|begin_connect") {
        return { operation: 7 };
      }
      if (command === "plugin:bleng|wait_connect") {
        return { connection: "1" };
      }
      if (command === "plugin:bleng|connection_end") {
        expect(args).toEqual({ connection: "1", timeoutMs: 30000 });
        return { connection: "1", reason: "unrequested", message: null };
      }
      return null;
    });
    const { channel, frames } = await send({ type: "connect", peripheral: "99", autoConnect: false });

    await vi.waitFor(() =>
      expect(frames.filter((f) => f.type === "connected" || f.type === "connectionEnded")).toEqual([
        { type: "connected", connection: "1" },
        { type: "connectionEnded", connection: "1", reason: "unrequested", message: null },
      ]),
    );
    channel.close();
  });

  it("remembers the discovered GATT session instead of trusting the click", async () => {
    const { channel, frames } = await send({ type: "discoverGatt", connection: "1" });
    await vi.waitFor(() => expect(frames.some((f) => f.type === "gatt")).toBe(true));

    channel.send({ type: "readCharacteristic", connection: "1", session: "0", characteristic: "2" });
    await vi.waitFor(() => {
      expect(argsOf("begin_read_characteristic")).toEqual({
        connection: "1",
        session: "3",
        characteristic: "2",
      });
    });
    channel.close();
  });

  it("adopts an inventory key as an explicit step", async () => {
    const { channel, frames } = await send({ type: "adoptPeripheral", key: "1" });

    // An inventory record is data; adopting it is the explicit step that makes it addressable, and
    // the receipt is a fact the page can show.
    await vi.waitFor(() =>
      expect(argsOf("adopt_peripheral")).toEqual({ key: "1" }),
    );
    await vi.waitFor(() =>
      expect(frames).toContainEqual({
        type: "peripheralAdopted",
        peripheral: "1",
        source: "key",
      }),
    );
    channel.close();
  });

  it("says a platform-identity answer is its own receipt", async () => {
    invoke.mockImplementation(async (command: string) => {
      if (command === "plugin:event|listen") {
        return 1;
      }
      if (command === "plugin:bleng|initialize" || command === "plugin:bleng|status") {
        return startView;
      }
      if (command === "plugin:bleng|adapter_next" || command === "plugin:bleng|connection_end") {
        return new Promise(() => {});
      }
      if (command === "plugin:bleng|begin_adopt_platform") {
        return { operation: 9 };
      }
      if (command === "plugin:bleng|wait_operation") {
        return { peripheral: "1" };
      }
      return null;
    });
    const { channel, frames } = await send({ type: "adoptPlatform", platformId: "AA:BB:CC" });

    // The backend resolution is a wait, and the receipt says so: a page that also adopted a local
    // key can tell the two answers apart without depending on request order.
    await vi.waitFor(() => expect(argsOf("begin_adopt_platform")).toEqual({ platformId: "AA:BB:CC" }));
    await vi.waitFor(() =>
      expect(frames).toContainEqual({
        type: "peripheralAdopted",
        peripheral: "1",
        source: "platform",
      }),
    );
    channel.close();
  });

  it("reports a refusal as an error frame, not a rejection", async () => {
    invoke.mockImplementation(async (command: string) => {
      if (command === "plugin:event|listen") {
        return 1;
      }
      if (command === "plugin:bleng|initialize" || command === "plugin:bleng|status") {
        return startView;
      }
      if (command === "plugin:bleng|adapter_next") {
        return new Promise(() => {});
      }
      if (command === "plugin:bleng|begin_read_rssi") {
        throw { domain: "lifecycle", code: "bleng.closed", message: "the BLE owner has been shut down" };
      }
      return null;
    });
    const { channel, frames } = await send({ type: "readRssi", connection: "1" });

    await vi.waitFor(() =>
      expect(frames).toContainEqual({
        type: "error",
        category: "adapter",
        domain: "lifecycle",
        code: "bleng.closed",
        message: "the BLE owner has been shut down",
      }),
    );
    channel.close();
  });

  it("carries the platform's own ATT answer into the frame", async () => {
    // The failure's `message` is display text only; the ATT code a peer's refusal is proved by
    // lives in `platform`. A window that printed the message alone made `radio-write-reject`
    // unwitnessable, so the frame carries the platform record structured and the reducer renders
    // it. The daemon's error frame carries the same field.
    invoke.mockImplementation(async (command: string) => {
      if (command === "plugin:event|listen") {
        return 1;
      }
      if (command === "plugin:bleng|initialize" || command === "plugin:bleng|status") {
        return startView;
      }
      if (command === "plugin:bleng|adapter_next") {
        return new Promise(() => {});
      }
      if (command === "plugin:bleng|begin_write_characteristic") {
        return { operation: 11 };
      }
      if (command === "plugin:bleng|wait_operation") {
        throw {
          domain: "operation",
          code: "bleng.operation.gatt",
          message: "write_characteristic: CoreBluetooth characteristic write with response failed",
          platform: {
            platform: "apple",
            code: "14",
            name: "CBATTErrorDomain",
            message: "The request was not supported.",
            status: 14,
            attCode: 14,
          },
        };
      }
      return null;
    });
    const { channel, frames } = await send({
      type: "writeCharacteristic",
      connection: "1",
      session: "2",
      characteristic: "3",
      value: "eA==",
      writeType: "withResponse",
    });

    await vi.waitFor(() =>
      expect(frames).toContainEqual({
        type: "error",
        category: "adapter",
        domain: "operation",
        code: "bleng.operation.gatt",
        message: "write_characteristic: CoreBluetooth characteristic write with response failed",
        platform: {
          platform: "apple",
          code: "14",
          name: "CBATTErrorDomain",
          message: "The request was not supported.",
          status: 14,
          attCode: 14,
        },
      }),
    );
    channel.close();
  });

  it("is chosen only inside a webview", () => {
    expect(isTauri()).toBe(true);
    vi.unstubAllGlobals();
    expect(isTauri()).toBe(false);
  });
});

describe("the browser carrier", () => {
  it("sends the request as JSON on an open socket", () => {
    vi.unstubAllGlobals();
    const listeners = new Map<string, (event: unknown) => void>();
    const sockets: FakeSocket[] = [];
    class FakeSocket {
      static OPEN = 1;
      readyState = 1;
      sent: string[] = [];
      constructor(
        public url: string,
        public protocols: string[],
      ) {
        sockets.push(this);
      }
      addEventListener(name: string, handler: (event: unknown) => void) {
        listeners.set(name, handler);
      }
      send(data: string) {
        this.sent.push(data);
      }
      close() {}
    }
    vi.stubGlobal("location", { protocol: "http:", host: "127.0.0.1:7654" });
    vi.stubGlobal("WebSocket", FakeSocket);

    const opened = vi.fn();
    const frames: ServerFrame[] = [];
    const transport = webSocketTransport("t0ken", {
      onOpen: opened,
      onFrame: (frame) => frames.push(frame),
      onClose: vi.fn(),
    });
    listeners.get("open")?.({});
    expect(opened).toHaveBeenCalled();
    expect(sockets[0]?.protocols).toEqual(["bleng-token.t0ken"]);

    transport.send({ type: "status" });
    expect(JSON.parse(sockets[0]?.sent[0] ?? "null")).toEqual({ type: "status" });

    listeners.get("message")?.({ data: JSON.stringify({ type: "bye" }) });
    expect(frames).toEqual([{ type: "bye" }]);
    vi.unstubAllGlobals();
  });
});
