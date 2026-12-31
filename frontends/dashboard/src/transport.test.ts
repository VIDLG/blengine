import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { PROTOCOL_VERSION, type ClientRequest, type ServerFrame } from "@/protocol";
import { apply, initialState, sendRequest } from "@/useDaemon";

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
const replies = new Map<string, unknown[]>();

function deferred() {
  let resolve!: (value: unknown) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<unknown>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

// Let a released IPC reply run through the guest API and the transport before checking for absence.
const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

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
  replies.clear();
  invoke = vi.fn(async (command: string, args?: Record<string, unknown>) => {
    if (command === "plugin:event|listen") {
      return 1;
    }
    if (command === "plugin:event|unlisten") {
      return null;
    }
    if (command.startsWith("plugin:bleng|")) {
      const name = command.slice("plugin:bleng|".length);
      const queued = replies.get(name);
      if (queued?.length) return queued.shift();
      switch (name) {
        case "initialize":
        case "status":
          return startView;
        case "adapter_next":
          // A quiet radio: the watcher stays parked until the test overrides this.
          return new Promise(() => {});
        case "begin_connect":
          return { operation: 7 };
        case "begin_subscription":
          return { operation: 9 };
        case "begin_disable_subscription":
          return { operation: 10 };
        case "wait_subscription_enabled":
          return { subscription: "42", actualMode: "notification" };
        case "subscription_next":
          return pulls.shift() ?? new Promise(() => {});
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
        case "gatt_invalidated":
          // Live resources stay valid until the test releases a retained wait.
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
    const { channel, frames } = await send({ type: "hello", protocolVersion: PROTOCOL_VERSION, clientId: null });

    await vi.waitFor(() => expect(frames).toHaveLength(1));
    // The plugin command carries its arguments; there is no request frame anywhere.
    expect(argsOf("initialize")).toEqual({});
    expect(frames[0]).toMatchObject({
      type: "hello",
      backend: "custom",
      platform: "test",
      adapter: { state: "poweredOn", name: "FakeAdapter" },
      scan: { state: "idle" },
    });
    channel.close();
  });

  it("preserves the subscription ID on Tauri notification values", async () => {
    const target = { connection: "1", session: "3", characteristic: "2" };
    pulls.push({ kind: "value", ...target, subscription: "42", value: "AQ==" });
    const { channel, frames } = await send({ type: "subscribe", ...target, mode: "platformDefault" });
    await vi.waitFor(() => expect(frames).toHaveLength(2));
    expect(frames[1]).toEqual({ type: "notification", ...target, subscription: "42", value: "AQ==" });
    channel.close();
  });

  it("keeps subscription control through status and refuses an unknown disable", async () => {
    const target = { connection: "1", session: "3", characteristic: "2" };
    const { channel, frames } = await send({ type: "subscribe", ...target, mode: "platformDefault" });
    await vi.waitFor(() => expect(frames[0]?.type).toBe("subscribed"));
    invoke.mockResolvedValueOnce({ ...startView, connections: [{ connection: "1" }],
      subscriptions: [{ subscription: "42", actualMode: "notification" }] });
    channel.send({ type: "status" });
    await vi.waitFor(() => expect(frames[1]?.type).toBe("hello"));
    expect(frames[1]).toMatchObject({ backend: "custom", subscriptions: [{ ...target, subscription: "42" }] });
    const disable = { type: "unsubscribe", connection: "1", session: "3", subscription: "42" } as const;
    channel.send(disable);
    await vi.waitFor(() => expect(frames[2]?.type).toBe("unsubscribed"));
    expect(argsOf("begin_disable_subscription")).toEqual({ subscription: "42" });
    channel.send(disable);
    await vi.waitFor(() => expect(frames[3]).toMatchObject({ type: "error", code: "no_subscription" }));
    channel.close();
  });

  const scanStart: ClientRequest = {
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
  };

  it("clears the scan session and reports the typed failure once", async () => {
    const failure = {
      domain: "operation", code: "ble.backend", message: "scanner failed",
      platform: { platform: "android", code: "3", status: 3, name: null, message: null, attCode: null },
    };
    pulls.push(
      { kind: "ended", session: "4", reason: "failed", error: failure.message, failure },
      { kind: "ended", session: "5", reason: "failed", error: failure.message, failure },
    );
    const { channel, frames } = await send(scanStart);
    await vi.waitFor(() => expect(frames).toEqual([
      { type: "scanStarted", session: "5" },
      { type: "scanDone", session: "5", failure },
    ]));
    expect(frames.reduce(apply, initialState())).toMatchObject({ scanning: false, scanSession: null });
    channel.close();
  });

  it("emits scanDone once on explicit scanStop without duplicating the lane terminal", async () => {
    const idlePull = deferred();
    pulls.push(idlePull.promise);
    replies.set("begin_scan_stop", [{ operation: 6 }]);
    replies.set("wait_operation", [undefined]);
    const { channel, frames } = await send(scanStart);
    await vi.waitFor(() => expect(frames).toEqual([{ type: "scanStarted", session: "5" }]));

    channel.send({ type: "scanStop" });
    await vi.waitFor(() => expect(frames).toEqual([
      { type: "scanStarted", session: "5" },
      { type: "scanDone", session: "5" },
    ]));
    idlePull.resolve({ kind: "ended", session: "5", reason: "requested", error: null });
    await settle();
    expect(frames).toEqual([
      { type: "scanStarted", session: "5" },
      { type: "scanDone", session: "5" },
    ]);
    expect(frames.reduce(apply, initialState())).toMatchObject({ scanning: false, scanSession: null });
    channel.close();
  });

  it("cancels scan startup when scanStop arrives before wait_scan_started resolves", async () => {
    const startGate = deferred();
    replies.set("wait_scan_started", [startGate.promise]);
    replies.set("cancel_operation", [{ outcome: "requested" }]);
    const { channel, frames } = await send(scanStart);
    await vi.waitFor(() => expect(argsOf("wait_scan_started")).toBeDefined());
    channel.send({ type: "scanStop" });
    await vi.waitFor(() => expect(argsOf("cancel_operation")).toEqual({ operation: 4 }));
    startGate.reject({ domain: "operation", code: "bleng.cancelled", message: "cancelled" });
    await settle();
    expect(frames).toEqual([]);
    channel.close();
  });

  it("stops the native scan on delivery._overflow and does not strand UI if scanStop fails", async () => {
    const overflowPull = deferred();
    pulls.push(overflowPull.promise);
    replies.set("begin_scan_stop", [{ operation: 6 }]);
    replies.set("wait_operation", [undefined]);
    const overflowRun = await send(scanStart);
    await vi.waitFor(() => expect(overflowRun.frames).toEqual([{ type: "scanStarted", session: "5" }]));
    overflowPull.reject({
      domain: "delivery",
      code: "delivery.advertisement_overflow",
      message: "scan backlog exceeded",
    });
    await vi.waitFor(() => expect(argsOf("begin_scan_stop")).toEqual({ session: "5" }));
    await vi.waitFor(() => expect(overflowRun.frames).toEqual([
      { type: "scanStarted", session: "5" },
      { type: "scanDone", session: "5", failure: {
        domain: "delivery", code: "delivery.advertisement_overflow", message: "scan backlog exceeded",
      } },
    ]));
    overflowRun.channel.close();

    // If begin_scan_stop rejects, pump stays alive so native end still clears scanning.
    invoke.mockClear();
    const idlePull = deferred();
    const stopFailReply = deferred();
    pulls.push(idlePull.promise);
    replies.set("begin_scan_stop", [stopFailReply.promise]);
    const stopFail = await send(scanStart);
    await vi.waitFor(() => expect(stopFail.frames).toEqual([{ type: "scanStarted", session: "5" }]));
    stopFail.channel.send({ type: "scanStop" });
    await vi.waitFor(() => expect(argsOf("begin_scan_stop")).toBeDefined());
    stopFailReply.reject({ domain: "operation", code: "bleng.timeout", message: "stop busy" });
    await vi.waitFor(() => expect(stopFail.frames.some((f) => f.type === "error")).toBe(true));
    idlePull.resolve({ kind: "ended", session: "5", reason: "requested", error: null });
    await vi.waitFor(() => expect(stopFail.frames.some((f) => f.type === "scanDone")).toBe(true));
    expect(stopFail.frames.reduce(apply, initialState())).toMatchObject({ scanning: false, scanSession: null });
    stopFail.channel.close();
  });

  it("stops a late-started scan exactly once when scanStop races wait_scan_started resolution", async () => {
    const startGate = deferred();
    replies.set("wait_scan_started", [startGate.promise]);
    replies.set("cancel_operation", [{ outcome: "alreadyTerminal" }]);
    replies.set("begin_scan_stop", [{ operation: 6 }]);
    replies.set("wait_operation", [undefined]);
    const { channel, frames } = await send(scanStart);
    await vi.waitFor(() => expect(argsOf("wait_scan_started")).toBeDefined());
    channel.send({ type: "scanStop" });
    await vi.waitFor(() => expect(argsOf("cancel_operation")).toEqual({ operation: 4 }));
    startGate.resolve({ session: "5" });
    await vi.waitFor(() => expect(frames).toEqual([{ type: "scanDone", session: "5" }]));
    await settle();
    expect(invoke.mock.calls.filter(([name]) => name === "plugin:bleng|begin_scan_stop")).toHaveLength(1);
    expect(frames).toEqual([{ type: "scanDone", session: "5" }]);
    channel.close();
  });

  it("stops a non-cancellable scan when scanStop arrives before begin_scan resolves and rejects overlapping scanStart", async () => {
    const beginGate = deferred();
    replies.set("begin_scan", [beginGate.promise]);
    replies.set("cancel_operation", [{ outcome: "alreadyTerminal" }]);
    replies.set("wait_scan_started", [{ session: "5" }]);
    replies.set("begin_scan_stop", [{ operation: 6 }]);
    replies.set("wait_operation", [undefined]);
    const { channel, frames } = await send(scanStart);
    channel.send({ type: "scanStop" });
    beginGate.resolve({ operation: 4 });
    await vi.waitFor(() => expect(argsOf("cancel_operation")).toEqual({ operation: 4 }));
    await vi.waitFor(() => expect(argsOf("begin_scan_stop")).toEqual({ session: "5" }));
    await vi.waitFor(() => expect(frames).toEqual([{ type: "scanDone", session: "5" }]));
    await settle();
    expect(invoke.mock.calls.filter(([name]) => name === "plugin:bleng|begin_scan_stop")).toHaveLength(1);
    channel.close();

    // Overlapping scanStart rejects without detaching the running scan or stranding UI.
    invoke.mockClear();
    const idlePull = deferred();
    pulls.push(idlePull.promise);
    const live = await send(scanStart);
    await vi.waitFor(() => expect(live.frames).toEqual([{ type: "scanStarted", session: "5" }]));
    live.channel.send(scanStart);
    await vi.waitFor(() => expect(live.frames[1]).toMatchObject({ type: "error", code: "scan_active" }));
    idlePull.resolve({ kind: "ended", session: "5", reason: "requested", error: null });
    await vi.waitFor(() => expect(live.frames[2]).toEqual({ type: "scanDone", session: "5" }));
    live.channel.close();

    // Reducer ignores a stale scanDone for an older session while a newer scan is active.
    const active = apply(initialState(), { type: "scanStarted", session: "6" });
    const afterStale = apply(active, { type: "scanDone", session: "5" });
    expect(afterStale).toBe(active);
    expect(afterStale).toMatchObject({ scanning: true, scanSession: "6" });
  });

  it("unwedges scan state if pump overflows during a failing scanStop and cancels start on close", async () => {
    const pull = deferred();
    const stopReply = deferred();
    pulls.push(pull.promise);
    replies.set("begin_scan_stop", [stopReply.promise, { operation: 7 }]);
    replies.set("wait_operation", [undefined]);
    const { channel, frames } = await send(scanStart);
    await vi.waitFor(() => expect(frames).toEqual([{ type: "scanStarted", session: "5" }]));

    channel.send({ type: "scanStop" });
    await vi.waitFor(() => expect(argsOf("begin_scan_stop")).toBeDefined());
    const failure = { domain: "delivery", code: "delivery.advertisement_overflow", message: "overflow" };
    pull.reject(failure);
    await settle();
    stopReply.reject({ domain: "operation", code: "no_scan", message: "already stopped" });
    await vi.waitFor(() => expect(frames).toEqual([
      { type: "scanStarted", session: "5" },
      { type: "scanDone", session: "5", failure },
    ]));
    expect(frames.reduce(apply, initialState())).toMatchObject({ scanning: false, scanSession: null });
    channel.close();

    // Closing while wait_scan_started is pending calls cancel_operation.
    invoke.mockClear();
    const startGate = deferred();
    replies.set("wait_scan_started", [startGate.promise]);
    replies.set("cancel_operation", [{ outcome: "requested" }]);
    const second = await send(scanStart);
    await vi.waitFor(() => expect(argsOf("wait_scan_started")).toBeDefined());
    second.channel.close();
    await vi.waitFor(() => expect(argsOf("cancel_operation")).toEqual({ operation: 4 }));
    startGate.reject({ domain: "operation", code: "bleng.cancelled", message: "cancelled" });
    await settle();
    expect(second.frames).toEqual([]);
  });

  it("pumps the scan lane and stops pumping at its terminal", async () => {
    pulls.push(
      { kind: "advertisement", peripheral: "1", rssi: -50, name: "FakePeripheral", services: ["fff0"] },
      { kind: "ended", session: "5", reason: "requested", error: null },
    );
    const { channel, frames } = await send(scanStart);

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
    const { channel, frames } = await send({ type: "hello", protocolVersion: PROTOCOL_VERSION, clientId: null });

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

  it("rejects duplicate and invalid IDs before IPC without replacing the pending handle", async () => {
    const { channel, frames, opened } = transport();
    await vi.waitFor(() => expect(opened).toHaveBeenCalledOnce());
    invoke.mockImplementation(async (command: string) => {
      if (command === "plugin:bleng|begin_auto_connect") return { operation: 17 };
      if (command === "plugin:bleng|cancel_operation") return { outcome: "requested" };
      return new Promise(() => {});
    });
    const requestId = "é".repeat(32);
    channel.send({ type: "connect", requestId, peripheral: "1", autoConnect: true });
    channel.send({ type: "connect", requestId, peripheral: "2", autoConnect: false });
    channel.send({ type: "connect", requestId: "", peripheral: "3", autoConnect: true });
    channel.send({ type: "cancel", requestId: `${requestId}x`, operation: "connect" });
    channel.send({ type: "cancel", requestId, operation: "connect" });
    await vi.waitFor(() => expect(frames).toHaveLength(4));
    expect(frames.slice(0, 3)).toMatchObject([
      { type: "error", category: "request", code: "duplicate_request_id" },
      { type: "error", category: "request", code: "invalid_request_id" },
      { type: "error", category: "request", code: "invalid_request_id" },
    ]);
    for (const refusal of frames.slice(0, 3)) expect(refusal).not.toHaveProperty("requestId");
    expect(frames[3]).toEqual({ type: "cancelResult", operation: "connect", requestId, outcome: "requested" });
    expect(argsOf("begin_connect")).toBeUndefined();
    expect(invoke.mock.calls.filter(([name]) => name === "plugin:bleng|begin_auto_connect")).toHaveLength(1);
    expect(invoke.mock.calls.filter(([name]) => name === "plugin:bleng|cancel_operation")).toHaveLength(1);
    expect(argsOf("cancel_operation")).toEqual({ operation: 17 });
    channel.close();
  });

  it("targets an older auto-connect before begin resolves and correlates both terminals", async () => {
    const { channel, frames, opened } = transport();
    await vi.waitFor(() => expect(opened).toHaveBeenCalledOnce());
    let rejectFirst!: (reason: Error) => void;
    let finishSecond!: (value: { connection: string }) => void;
    invoke.mockImplementation(async (command: string, args: Record<string, unknown>) => {
      if (command === "plugin:bleng|begin_auto_connect") {
        if (args.peripheral === "3") throw new Error("submission refused");
        return { operation: Number(args.peripheral) };
      }
      if (command === "plugin:bleng|wait_connect") {
        return args.operation === 1
          ? new Promise((_, reject) => { rejectFirst = reject; })
          : new Promise<{ connection: string }>((resolve) => { finishSecond = resolve; });
      }
      if (command === "plugin:bleng|cancel_operation") {
        if (args.operation === 2) throw new Error("cancel failed");
        return { outcome: "requested" };
      }
      return new Promise(() => {});
    });
    channel.send({ type: "connect", requestId: "a", peripheral: "1", autoConnect: true });
    channel.send({ type: "connect", requestId: "b", peripheral: "2", autoConnect: true });
    channel.send({ type: "cancel", requestId: "missing", operation: "connect" });
    channel.send({ type: "cancel", requestId: "a", operation: "connect" });
    await vi.waitFor(() => expect(frames).toContainEqual({
      type: "cancelResult", operation: "connect", requestId: "a", outcome: "requested",
    }));
    expect(frames).toContainEqual({
      type: "cancelResult", operation: null, requestId: "missing", outcome: "notInFlight",
    });
    expect(invoke.mock.calls.filter(([name]) => name === "plugin:bleng|cancel_operation"))
      .toHaveLength(1);
    expect(argsOf("cancel_operation")).toEqual({ operation: 1 });
    rejectFirst(new Error("cancelled"));
    await vi.waitFor(() => expect(frames).toContainEqual(expect.objectContaining({ type: "error", requestId: "a" })));
    channel.send({ type: "cancel", requestId: "b", operation: "connect" });
    await vi.waitFor(() => expect(frames).toContainEqual(expect.objectContaining({ type: "error", cancelRequestId: "b" })));
    finishSecond({ connection: "42" });
    await vi.waitFor(() => expect(frames).toContainEqual({ type: "connected", requestId: "b", connection: "42" }));
    channel.send({ type: "connect", requestId: "c", peripheral: "3", autoConnect: true });
    await vi.waitFor(() => expect(frames).toContainEqual(expect.objectContaining({ type: "error", requestId: "c" })));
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

  it("settles a connect without reopening a link already observed and ended through status", async () => {
    const receipt = deferred();
    replies.set("wait_connect", [receipt.promise]);
    const { channel, frames } = await send({ type: "connect", peripheral: "1", requestId: "a", autoConnect: false });
    replies.set("status", [{ ...startView, connections: [{ connection: "1" }] }]);
    replies.set("connection_end", [{ connection: "1", reason: "unrequested", message: null }]);
    channel.send({ type: "status" });
    await vi.waitFor(() => expect(frames.map((frame) => frame.type)).toEqual(["hello", "connectionEnded"]));
    receipt.resolve({ connection: "1" });
    await settle();
    expect(frames[2]).toMatchObject({ type: "error", requestId: "a" });
    const state = frames.reduce(apply, { ...initialState(), pending: [{ requestId: "a", peripheral: "1" }] });
    expect(state.connections).toEqual({});
    expect(state.pending).toEqual([]);
    expect(state.linkEnds).toBe(1);
    channel.close();
  });

  it("checks current ownership when a standing connect outlives the retained ends", async () => {
    const receipt = deferred();
    replies.set("begin_auto_connect", [{ operation: 17 }]);
    replies.set("wait_connect", [receipt.promise]);
    const { channel, frames } = await send({ type: "connect", peripheral: "1", requestId: "a", autoConnect: true });
    await vi.waitFor(() => expect(argsOf("wait_connect")).toMatchObject({ operation: 17 }));
    const connections = Array.from({ length: 40 }, (_, index) => ({ connection: String(index + 1) }));
    replies.set("status", [{ ...startView, connections }, startView, startView]);
    channel.send({ type: "status" });
    await vi.waitFor(() => expect(frames[0]?.type).toBe("hello"));
    channel.send({ type: "status" });
    await vi.waitFor(() => expect(frames[1]).toMatchObject({ type: "hello", connections: [] }));
    receipt.resolve({ connection: "1" });
    await settle();
    expect(frames[2]).toMatchObject({ type: "error", requestId: "a", code: "no_connection" });
    expect(replies.get("status")).toHaveLength(0);
    channel.close();
  });

  it("rejects stale GATT clicks instead of retargeting them to the current session", async () => {
    const { channel, frames } = await send({ type: "discoverGatt", connection: "1" });
    await vi.waitFor(() => expect(frames.some((f) => f.type === "gatt")).toBe(true));

    const stale = { connection: "1", session: "2", characteristic: "2" };
    channel.send({ type: "readCharacteristic", ...stale });
    channel.send({ type: "writeDescriptor", ...stale, descriptor: "4", value: "AQ==" });
    await vi.waitFor(() => expect(frames.filter((f) => f.type === "error")).toHaveLength(2));
    expect(argsOf("begin_read_characteristic")).toBeUndefined();
    expect(argsOf("begin_write_descriptor")).toBeUndefined();
    channel.send({ type: "readCharacteristic", connection: "1", session: "3", characteristic: "2" });
    await vi.waitFor(() => {
      expect(argsOf("begin_read_characteristic")).toEqual({
        connection: "1",
        session: "3",
        characteristic: "2",
      });
    });
    channel.close();
  });

  describe("retained GATT invalidation", () => {
    const connection = "1";
    const discover = { type: "discoverGatt", connection } as const;
    const timeout = { domain: "delivery", code: "bleng.timeout", message: "idle" };
    const waits = () => invoke.mock.calls
      .filter(([command]) => command === "plugin:bleng|gatt_invalidated")
      .map(([, args]) => args);

    it("publishes discovery before an already retained invalidation", async () => {
      replies.set("gatt_invalidated", [undefined]);
      const { channel, frames } = await send(discover);
      await vi.waitFor(() => expect(frames).toEqual([
        { type: "gatt", connection, session: "3", services: [] },
        { type: "gattInvalidated", connection, session: "3" },
      ]));
      expect(waits()).toHaveLength(1);
      channel.close();
    });

    it("retries idle waits for the exact session without a subscription and rejects stale clicks", async () => {
      const session = "18446744073709551615";
      const first = deferred();
      const second = deferred();
      replies.set("wait_operation", [{ session, services: [] }, { session, services: [] }]);
      replies.set("gatt_invalidated", [first.promise, second.promise]);
      const { channel, frames } = await send(discover);
      await vi.waitFor(() => expect(frames[0]?.type).toBe("gatt"));
      channel.send(discover);
      await settle();
      const address = { connection, session, timeoutMs: 30_000 };
      expect(waits()).toEqual([address]);
      first.reject(timeout);
      await settle();
      expect(waits()).toEqual([address, address]);
      second.resolve(undefined);
      await settle();
      expect(frames.filter((frame) => frame.type !== "gatt")).toEqual([{ type: "gattInvalidated", connection, session }]);
      expect(frames.reduce(apply, initialState()).connections[connection]?.gattSession).toBeNull();
      channel.send({ type: "readCharacteristic", connection, session, characteristic: "2" });
      await settle();
      expect(frames.at(-1)).toMatchObject({ type: "error", code: "stale_session" });
      expect(argsOf("begin_read_characteristic")).toBeUndefined();
      channel.close();
    });

    it("withdraws unobserved addresses, keeps disable authority and accepts rediscovery", async () => {
      const lost = deferred();
      const target = { connection, session: "3", characteristic: "2" };
      replies.set("gatt_invalidated", [lost.promise]);
      const { channel, frames } = await send(discover);
      await vi.waitFor(() => expect(waits()).toHaveLength(1));
      channel.send({ type: "subscribe", ...target, mode: "platformDefault" });
      await settle();
      lost.reject({ domain: "operation", code: "bleng.not_ready.gatt_not_ready", message: "evicted" });
      await settle();
      expect(frames.map((f) => f.type)).toEqual(["gatt", "subscribed", "error"]);
      expect(frames[2]).toMatchObject({ code: "bleng.not_ready.gatt_not_ready", message: "evicted" });
      const state = frames.reduce(apply, initialState());
      expect(state.connections[connection]).toMatchObject({
        gattSession: null, unverifiedSession: "3", services: [], subscriptions: { "2": "42" },
      });
      expect(state.log.at(-1)?.text).toContain("observation lost");
      expect(apply(state, frames[0]!)).toBe(state);
      channel.send({ type: "readCharacteristic", ...target });
      await settle();
      expect(frames.at(-1)).toMatchObject({ code: "stale_session" });
      expect(argsOf("begin_read_characteristic")).toBeUndefined();
      channel.send({ type: "unsubscribe", connection, session: "3", subscription: "42" });
      await settle();
      expect(frames.at(-1)?.type).toBe("unsubscribed");
      expect(waits()).toHaveLength(1);
      replies.set("wait_operation", [{ session: "5", services: [] }]);
      channel.send(discover);
      await settle();
      const fresh = frames.reduce(apply, initialState());
      expect(fresh.connections[connection]?.gattSession).toBe("5");
      expect(apply(fresh, frames[2]!)).toBe(fresh);
      channel.close();
    });

    it("keeps watching a quiet session across successive full idle deadlines", async () => {
      const polls = Array.from({ length: 5 }, () => deferred());
      replies.set("gatt_invalidated", polls.map((poll) => poll.promise));
      const { channel, frames } = await send(discover);
      await vi.waitFor(() => expect(waits()).toHaveLength(1));
      const clock = vi.spyOn(performance, "now");
      let now = performance.now();
      try {
        for (const poll of polls.slice(0, -1)) {
          now += 30_000;
          clock.mockReturnValue(now);
          poll.reject(timeout);
          await settle();
        }
        expect(waits()).toHaveLength(5);
        expect(frames.map((frame) => frame.type)).toEqual(["gatt"]);
        polls.at(-1)!.resolve(undefined);
        await settle();
        expect(frames.at(-1)?.type).toBe("gattInvalidated");
      } finally {
        clock.mockRestore();
        channel.close();
      }
    });

    it("bounds repeated immediate timeouts and reports lost observation without a native end", async () => {
      const idle = deferred();
      replies.set("gatt_invalidated", Array(5).fill(idle.promise));
      const { channel, frames } = await send(discover);
      await vi.waitFor(() => expect(waits()).toHaveLength(1));
      idle.reject(timeout);
      await settle();
      expect(waits()).toHaveLength(3);
      expect(frames.map((f) => f.type)).toEqual(["gatt", "error"]);
      expect(frames[1]).toMatchObject({ code: "bleng.timeout" });
      expect(frames.reduce(apply, initialState()).connections[connection]?.gattSession).toBeNull();
      channel.close();
    });

    it("ignores a failed watch for an already replaced session", async () => {
      const old = deferred();
      replies.set("gatt_invalidated", [old.promise]);
      replies.set("wait_operation", [{ session: "3", services: [] }, { session: "5", services: [] }]);
      const { channel, frames } = await send(discover);
      await vi.waitFor(() => expect(waits()).toHaveLength(1));
      channel.send(discover);
      await settle();
      old.reject(new Error("lost old observation"));
      await settle();
      expect(frames.map((f) => f.type)).toEqual(["gatt", "gatt"]);
      expect(frames.reduce(apply, initialState()).connections[connection]?.gattSession).toBe("5");
      channel.close();
    });

    it.each(["before", "after"])("keeps a replacement when the old watch resolves %s its receipt", async (when) => {
      const old = deferred();
      const next = deferred();
      const replacement = deferred();
      replies.set("gatt_invalidated", [old.promise, next.promise]);
      replies.set("wait_operation", [{ session: "3", services: [] }, replacement.promise]);
      const { channel, frames } = await send(discover);
      await vi.waitFor(() => expect(frames[0]?.type).toBe("gatt"));
      channel.send(discover);
      await settle();
      if (when === "before") old.resolve(undefined);
      await settle();
      replacement.resolve({ session: "5", services: [] });
      await settle();
      if (when === "after") old.resolve(undefined);
      await settle();
      expect(frames.at(-1)).toMatchObject({ type: "gatt", session: "5" });
      expect(frames.reduce(apply, initialState()).connections[connection]?.gattSession).toBe("5");
      expect(waits().map((args) => args.session)).toEqual(["3", "5"]);
      next.resolve(undefined);
      await settle();
      expect(frames.at(-1)).toEqual({ type: "gattInvalidated", connection, session: "5" });
      channel.close();
    });

    it.each(["watch", "refresh"])("applies a refresh once when the %s finishes first", async (first) => {
      const invalidation = deferred();
      const refresh = deferred();
      replies.set("gatt_invalidated", [invalidation.promise]);
      replies.set("begin_gatt_cache_refresh", [{ operation: 10 }]);
      replies.set("wait_operation", [{ session: "3", services: [] }, refresh.promise, { session: "7", services: [] }]);
      const { channel, frames } = await send(discover);
      await vi.waitFor(() => expect(frames[0]?.type).toBe("gatt"));
      channel.send({ type: "refreshGattCache", connection });
      await settle();
      const [winner, late] = first === "watch" ? [invalidation, refresh] : [refresh, invalidation];
      winner.resolve(undefined);
      await settle();
      expect(frames[1]?.type).toBe(first === "watch" ? "gattInvalidated" : "gattCacheRefreshed");
      channel.send(discover);
      await settle();
      late.resolve(undefined);
      await settle();
      expect(frames).toHaveLength(3);
      expect(frames.at(-1)).toMatchObject({ type: "gatt", session: "7" });
      channel.close();
    });

    it("ignores a retired wait after a passive end and reattach with identical ids", async () => {
      const end = deferred();
      const retired = deferred();
      const current = deferred();
      replies.set("connection_end", [end.promise]);
      replies.set("gatt_invalidated", [retired.promise, current.promise]);
      const { channel, frames } = await send({ type: "connect", peripheral: "1", autoConnect: false });
      await vi.waitFor(() => expect(frames[0]?.type).toBe("connected"));
      channel.send(discover);
      await vi.waitFor(() => expect(waits()).toHaveLength(1));
      end.resolve({ connection, reason: "unrequested", message: null });
      await vi.waitFor(() => expect(frames[2]?.type).toBe("connectionEnded"));
      replies.set("status", [{ ...startView, connections: [{ connection }] }]);
      channel.send({ type: "status" });
      await vi.waitFor(() => expect(frames[3]?.type).toBe("hello"));
      channel.send(discover);
      await vi.waitFor(() => expect(waits()).toHaveLength(2));
      retired.resolve(undefined);
      await settle();
      const state = frames.reduce(apply, initialState());
      expect(state.linkEnds).toBe(1);
      expect(state.connections[connection]?.gattSession).toBe("3");
      current.resolve(undefined);
      await settle();
      expect(frames.slice(5)).toEqual([{ type: "gattInvalidated", connection, session: "3" }]);
      channel.close();
    });

    it.each(["disconnect", "quit", "close"])("stops retrying after %s", async (release) => {
      const wait = deferred();
      replies.set("gatt_invalidated", [wait.promise]);
      replies.set("begin_disconnect", [{ operation: 11 }]);
      const { channel, frames } = await send(discover);
      await vi.waitFor(() => expect(waits()).toHaveLength(1));
      if (release === "close") channel.close();
      else if (release === "quit") channel.send({ type: "quit" });
      else channel.send({ type: "disconnect", connection });
      await settle();
      wait.reject(timeout);
      await settle();
      expect(waits()).toHaveLength(1);
      const terminal = release === "quit" ? ["bye"] : release === "disconnect" ? ["disconnected"] : [];
      expect(frames.map((frame) => frame.type)).toEqual(["gatt", ...terminal]);
      if (release !== "disconnect") expect(channel.send(discover)).toBe(false);
      channel.close();
    });
  });

  it("projects the newest simultaneous discovery and ignores a refresh of the previous session", async () => {
    const connection = "1";
    const discovery = { type: "discoverGatt", connection } as const;
    const older = deferred();
    const refresh = deferred();
    const session = "18446744073709551615";
    const stale = "18446744073709551614";
    replies.set("begin_gatt_cache_refresh", [refresh.promise]);
    replies.set("wait_operation", [{ session: "9", services: [] }, older.promise, { session, services: [] }]);
    const { channel, frames } = await send(discovery);
    await vi.waitFor(() => expect(frames[0]?.type).toBe("gatt"));
    channel.send({ type: "refreshGattCache", connection });
    channel.send(discovery);
    channel.send(discovery);
    await vi.waitFor(() => expect(frames[1]).toMatchObject({ type: "gatt", session }));
    older.resolve({ session: stale, services: [] });
    refresh.resolve({ operation: 10 });
    await settle();
    expect(frames).toHaveLength(2);
    const read = { type: "readCharacteristic", connection, characteristic: "2" } as const;
    channel.send({ ...read, session: stale });
    await vi.waitFor(() => expect(frames.at(-1)).toMatchObject({ type: "error", code: "stale_session" }));
    expect(argsOf("begin_read_characteristic")).toBeUndefined();
    replies.set("wait_operation", [{ value: "AQ==" }]);
    channel.send({ ...read, session });
    await vi.waitFor(() => expect(frames.at(-1)).toMatchObject({ type: "read", session }));
    channel.close();
  });

  it("preserves a newer discovery between two refresh completions and accepts independent link facts", async () => {
    const connection = "1";
    const discovery = { type: "discoverGatt", connection } as const;
    const refresh = { type: "refreshGattCache", connection } as const;
    const { channel, frames } = await send(discovery);
    await vi.waitFor(() => expect(frames[0]?.type).toBe("gatt"));
    const slow = deferred();
    replies.set("begin_gatt_cache_refresh", [{ operation: 11 }, { operation: 12 }]);
    replies.set("begin_read_rssi", [{ operation: 13 }]);
    replies.set("wait_operation", [slow.promise, undefined, { session: "7", services: [] }, -47]);
    channel.send(refresh);
    channel.send(refresh);
    await vi.waitFor(() => expect(frames[1]?.type).toBe("gattCacheRefreshed"));
    channel.send(discovery);
    channel.send({ type: "readRssi", connection });
    await vi.waitFor(() => expect(frames).toHaveLength(4));
    slow.resolve(undefined);
    await settle();
    expect(frames).toHaveLength(4);
    expect(frames.reduce(apply, initialState()).connections[connection]).toMatchObject({
      gattSession: "7", values: { rssi: "-47 dBm" },
    });
    channel.close();
  });

  it("keeps the refresh barrier through a late begin, stale rediscovery and delayed enable", async () => {
    const connection = "1";
    const discovery = { type: "discoverGatt", connection } as const;
    const target = { connection, session: "3", characteristic: "2" };
    const { channel, frames } = await send(discovery);
    await vi.waitFor(() => expect(frames[0]?.type).toBe("gatt"));
    const delayed = deferred();
    const enable = deferred();
    replies.set("begin_discover_gatt", [delayed.promise]);
    replies.set("wait_subscription_enabled", [enable.promise]);
    replies.set("begin_gatt_cache_refresh", [{ operation: 11 }]);
    channel.send(discovery);
    channel.send({ type: "subscribe", ...target, mode: "platformDefault" });
    channel.send({ type: "refreshGattCache", connection });
    await vi.waitFor(() => expect(frames[1]?.type).toBe("gattCacheRefreshed"));
    replies.set("wait_operation", [{ session: "4", services: [] }]);
    delayed.resolve({ operation: 12 });
    enable.resolve({ subscription: "42", actualMode: "notification" });
    await settle();
    replies.set("wait_operation", [{ session: "3", services: [] }, { session: "10", services: [] }]);
    channel.send(discovery);
    channel.send({ type: "readCharacteristic", ...target });
    await settle();
    expect(frames.slice(2)).toEqual([expect.objectContaining({ type: "error", code: "stale_session" })]);
    expect(argsOf("begin_read_characteristic")).toBeUndefined();
    expect(argsOf("subscription_next")).toBeUndefined();
    channel.send(discovery);
    await vi.waitFor(() => expect(frames.at(-1)).toMatchObject({ type: "gatt", session: "10" }));
    channel.close();
  });

  it("invalidates the live subscription's session and ignores a draining lane from the previous one", async () => {
    const target = { connection: "1", session: "3", characteristic: "2" };
    const discovery = { type: "discoverGatt", connection: "1" } as const;
    const previous = deferred();
    const current = deferred();
    pulls.push(previous.promise, current.promise);
    const { channel, frames } = await send({ type: "subscribe", ...target, mode: "platformDefault" });
    await vi.waitFor(() => expect(frames[0]?.type).toBe("subscribed"));
    replies.set("wait_operation", [{ session: "5", services: [] }]);
    channel.send(discovery);
    await vi.waitFor(() => expect(frames[1]?.type).toBe("gatt"));
    replies.set("wait_subscription_enabled", [{ subscription: "43", actualMode: "notification" }]);
    channel.send({ type: "subscribe", ...target, session: "5", mode: "platformDefault" });
    await vi.waitFor(() => expect(frames[2]?.type).toBe("subscribed"));
    const end = { kind: "ended", connection: "1", reason: "gattInvalidated" };
    previous.resolve({ ...end, session: "3", subscription: "42" });
    await settle();
    expect(frames).toHaveLength(3);
    current.resolve({ ...end, session: "5", subscription: "43" });
    await vi.waitFor(() => expect(frames[3]).toMatchObject({ type: "notificationEnded", subscription: "43" }));
    channel.send({ type: "readCharacteristic", ...target, session: "5" });
    await vi.waitFor(() => expect(frames[4]).toMatchObject({ type: "error", code: "stale_session" }));
    expect(argsOf("begin_read_characteristic")).toBeUndefined();
    channel.close();
  });

  it("keeps a newer enable when simultaneous subscription replies arrive out of order", async () => {
    const target = { connection: "1", session: "3", characteristic: "2" };
    const subscribe = { type: "subscribe", ...target, mode: "platformDefault" } as const;
    const older = deferred();
    replies.set("wait_subscription_enabled", [older.promise, { subscription: "9007199254740993", actualMode: "notification" }]);
    const { channel, frames } = await send(subscribe);
    channel.send(subscribe);
    await vi.waitFor(() => expect(frames[0]).toMatchObject({ type: "subscribed", subscription: "9007199254740993" }));
    older.resolve({ subscription: "9007199254740992", actualMode: "notification" });
    await settle();
    expect(frames).toHaveLength(1);
    expect(invoke.mock.calls.filter(([name]) => name === "plugin:bleng|subscription_next")).toHaveLength(1);
    channel.close();
  });

  it("retires timed-out connect and subscribe operations by cancelling, draining, and releasing late resources", async () => {
    const timeout = { domain: "delivery", code: "bleng.timeout", message: "timed out" };

    // 1. Timed-out connect that completed natively before cancellation must be drained and disconnected.
    const connectWait1 = deferred();
    const connectWait2 = deferred();
    replies.set("begin_connect", [{ operation: 31 }]);
    replies.set("wait_connect", [connectWait1.promise, connectWait2.promise]);
    replies.set("cancel_operation", [{ outcome: "alreadyTerminal" }]);
    replies.set("begin_disconnect", [{ operation: 32 }]);
    replies.set("wait_operation", [undefined]);
    const c1 = await send({ type: "connect", peripheral: "1", requestId: "t1", autoConnect: false, timeoutMs: 500 });
    await vi.waitFor(() => expect(argsOf("wait_connect")).toEqual({ operation: 31, timeoutMs: 500 }));
    connectWait1.reject(timeout);
    await vi.waitFor(() => expect(argsOf("cancel_operation")).toEqual({ operation: 31 }));
    connectWait2.resolve({ connection: "99" });
    await vi.waitFor(() => expect(argsOf("begin_disconnect")).toEqual({ connection: "99" }));
    expect(c1.frames).toEqual([expect.objectContaining({ type: "error", code: "bleng.timeout", requestId: "t1" })]);
    c1.channel.close();

    // 2. Timed-out subscribe that enabled natively before cancellation must be drained, disabled, and detached.
    invoke.mockClear();
    const subWait1 = deferred();
    const subWait2 = deferred();
    replies.set("begin_subscription", [{ operation: 41 }]);
    replies.set("wait_subscription_enabled", [subWait1.promise, subWait2.promise]);
    replies.set("cancel_operation", [{ outcome: "alreadyTerminal" }]);
    replies.set("begin_disable_subscription", [{ operation: 42 }]);
    replies.set("wait_operation", [undefined]);
    const c2 = await send({ type: "subscribe", connection: "1", session: "3", characteristic: "2", mode: "platformDefault" });
    await vi.waitFor(() => expect(argsOf("wait_subscription_enabled")).toEqual({ operation: 41, timeoutMs: undefined }));
    subWait1.reject(timeout);
    await vi.waitFor(() => expect(argsOf("cancel_operation")).toEqual({ operation: 41 }));
    subWait2.resolve({ subscription: "77", actualMode: "notification" });
    await vi.waitFor(() => expect(argsOf("begin_disable_subscription")).toEqual({ subscription: "77" }));
    await vi.waitFor(() => expect(argsOf("detach_subscription")).toEqual({ subscription: "77" }));
    expect(c2.frames).toEqual([expect.objectContaining({ type: "error", code: "bleng.timeout" })]);
    c2.channel.close();

    // 3. Non-timeout subscribe failure must not invoke detach_subscription on an unconfirmed lane.
    invoke.mockClear();
    const subFail = deferred();
    replies.set("begin_subscription", [{ operation: 51 }]);
    replies.set("wait_subscription_enabled", [subFail.promise]);
    const c3 = await send({ type: "subscribe", connection: "1", session: "3", characteristic: "2", mode: "platformDefault" });
    await vi.waitFor(() => expect(argsOf("wait_subscription_enabled")).toBeDefined());
    subFail.reject({ domain: "operation", code: "att.insufficient_auth", message: "refused" });
    await vi.waitFor(() => expect(c3.frames).toEqual([expect.objectContaining({ type: "error", code: "att.insufficient_auth" })]));
    await settle();
    expect(argsOf("cancel_operation")).toBeUndefined();
    expect(argsOf("detach_subscription")).toBeUndefined();
    c3.channel.close();
  });

  it("drains repeated timeout waits on scanStart/connect/subscribe and suppresses unsubscribe pull race", async () => {
    const timeout = { domain: "delivery", code: "bleng.timeout", message: "timed out" };

    // 1. waitUntilStarted timeout drains across repeated timeouts and stops late-started scan.
    const start1 = deferred();
    const start2 = deferred();
    const start3 = deferred();
    replies.set("begin_scan", [{ operation: 61 }]);
    replies.set("wait_scan_started", [start1.promise, start2.promise, start3.promise]);
    replies.set("cancel_operation", [{ outcome: "notCancellable" }]);
    replies.set("begin_scan_stop", [{ operation: 62 }]);
    replies.set("wait_operation", [undefined]);
    const s1 = await send(scanStart);
    await vi.waitFor(() => expect(argsOf("wait_scan_started")).toBeDefined());
    start1.reject(timeout);
    await vi.waitFor(() => expect(argsOf("cancel_operation")).toEqual({ operation: 61 }));
    // Second wait also times out; drainTerminal must retry rather than abandoning the scan.
    start2.reject(timeout);
    await settle();
    start3.resolve({ session: "88" });
    await vi.waitFor(() => expect(argsOf("begin_scan_stop")).toEqual({ session: "88" }));
    await vi.waitFor(() => expect(argsOf("detach_scan")).toEqual({ session: "88" }));
    expect(s1.frames).toEqual([expect.objectContaining({ type: "error", code: "bleng.timeout" })]);
    s1.channel.close();

    // 2. Normal unsubscribe suppresses delivery.detached arriving on the notification pump before wait_operation replies.
    invoke.mockClear();
    const pull = deferred();
    const disableWait = deferred();
    pulls.push(pull.promise);
    replies.set("begin_subscription", [{ operation: 71 }]);
    replies.set("wait_subscription_enabled", [{ subscription: "71", actualMode: "notification" }]);
    replies.set("begin_disable_subscription", [{ operation: 72 }]);
    replies.set("wait_operation", [disableWait.promise]);
    const u1 = await send({ type: "subscribe", connection: "1", session: "3", characteristic: "2", mode: "platformDefault" });
    await vi.waitFor(() => expect(u1.frames[0]).toMatchObject({ type: "subscribed", subscription: "71" }));
    u1.channel.send({ type: "unsubscribe", connection: "1", session: "3", subscription: "71" });
    await vi.waitFor(() => expect(argsOf("begin_disable_subscription")).toEqual({ subscription: "71" }));
    // Host detaches notification lane before wait_operation resolves: pump must NOT emit an error frame.
    pull.reject({ domain: "delivery", code: "delivery.detached", message: "detached" });
    await settle();
    disableWait.resolve(undefined);
    await vi.waitFor(() => expect(u1.frames).toHaveLength(2));
    expect(u1.frames).toEqual([
      expect.objectContaining({ type: "subscribed", subscription: "71" }),
      { type: "unsubscribed", subscription: "71" },
    ]);
    u1.channel.close();

    // 3. Timed-out unsubscribe drains disable and emits unsubscribed once native disable settles.
    invoke.mockClear();
    const pull2 = deferred();
    const disable1 = deferred();
    const disable2 = deferred();
    pulls.push(pull2.promise);
    replies.set("begin_subscription", [{ operation: 81 }]);
    replies.set("wait_subscription_enabled", [{ subscription: "81", actualMode: "notification" }]);
    replies.set("begin_disable_subscription", [{ operation: 82 }]);
    replies.set("wait_operation", [disable1.promise, disable2.promise]);
    replies.set("cancel_operation", [{ outcome: "notCancellable" }]);
    const u2 = await send({ type: "subscribe", connection: "1", session: "3", characteristic: "2", mode: "platformDefault" });
    await vi.waitFor(() => expect(u2.frames[0]).toMatchObject({ type: "subscribed", subscription: "81" }));
    u2.channel.send({ type: "unsubscribe", connection: "1", session: "3", subscription: "81" });
    await vi.waitFor(() => expect(argsOf("begin_disable_subscription")).toEqual({ subscription: "81" }));
    disable1.reject(timeout);
    await vi.waitFor(() => expect(u2.frames[1]).toMatchObject({ type: "error", code: "bleng.timeout" }));
    pull2.reject({ domain: "delivery", code: "delivery.detached", message: "detached" });
    disable2.resolve(undefined);
    await vi.waitFor(() => expect(u2.frames[2]).toEqual({ type: "unsubscribed", subscription: "81" }));
    u2.channel.close();

    // 4. scanStart timeout racing scanStop keeps scan === entry so scanDone emits once stop finishes.
    invoke.mockClear();
    const sStart1 = deferred();
    const sStart2 = deferred();
    replies.set("begin_scan", [{ operation: 91 }]);
    replies.set("wait_scan_started", [sStart1.promise, sStart2.promise]);
    replies.set("cancel_operation", [{ outcome: "notCancellable" }]);
    replies.set("begin_scan_stop", [{ operation: 92 }]);
    replies.set("wait_operation", [undefined]);
    const s2 = await send(scanStart);
    await vi.waitFor(() => expect(argsOf("wait_scan_started")).toBeDefined());
    s2.channel.send({ type: "scanStop" });
    await vi.waitFor(() => expect(argsOf("cancel_operation")).toEqual({ operation: 91 }));
    sStart1.reject(timeout);
    await settle();
    sStart2.resolve({ session: "99" });
    await vi.waitFor(() => expect(s2.frames).toEqual([{ type: "scanDone", session: "99" }]));
    s2.channel.close();

    // 5. Repeated unsubscribe during background drain coalesces instead of re-throwing stale timeout.
    invoke.mockClear();
    const pull3 = deferred();
    const d3a = deferred();
    const d3b = deferred();
    pulls.push(pull3.promise);
    replies.set("begin_subscription", [{ operation: 101 }]);
    replies.set("wait_subscription_enabled", [{ subscription: "101", actualMode: "notification" }]);
    replies.set("begin_disable_subscription", [{ operation: 102 }]);
    replies.set("wait_operation", [d3a.promise, d3b.promise]);
    replies.set("cancel_operation", [{ outcome: "notCancellable" }]);
    const u3 = await send({ type: "subscribe", connection: "1", session: "3", characteristic: "2", mode: "platformDefault" });
    await vi.waitFor(() => expect(u3.frames[0]).toMatchObject({ type: "subscribed", subscription: "101" }));
    u3.channel.send({ type: "unsubscribe", connection: "1", session: "3", subscription: "101" });
    await vi.waitFor(() => expect(argsOf("begin_disable_subscription")).toEqual({ subscription: "101" }));
    d3a.reject(timeout);
    await vi.waitFor(() => expect(u3.frames).toHaveLength(2));
    // Retry while drain is still active must NOT emit a duplicate timeout error frame.
    u3.channel.send({ type: "unsubscribe", connection: "1", session: "3", subscription: "101" });
    await settle();
    expect(u3.frames).toHaveLength(2);
    pull3.reject({ domain: "delivery", code: "delivery.detached", message: "detached" });
    d3b.resolve(undefined);
    await vi.waitFor(() => expect(u3.frames[2]).toEqual({ type: "unsubscribed", subscription: "101" }));
    u3.channel.close();

    // 6. delivery.value_overflow on pump + transient disable failure keeps subscription retryable,
    //    while no_subscription / subscription_not_active retires an already-ended overflowed sub.
    invoke.mockClear();
    const pull4 = deferred();
    const d4 = deferred();
    const d4b = deferred();
    pulls.push(pull4.promise);
    replies.set("begin_subscription", [{ operation: 111 }]);
    replies.set("wait_subscription_enabled", [{ subscription: "111", actualMode: "notification" }]);
    replies.set("begin_disable_subscription", [{ operation: 112 }, { operation: 113 }]);
    replies.set("wait_operation", [d4.promise, d4b.promise]);
    const u4 = await send({ type: "subscribe", connection: "1", session: "3", characteristic: "2", mode: "platformDefault" });
    await vi.waitFor(() => expect(u4.frames[0]).toMatchObject({ type: "subscribed", subscription: "111" }));
    pull4.reject({ domain: "delivery", code: "delivery.value_overflow", message: "overflow" });
    await vi.waitFor(() => expect(u4.frames[1]).toMatchObject({ type: "error", code: "delivery.value_overflow" }));
    u4.channel.send({ type: "unsubscribe", connection: "1", session: "3", subscription: "111" });
    await vi.waitFor(() => expect(argsOf("begin_disable_subscription")).toEqual({ subscription: "111" }));
    d4.reject({ domain: "operation", code: "att.busy", message: "try again" });
    await vi.waitFor(() => expect(u4.frames[2]).toMatchObject({ type: "error", code: "att.busy" }));
    expect(u4.frames.some((f) => f.type === "unsubscribed")).toBe(false);
    // Subscription already ended natively -> subscription_not_active must clear it and emit unsubscribed.
    u4.channel.send({ type: "unsubscribe", connection: "1", session: "3", subscription: "111" });
    await settle();
    d4b.reject({ domain: "operation", code: "bleng.not_ready.subscription_not_active", message: "ended" });
    await vi.waitFor(() => expect(u4.frames.some((f) => f.type === "unsubscribed" && f.subscription === "111")).toBe(true));
    u4.channel.close();

    // 7. Coalesced unsubscribe during non-retiring timeout drain proceeds to submit a fresh disable.
    invoke.mockClear();
    const pull6 = deferred();
    const d6a = deferred();
    const d6b = deferred();
    const d6c = deferred();
    pulls.push(pull6.promise);
    replies.set("begin_subscription", [{ operation: 131 }]);
    replies.set("wait_subscription_enabled", [{ subscription: "131", actualMode: "notification" }]);
    replies.set("begin_disable_subscription", [{ operation: 132 }, { operation: 133 }]);
    replies.set("wait_operation", [d6a.promise, d6b.promise, d6c.promise]);
    replies.set("cancel_operation", [{ outcome: "requested" }]);
    const u6 = await send({ type: "subscribe", connection: "1", session: "3", characteristic: "2", mode: "platformDefault" });
    await vi.waitFor(() => expect(u6.frames[0]).toMatchObject({ type: "subscribed", subscription: "131" }));
    u6.channel.send({ type: "unsubscribe", connection: "1", session: "3", subscription: "131" });
    await vi.waitFor(() => expect(argsOf("begin_disable_subscription")).toEqual({ subscription: "131" }));
    d6a.reject(timeout);
    await vi.waitFor(() => expect(u6.frames[1]).toMatchObject({ type: "error", code: "bleng.timeout" }));
    // Retry while drainTask is active; drainTask ends with cancelled (not retired) -> retry issues fresh beginDisable.
    u6.channel.send({ type: "unsubscribe", connection: "1", session: "3", subscription: "131" });
    await settle();
    d6b.reject({ domain: "operation", code: "bleng.cancelled", message: "cancelled" });
    await vi.waitFor(() =>
      expect(invoke.mock.calls.filter(([name]) => name === "plugin:bleng|begin_disable_subscription")).toHaveLength(2),
    );
    d6c.resolve(undefined);
    await vi.waitFor(() => expect(u6.frames[2]).toEqual({ type: "unsubscribed", subscription: "131" }));
    u6.channel.close();

    // 8. Disposed transport in scanStop fallback must NOT stop a replacement transport's active scan.
    invoke.mockClear();
    const statusGate = deferred();
    const { channel: stopChan } = await send({ type: "status" });
    replies.set("status", [statusGate.promise]);
    stopChan.send({ type: "scanStop" });
    await settle();
    stopChan.close();
    statusGate.resolve({ ...startView, scan: { state: "active", session: "6" } });
    await settle();
    expect(argsOf("begin_scan_stop")).toBeUndefined();

    // 9. GATT invalidation clearing subscriptions before disable settles suppresses stale unsubscribed frame.
    invoke.mockClear();
    const inv5 = deferred();
    const pull5 = deferred();
    const d5 = deferred();
    pulls.push(pull5.promise);
    replies.set("gatt_invalidated", [inv5.promise]);
    replies.set("begin_subscription", [{ operation: 121 }]);
    replies.set("wait_subscription_enabled", [{ subscription: "121", actualMode: "notification" }]);
    replies.set("begin_disable_subscription", [{ operation: 122 }]);
    replies.set("wait_operation", [{ session: "3", services: [] }, d5.promise]);
    const u5 = await send({ type: "discoverGatt", connection: "1" });
    await vi.waitFor(() => expect(u5.frames[0]).toMatchObject({ type: "gatt", session: "3" }));
    u5.channel.send({ type: "subscribe", connection: "1", session: "3", characteristic: "2", mode: "platformDefault" });
    await vi.waitFor(() => expect(u5.frames[1]).toMatchObject({ type: "subscribed", subscription: "121" }));
    u5.channel.send({ type: "unsubscribe", connection: "1", session: "3", subscription: "121" });
    await vi.waitFor(() => expect(argsOf("begin_disable_subscription")).toEqual({ subscription: "121" }));
    inv5.resolve(undefined);
    await vi.waitFor(() => expect(u5.frames[2]).toEqual({ type: "gattInvalidated", connection: "1", session: "3" }));
    d5.resolve(undefined);
    await settle();
    expect(u5.frames).toHaveLength(3);
    u5.channel.close();
  });

  it("coalesces unsubscribe drains, serializes fallback scanStop/scanWatch, and stops non-detached scans cleanly", async () => {
    const timeout = { domain: "operation", code: "bleng.timeout", message: "timed out" };

    // 1. Coalesced unsubscribe arriving before first disable times out awaits drainTask without
    //    emitting a duplicate bleng.timeout error frame.
    invoke.mockClear();
    const pull7 = deferred();
    const d7a = deferred();
    const d7b = deferred();
    pulls.push(pull7.promise);
    replies.set("begin_subscription", [{ operation: 141 }]);
    replies.set("wait_subscription_enabled", [{ subscription: "141", actualMode: "notification" }]);
    replies.set("begin_disable_subscription", [{ operation: 142 }]);
    replies.set("wait_operation", [{ session: "3", services: [] }, d7a.promise, d7b.promise]);
    replies.set("cancel_operation", [{ outcome: "requested" }]);
    const u7 = await send({ type: "discoverGatt", connection: "1" });
    await vi.waitFor(() => expect(u7.frames[0]).toMatchObject({ type: "gatt", session: "3" }));
    u7.channel.send({ type: "subscribe", connection: "1", session: "3", characteristic: "2", mode: "platformDefault" });
    await vi.waitFor(() => expect(u7.frames[1]).toMatchObject({ type: "subscribed", subscription: "141" }));
    u7.channel.send({ type: "unsubscribe", connection: "1", session: "3", subscription: "141" });
    u7.channel.send({ type: "unsubscribe", connection: "1", session: "3", subscription: "141" });
    await vi.waitFor(() => expect(argsOf("begin_disable_subscription")).toEqual({ subscription: "141" }));
    d7a.reject(timeout);
    await vi.waitFor(() => expect(u7.frames[2]).toMatchObject({ type: "error", code: "bleng.timeout" }));
    d7b.resolve(undefined);
    await vi.waitFor(() => expect(u7.frames[3]).toEqual({ type: "unsubscribed", subscription: "141" }));
    expect(u7.frames.filter((f) => f.type === "error")).toHaveLength(1);
    u7.channel.close();

    // 2. Reloaded window fallback scanStop handles idle status, no_scan retirement, and
    //    non-detached ended host lanes (post-stop status/hello/scanWatch/scanStop never resurrect).
    invoke.mockClear();
    const nonDetachedEnded = { ...startView, scan: { state: "active", session: "10" } };
    replies.set("initialize", [nonDetachedEnded, nonDetachedEnded]);
    const r1 = await send({ type: "hello", protocolVersion: PROTOCOL_VERSION, clientId: null });
    await vi.waitFor(() => expect(r1.frames[0]).toMatchObject({ type: "hello", scan: { state: "active", session: "10" } }));
    replies.set("status", [nonDetachedEnded, nonDetachedEnded, nonDetachedEnded, nonDetachedEnded]);
    replies.set("begin_scan_stop", [{ operation: 151 }]);
    replies.set("wait_operation", [undefined]);
    r1.channel.send({ type: "scanStop" });
    await vi.waitFor(() => expect(r1.frames[1]).toEqual({ type: "scanDone", session: "10" }));
    r1.channel.send({ type: "status" });
    await vi.waitFor(() => expect(r1.frames[2]).toMatchObject({ type: "hello", scan: { state: "idle" } }));
    r1.channel.send({ type: "hello", protocolVersion: PROTOCOL_VERSION, clientId: null });
    await vi.waitFor(() => expect(r1.frames[3]).toMatchObject({ type: "hello", scan: { state: "idle" } }));
    r1.channel.send({ type: "scanWatch" });
    await vi.waitFor(() => expect(r1.frames[4]).toMatchObject({ type: "error", code: "no_scan" }));
    r1.channel.send({ type: "scanStop" });
    await settle();
    expect(invoke.mock.calls.filter(([name]) => name === "plugin:bleng|begin_scan_stop")).toHaveLength(1);
    expect(r1.frames.filter((f) => f.type === "scanDone")).toHaveLength(1);
    expect(r1.frames.reduce(apply, initialState())).toMatchObject({ scanning: false, scanSession: null });
    r1.channel.close();

    // 3. Fallback scanStop timeout drain coalesces retries and re-submits if drain cancels.
    invoke.mockClear();
    const drainW1 = deferred();
    const drainW2 = deferred();
    const drainW3 = deferred();
    replies.set("initialize", [{ ...startView, scan: { state: "active", session: "26" } }]);
    const d1 = await send({ type: "hello", protocolVersion: PROTOCOL_VERSION, clientId: null });
    await vi.waitFor(() => expect(d1.frames[0]).toMatchObject({ type: "hello", scan: { state: "active", session: "26" } }));
    replies.set("status", [
      { ...startView, scan: { state: "active", session: "26" } },
      { ...startView, scan: { state: "active", session: "26" } },
    ]);
    replies.set("begin_scan_stop", [{ operation: 201 }, { operation: 202 }]);
    replies.set("wait_operation", [drainW1.promise, drainW2.promise, drainW3.promise]);
    replies.set("cancel_operation", [{ outcome: "requested" }]);
    d1.channel.send({ type: "scanStop" });
    await vi.waitFor(() => expect(argsOf("begin_scan_stop")).toEqual({ session: "26" }));
    drainW1.reject(timeout);
    await vi.waitFor(() => expect(d1.frames[1]).toMatchObject({ type: "error", code: "bleng.timeout" }));
    d1.channel.send({ type: "scanStop" });
    await settle();
    drainW2.reject({ domain: "operation", code: "bleng.cancelled", message: "cancelled" });
    await vi.waitFor(() =>
      expect(invoke.mock.calls.filter(([name]) => name === "plugin:bleng|begin_scan_stop")).toHaveLength(2),
    );
    drainW3.resolve(undefined);
    await vi.waitFor(() => expect(d1.frames[2]).toEqual({ type: "scanDone", session: "26" }));
    d1.channel.close();

    // 4. Fallback scanStop raced by failing unconfirmed scanStart still stops pre-existing "29",
    //    while accepted unconfirmed scanStart ("32") clears stale "30" without cancelling "32".
    invoke.mockClear();
    const s1Status = deferred();
    const s1Begin = deferred();
    const t1 = transport();
    await vi.waitFor(() => expect(t1.opened).toHaveBeenCalledTimes(1));
    replies.set("status", [s1Status.promise]);
    replies.set("begin_scan", [s1Begin.promise]);
    replies.set("begin_scan_stop", [{ operation: 231 }]);
    replies.set("wait_operation", [undefined]);
    t1.channel.send({ type: "scanStop" });
    await settle();
    t1.channel.send(scanStart);
    await settle();
    s1Status.resolve({ ...startView, scan: { state: "active", session: "29" } });
    s1Begin.reject({ domain: "lifecycle", code: "scan_active", message: "active" });
    await vi.waitFor(() => expect(argsOf("begin_scan_stop")).toEqual({ session: "29" }));
    await vi.waitFor(() => expect(t1.frames).toContainEqual({ type: "scanDone", session: "29" }));
    t1.channel.close();

    invoke.mockClear();
    const s2Status = deferred();
    const s2Begin = deferred();
    const s2WaitStart = deferred();
    const s2Pull = deferred();
    pulls.push(s2Pull.promise);
    replies.set("initialize", [{ ...startView, scan: { state: "active", session: "30" } }]);
    const t2 = await send({ type: "hello", protocolVersion: PROTOCOL_VERSION, clientId: null });
    await vi.waitFor(() => expect(t2.frames[0]).toMatchObject({ type: "hello", scan: { state: "active", session: "30" } }));
    replies.set("status", [s2Status.promise]);
    replies.set("begin_scan", [s2Begin.promise]);
    replies.set("wait_scan_started", [s2WaitStart.promise]);
    t2.channel.send({ type: "scanStop" });
    await settle();
    t2.channel.send(scanStart);
    await settle();
    s2Status.resolve({ ...startView, scan: { state: "active", session: "32" } });
    s2Begin.resolve({ operation: 233 });
    await vi.waitFor(() => expect(t2.frames[1]).toEqual({ type: "scanDone", session: "30" }));
    expect(invoke.mock.calls.filter(([name]) => name === "plugin:bleng|begin_scan_stop")).toHaveLength(0);
    s2WaitStart.resolve({ session: "32" });
    await vi.waitFor(() => expect(t2.frames[2]).toEqual({ type: "scanStarted", session: "32" }));
    expect(t2.frames.reduce(apply, initialState())).toMatchObject({ scanning: true, scanSession: "32" });
    t2.channel.close();

    // 5. scanStop arriving while begin_scan rejects (scan_active) falls back to stopping "40",
    //    and pump delivery.detached during scanStop's lane.detach() emits zero error frames.
    invoke.mockClear();
    const r5Begin = deferred();
    replies.set("initialize", [{ ...startView, scan: { state: "active", session: "40" } }]);
    const c5 = await send({ type: "hello", protocolVersion: PROTOCOL_VERSION, clientId: null });
    await vi.waitFor(() => expect(c5.frames[0]).toMatchObject({ type: "hello", scan: { state: "active", session: "40" } }));
    replies.set("begin_scan", [r5Begin.promise]);
    replies.set("status", [{ ...startView, scan: { state: "active", session: "40" } }]);
    replies.set("begin_scan_stop", [{ operation: 251 }]);
    replies.set("wait_operation", [undefined]);
    c5.channel.send(scanStart);
    c5.channel.send({ type: "scanStop" });
    await settle();
    r5Begin.reject({ domain: "lifecycle", code: "scan_active", message: "active" });
    await vi.waitFor(() => expect(argsOf("begin_scan_stop")).toEqual({ session: "40" }));
    await vi.waitFor(() => expect(c5.frames[1]).toEqual({ type: "scanDone", session: "40" }));
    expect(c5.frames.some((f) => f.type === "error")).toBe(false);
    c5.channel.close();

    invoke.mockClear();
    const pullDetached = deferred();
    const detachGate = deferred();
    pulls.push(pullDetached.promise);
    replies.set("wait_scan_started", [{ session: "25" }]);
    replies.set("begin_scan_stop", [{ operation: 191 }]);
    replies.set("wait_operation", [undefined]);
    replies.set("detach_scan", [detachGate.promise]);
    const c6 = await send(scanStart);
    await vi.waitFor(() => expect(c6.frames[0]).toEqual({ type: "scanStarted", session: "25" }));
    c6.channel.send({ type: "scanStop" });
    await vi.waitFor(() => expect(argsOf("detach_scan")).toEqual({ session: "25" }));
    pullDetached.reject({ domain: "delivery", code: "delivery.detached", message: "detached" });
    await settle();
    detachGate.resolve(undefined);
    await vi.waitFor(() => expect(c6.frames[1]).toEqual({ type: "scanDone", session: "25" }));
    expect(c6.frames.some((f) => f.type === "error")).toBe(false);
    c6.channel.close();

    // 6. Serialized scanStop -> scanWatch executes in order, and synchronous re-entrant
    //    connect/cancel from onFrame("connected") works without duplicate_request_id or stale cancel.
    invoke.mockClear();
    const qStop = deferred();
    const qWatch = deferred();
    const q = transport();
    await vi.waitFor(() => expect(q.opened).toHaveBeenCalledTimes(1));
    replies.set("status", [qStop.promise, qWatch.promise]);
    q.channel.send({ type: "scanStop" });
    q.channel.send({ type: "scanWatch" });
    await settle();
    qStop.resolve(startView);
    qWatch.resolve({ ...startView, scan: { state: "active", session: "50" } });
    await vi.waitFor(() => expect(q.frames[0]).toEqual({ type: "watching", session: "50" }));
    expect(q.frames.reduce(apply, initialState())).toMatchObject({ scanning: true, scanSession: "50" });
    q.channel.close();

    invoke.mockClear();
    const secondWait = deferred();
    replies.set("begin_connect", [{ operation: 241 }, { operation: 242 }]);
    replies.set("wait_connect", [{ connection: "1" }, secondWait.promise]);
    replies.set("cancel_operation", [{ outcome: "requested" }]);
    const frames4a: ServerFrame[] = [];
    const opened4a = vi.fn();
    let resent = false;
    let reentrantAccepted: boolean | null = null;
    const ch4a = defaultTransport("unused-in-tauri", {
      onOpen: opened4a,
      onFrame: (frame) => {
        frames4a.push(frame);
        if (frame.type === "connected" && frame.requestId === "req-reuse" && !resent) {
          resent = true;
          reentrantAccepted = ch4a.send({
            type: "connect",
            requestId: "req-reuse",
            peripheral: "2",
            autoConnect: false,
          });
        }
      },
      onClose: vi.fn(),
    });
    await vi.waitFor(() => expect(opened4a).toHaveBeenCalledTimes(1));
    ch4a.send({ type: "connect", requestId: "req-reuse", peripheral: "1", autoConnect: false });
    await vi.waitFor(() => expect(frames4a[0]).toEqual({ type: "connected", connection: "1", requestId: "req-reuse" }));
    expect(reentrantAccepted).toBe(true);
    expect(frames4a.some((f) => f.type === "error")).toBe(false);
    ch4a.send({ type: "cancel", requestId: "req-reuse", operation: "connect" });
    await vi.waitFor(() =>
      expect(frames4a[1]).toEqual({
        type: "cancelResult",
        requestId: "req-reuse",
        operation: "connect",
        outcome: "requested",
      }),
    );
    expect(argsOf("cancel_operation")).toEqual({ operation: 242 });
    secondWait.reject({ domain: "operation", code: "bleng.cancelled", message: "cancelled" });
    await vi.waitFor(() => expect(frames4a[2]).toMatchObject({ type: "error", code: "bleng.cancelled", requestId: "req-reuse" }));
    ch4a.close();

    invoke.mockClear();
    replies.set("begin_connect", [{ operation: 243 }]);
    replies.set("wait_connect", [{ connection: "1" }]);
    const frames4b: ServerFrame[] = [];
    const opened4b = vi.fn();
    let cancelledOnFrame = false;
    const ch4b = defaultTransport("unused-in-tauri", {
      onOpen: opened4b,
      onFrame: (frame) => {
        frames4b.push(frame);
        if (frame.type === "connected" && frame.requestId === "req-cancel" && !cancelledOnFrame) {
          cancelledOnFrame = true;
          ch4b.send({ type: "cancel", requestId: "req-cancel", operation: "connect" });
        }
      },
      onClose: vi.fn(),
    });
    await vi.waitFor(() => expect(opened4b).toHaveBeenCalledTimes(1));
    ch4b.send({ type: "connect", requestId: "req-cancel", peripheral: "1", autoConnect: false });
    await vi.waitFor(() => expect(frames4b[0]).toEqual({ type: "connected", connection: "1", requestId: "req-cancel" }));
    await vi.waitFor(() =>
      expect(frames4b[1]).toEqual({
        type: "cancelResult",
        requestId: "req-cancel",
        operation: null,
        outcome: "notInFlight",
      }),
    );
    expect(invoke.mock.calls.filter(([name]) => name === "plugin:bleng|cancel_operation")).toHaveLength(0);
    ch4b.close();
  });

  it.each(["passive", "requested"])("retires in-flight operations and snapshots at a %s end", async (how) => {
    const end = deferred();
    const status = deferred();
    const result = deferred();
    const connection = "1";
    replies.set("connection_end", [end.promise]);
    const { channel, frames } = await send({ type: "connect", peripheral: "1", autoConnect: false });
    await vi.waitFor(() => expect(frames[0]?.type).toBe("connected"));
    replies.set("status", [status.promise]);
    replies.set("begin_read_rssi", [{ operation: 11 }]);
    replies.set("begin_query_mtu", [{ operation: 12 }]);
    replies.set("begin_bond", [{ operation: 13 }]);
    replies.set("wait_operation", [
      result.promise.then(() => ({ session: "3", services: [] })),
      result.promise.then(() => -45),
      result.promise.then(() => ({ mtu: 247, maximumWriteWithResponse: 244, maximumWriteWithoutResponse: 244 })),
      result.promise.then(() => ({ state: "bonded" })),
    ]);
    channel.send({ type: "status" });
    channel.send({ type: "discoverGatt", connection });
    channel.send({ type: "readRssi", connection });
    channel.send({ type: "queryMtu", connection });
    channel.send({ type: "createBond", connection, pin: null });
    await vi.waitFor(() => expect(replies.get("wait_operation")).toHaveLength(0));
    if (how === "passive") {
      end.resolve({ connection, reason: "unrequested", message: null });
    } else {
      replies.set("begin_disconnect", [{ operation: 14 }]);
      channel.send({ type: "disconnect", connection });
    }
    await vi.waitFor(() => expect(frames[1]?.type).toBe(how === "passive" ? "connectionEnded" : "disconnected"));
    status.resolve({ ...startView, connections: [{ connection }] });
    result.resolve(undefined);
    await settle();
    expect(frames).toHaveLength(2);
    channel.send({ type: "readCharacteristic", connection, session: "3", characteristic: "2" });
    await vi.waitFor(() => expect(frames[2]?.type).toBe("error"));
    expect(argsOf("begin_read_characteristic")).toBeUndefined();
    channel.close();
  });

  it("allows a fresh reattach and fences results captured by the previous owner of that id", async () => {
    const connection = "1";
    const discovery = { type: "discoverGatt", connection } as const;
    const previous = deferred();
    const live = { ...startView, connections: [{ connection }] };
    const { channel, frames } = await send({ type: "connect", peripheral: "1", autoConnect: false });
    await vi.waitFor(() => expect(frames[0]?.type).toBe("connected"));
    replies.set("wait_operation", [previous.promise, { session: "5", services: [] }]);
    channel.send(discovery);
    replies.set("status", [startView, live]);
    channel.send({ type: "status" });
    await vi.waitFor(() => expect(frames[1]).toMatchObject({ type: "hello", connections: [] }));
    channel.send({ type: "status" });
    await vi.waitFor(() => expect(frames[2]).toMatchObject({ type: "hello", connections: [connection] }));
    channel.send(discovery);
    await vi.waitFor(() => expect(frames[3]).toMatchObject({ type: "gatt", session: "5" }));
    previous.resolve({ session: "10", services: [] });
    await settle();
    expect(frames).toHaveLength(4);
    channel.close();
  });

  it("drops late operation and connect receipts after the window closes", async () => {
    const discovery = deferred();
    const connect = deferred();
    replies.set("wait_operation", [discovery.promise]);
    replies.set("wait_connect", [connect.promise]);
    const { channel, frames } = await send({ type: "discoverGatt", connection: "1" });
    channel.send({ type: "connect", peripheral: "2", autoConnect: false });
    await vi.waitFor(() => expect(argsOf("wait_connect")).toBeDefined());
    channel.close();
    connect.resolve({ connection: "2" });
    discovery.resolve({ session: "3", services: [] });
    await settle();
    expect(frames).toEqual([]);
    expect(argsOf("connection_end")).toBeUndefined();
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
  it("only tracks connects sent on an open socket, including during reconnect", async () => {
    vi.unstubAllGlobals();
    const listeners = new Map<string, (event: unknown) => void>();
    const sockets: FakeSocket[] = [];
    class FakeSocket {
      static OPEN = 1;
      readyState = 0;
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
    const socket = sockets[0]!;
    let state = initialState();
    const connect = () => sendRequest(transport, {
      type: "connect", requestId: "attempt", peripheral: "1", autoConnect: false,
    }, (update) => { state = update(state); });
    connect();
    expect(socket.sent).toEqual([]);
    socket.readyState = FakeSocket.OPEN;
    listeners.get("open")?.({});
    state = apply(state, {
      ...startView, type: "hello", protocolVersion: PROTOCOL_VERSION, backend: "fake", clientId: "test",
      connections: [], subscriptions: [],
    });
    expect(state.pending).toEqual([]);
    expect(opened).toHaveBeenCalled();
    expect(sockets[0]?.protocols).toEqual(["bleng-token.t0ken"]);

    transport.send({ type: "status" });
    expect(JSON.parse(sockets[0]?.sent[0] ?? "null")).toEqual({ type: "status" });
    connect();
    expect(JSON.parse(socket.sent[1]!)).toMatchObject({ type: "connect", requestId: "attempt" });
    expect(state.pending).toEqual([{ requestId: "attempt", peripheral: "1" }]);

    listeners.get("message")?.({ data: JSON.stringify({ type: "bye" }) });
    expect(frames).toEqual([{ type: "bye" }]);

    // Malformed / non-conforming JSON frames must be dropped before reaching the reducer.
    for (const bad of [
      "null",
      "42",
      "[]",
      JSON.stringify({}),
      JSON.stringify({ type: "unknownFrame" }),
      JSON.stringify({ type: "hello" }),
      JSON.stringify({
        type: "hello",
        protocolVersion: PROTOCOL_VERSION,
        contractVersion: 1,
        backend: "apple",
        platform: "apple",
        adapter: { state: "poweredOn", scanAuthorization: "authorized", connectionAuthorization: "authorized", name: null },
        clientId: "c1",
        scan: { state: "active" },
        connections: [],
        subscriptions: [],
      }),
      JSON.stringify({
        type: "hello",
        protocolVersion: PROTOCOL_VERSION,
        contractVersion: 1,
        backend: "apple",
        platform: "apple",
        adapter: { state: "poweredOn", scanAuthorization: "authorized", connectionAuthorization: "authorized", name: null },
        clientId: "c1",
        scan: { state: "idle" },
        connections: [],
        subscriptions: [null],
      }),
      JSON.stringify({ type: "gatt", connection: "1", session: "1", services: [null] }),
      JSON.stringify({ type: "devices", kind: "connected", devices: [null] }),
      JSON.stringify({
        type: "adapter",
        adapter: { state: "poweredOn", scanAuthorization: {}, connectionAuthorization: "authorized", name: null },
      }),
      JSON.stringify({ type: "event", peripheral: 123 }),
      JSON.stringify({
        type: "error",
        category: "protocol",
        domain: "input",
        code: "spoof",
        message: "bad",
        lostGattObservation: true,
      }),
      JSON.stringify({ type: "bye", connection: { toString: null, valueOf: null } }),
      JSON.stringify({ type: "bye", connection: "1" }),
      JSON.stringify({ type: "disconnected", connection: "1", session: "999" }),
      JSON.stringify({ type: "error", code: "missing.fields" }),
    ]) {
      listeners.get("message")?.({ data: bad });
    }
    expect(frames).toEqual([{ type: "bye" }]);

    // Prototype-property connection ids must never resolve Object.prototype methods or mutate __proto__ in apply().
    const protoState = apply(initialState(), {
      type: "gatt",
      connection: "toString",
      session: "1",
      services: [],
    });
    expect(Object.prototype.hasOwnProperty.call(protoState.connections, "toString")).toBe(true);
    expect(protoState.connections["toString"]?.gattSession).toBe("1");

    const connectedProto = apply(initialState(), {
      type: "connected",
      connection: "toString",
    });
    expect(Object.prototype.hasOwnProperty.call(connectedProto.connections, "toString")).toBe(true);
    expect(connectedProto.connections["toString"]?.services).toEqual([]);

    const helloProto = apply(initialState(), {
      ...startView,
      type: "hello",
      protocolVersion: PROTOCOL_VERSION,
      backend: "fake",
      clientId: "test",
      connections: ["__proto__"],
      subscriptions: [{ connection: "__proto__", session: "1", characteristic: "__proto__", subscription: "1" }],
    });
    expect(Object.getPrototypeOf(helloProto.connections)).toBe(Object.prototype);
    expect(Object.prototype.hasOwnProperty.call(helloProto.connections, "__proto__")).toBe(true);
    expect(Object.prototype.hasOwnProperty.call(helloProto.connections["__proto__"]!.subscriptions, "__proto__")).toBe(true);

    // Invalid subprotocol tokens must not throw synchronously and must close asynchronously.
    const badClose = vi.fn();
    const badTransport = webSocketTransport("bad token\r\n", {
      onOpen: vi.fn(),
      onFrame: vi.fn(),
      onClose: badClose,
    });
    expect(badClose).not.toHaveBeenCalled();
    expect(badTransport.send({ type: "status" })).toBe(false);
    await Promise.resolve();
    expect(badClose).toHaveBeenCalledWith(false);
    vi.unstubAllGlobals();
  });
});
