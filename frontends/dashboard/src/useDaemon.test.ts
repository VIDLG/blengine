import { describe, expect, it } from "vitest";
import { PROTOCOL_VERSION, type GattService, type ServerFrame } from "@/protocol";
import { apply, initialState, transportLost, type DaemonState } from "@/useDaemon";

const characteristic: GattService["characteristics"][number] = {
  id: "2",
  uuid: "0000fff1-0000-1000-8000-00805f9b34fb",
  properties: {
    readable: true,
    writableWithResponse: true,
    writableWithoutResponse: false,
    notifiable: true,
    indicatable: false,
  },
  descriptors: [{ id: "3", uuid: "00002902-0000-1000-8000-00805f9b34fb" }],
};

const service: GattService = {
  id: "1",
  uuid: "0000fff0-0000-1000-8000-00805f9b34fb",
  primary: true,
  characteristics: [characteristic],
};

function fold(frames: ServerFrame[]) {
  return frames.reduce(apply, initialState());
}

/** One connection's view, or a failure: a frame that silently dropped it would be a bug. */
function view(state: DaemonState, connection: string) {
  const found = state.connections[connection];
  if (!found) {
    throw new Error(`no view for connection ${connection}`);
  }
  return found;
}

describe("daemon frames fold into UI state", () => {
  it("takes host, adapter and scan state from hello", () => {
    const state = fold([
      {
        type: "hello",
        protocolVersion: PROTOCOL_VERSION,
        contractVersion: 7,
        backend: "fake",
        platform: "test",
        adapter: {
          state: "poweredOn",
          scanAuthorization: "authorized",
          connectionAuthorization: "authorized",
          name: "Fake Desktop Adapter",
        },
        clientId: "c1",
        scan: { state: "active", session: "9" },
        connections: [],
        subscriptions: [],
      },
    ]);

    expect(state.host).toEqual({ client: "c1", backend: "fake", platform: "test", contract: 7 });
    expect(state.adapter?.state).toBe("poweredOn");
    expect(state.adapter?.name).toBe("Fake Desktop Adapter");
    expect(state.scanning).toBe(true);
    expect(state.scanSession).toBe("9");
  });

  it("updates the adapter from unsolicited frames", () => {
    const state = fold([
      {
        type: "adapter",
        adapter: {
          state: "poweredOff",
          scanAuthorization: "denied",
          connectionAuthorization: "authorized",
          name: null,
        },
      },
    ]);
    expect(state.adapter).toEqual({
      state: "poweredOff",
      scanAuth: "denied",
      linkAuth: "authorized",
      name: null,
    });
  });

  it("counts repeat advertisements instead of growing the list", () => {
    const advertisement: ServerFrame = {
      type: "event",
      peripheral: "1",
      rssi: -50,
      name: "FakePeripheral",
      services: ["0000fff0-0000-1000-8000-00805f9b34fb"],
      manufacturerData: [],
      serviceData: [],
      connectable: null,
    };
    const state = fold([advertisement, advertisement, advertisement]);
    expect(state.advertisements).toHaveLength(1);
    expect(state.advertisements[0]?.count).toBe(3);
  });

  it("tracks a subscription and its value", () => {
    const state = fold([
      { type: "connected", connection: "4" },
      { type: "gatt", connection: "4", session: "5", services: [service] },
      {
        type: "subscribed",
        connection: "4",
        session: "5",
        characteristic: "2",
        subscription: "6",
        actualMode: "notification",
      },
      { type: "notification", connection: "4", session: "5", characteristic: "2", subscription: "6", value: "bm90aWZ5" },
      { type: "unsubscribed", subscription: "6" },
    ]);
    expect(view(state, "4").services).toHaveLength(1);
    expect(view(state, "4").values["c2"]).toBe('"notify" (6e 6f 74 69 66 79)');
    expect(view(state, "4").subscriptions).toEqual({});
  });

  it("reports one unsubscribe whether the disabled end or the command receipt arrives first", () => {
    const live = fold([
      { type: "connected", connection: "4" },
      { type: "gatt", connection: "4", session: "5", services: [service] },
      { type: "subscribed", connection: "4", session: "5", characteristic: "2", subscription: "6", actualMode: null },
    ]);
    const end = { type: "notificationEnded", subscription: "6", reason: "disabled" } as const;
    const receipt = { type: "unsubscribed", subscription: "6" } as const;
    for (const [first, last] of [[end, receipt], [receipt, end]] as const) {
      const done = apply(live, first);
      expect(view(done, "4").subscriptions).toEqual({});
      expect(done.log.at(-1)?.text).toBe("unsubscribed 6");
      expect(apply(done, last)).toBe(done);
    }
  });

  it("ignores a draining subscription after resubscribing to the same attribute", () => {
    const target = { connection: "4", session: "5", characteristic: "2" };
    const live = fold([
      { type: "connected", connection: "4" },
      { type: "gatt", connection: "4", session: "5", services: [service] },
      { type: "subscribed", ...target, subscription: "6", actualMode: null },
      { type: "unsubscribed", subscription: "6" },
      { type: "subscribed", ...target, subscription: "7", actualMode: null },
      { type: "notification", ...target, subscription: "7", value: "bm90aWZ5" },
    ]);
    expect(view(live, "4").values.c2).toContain("notify");
    expect(apply(live, { type: "subscribed", ...target, subscription: "6", actualMode: null })).toBe(live);
    expect(apply(live, { type: "notification", ...target, subscription: "6", value: "AQ==" })).toBe(live);
  });

  it("isolates values and subscriptions across rediscovery even when attribute ids repeat", () => {
    const old = { connection: "4", session: "5", characteristic: "2" };
    const state = fold([
      { type: "connected", connection: "4" },
      { type: "gatt", connection: "4", session: "5", services: [service] },
      { type: "subscribed", ...old, subscription: "6", actualMode: null },
      { type: "notification", ...old, subscription: "6", value: "AQ==" },
      { type: "descriptorRead", ...old, descriptor: "3", value: "AQ==" },
      { type: "rssi", connection: "4", rssi: -50 },
      { type: "gatt", connection: "4", session: "7", services: [service] },
    ]);
    expect(view(state, "4").values).toEqual({ rssi: "-50 dBm" });
    expect(view(state, "4").subscriptions).toEqual({});
    const live = apply(state, { type: "subscribed", ...old, session: "7", subscription: "8", actualMode: null });
    for (const late of [
      { type: "subscribed", ...old, subscription: "6", actualMode: null },
      { type: "read", ...old, value: "AQ==" },
      { type: "notification", ...old, subscription: "6", value: "AQ==" },
      { type: "descriptorRead", ...old, descriptor: "3", value: "AQ==" },
      { type: "written", ...old },
      { type: "descriptorWritten", ...old, descriptor: "3" },
    ] as const) {
      expect(apply(live, late)).toBe(live);
    }
    const ended = apply(live, { type: "notificationEnded", subscription: "6", reason: "gattInvalidated" });
    expect(ended).toBe(live);
    expect(view(ended, "4").subscriptions).toEqual({ "2": "8" });
    expect(view(ended, "4").gattSession).toBe("7");
    const invalid = apply(ended, { type: "notificationEnded", subscription: "8", reason: "gattInvalidated" });
    expect(view(invalid, "4").gattSession).toBeNull();
    expect(view(invalid, "4").services).toEqual([]);
    expect(view(invalid, "4").values).toEqual({ rssi: "-50 dBm" });
    expect(apply(invalid, { type: "notification", ...old, session: "7", subscription: "8", value: "AQ==" })).toBe(invalid);
  });

  it("invalidates only the addressed live database without requiring a subscription", () => {
    const connection = "18446744073709551615";
    const session = "9007199254740993";
    const target = { connection, session, characteristic: "2" };
    const topology: ServerFrame = { type: "gatt", connection, session, services: [service] };
    const invalidated = { type: "gattInvalidated", connection, session } as const;
    const live = fold([
      { type: "connected", connection: "1" },
      { type: "gatt", connection: "1", session: "4", services: [service] },
      { type: "connected", connection },
      topology,
      { type: "rssi", connection, rssi: -47 },
      { type: "bondState", connection, state: "bonded" },
      { type: "read", ...target, value: "AQ==" },
      { type: "descriptorRead", ...target, descriptor: "3", value: "Ag==" },
    ]);
    for (const stale of [
      { ...invalidated, connection: "1" },
      { ...invalidated, connection: "2" },
      { ...invalidated, session: "9007199254740992" },
      { ...invalidated, session: "9007199254740994" },
    ]) expect(apply(live, stale)).toBe(live);

    const cleared = apply(live, invalidated);
    expect(cleared.activeConnection).toBe(connection);
    expect(cleared.linkEnds).toBe(0);
    expect(view(cleared, "1")).toBe(view(live, "1"));
    expect(view(cleared, connection)).toMatchObject({ gattSession: null, services: [], subscriptions: {} });
    expect(view(cleared, connection).values).toEqual({ rssi: "-47 dBm", bond: "bonded" });
    expect(apply(cleared, topology)).toBe(cleared);
    expect(apply(cleared, invalidated)).toBe(cleared);
    expect(apply(cleared, { type: "gattCacheRefreshed", connection })).toBe(cleared);
    expect(apply(cleared, { type: "read", ...target, value: "AQ==" })).toBe(cleared);
    const next = apply(cleared, { ...topology, session: "9007199254740994" });
    expect(view(next, connection).services).toEqual([service]);
    expect(apply(next, invalidated)).toBe(next);
  });

  it("handles retained invalidation and subscription termination in either order on reattach", () => {
    const target = { connection: "4", session: "5", characteristic: "2", subscription: "6" };
    const hello: ServerFrame = {
      type: "hello", protocolVersion: PROTOCOL_VERSION, contractVersion: 7, backend: "fake", platform: "test",
      adapter: { state: "poweredOn", scanAuthorization: "authorized", connectionAuthorization: "authorized", name: null },
      clientId: "c1", scan: { state: "idle" }, connections: ["4"], subscriptions: [target],
    };
    const live = fold([hello, { type: "notification", ...target, value: "AQ==" }]);
    const invalidated = { type: "gattInvalidated", connection: "4", session: "5" } as const;
    const terminal = { type: "notificationEnded", subscription: "6", reason: "gattInvalidated" } as const;
    for (const [first, second] of [[invalidated, terminal], [terminal, invalidated]] as const) {
      const cleared = apply(live, first);
      expect(apply(cleared, second)).toBe(cleared);
      expect(view(apply(cleared, hello), "4")).toMatchObject({ gattSession: null, subscriptions: {}, values: {} });
      const ended = apply(cleared, { type: "connectionEnded", connection: "4", reason: "unrequested", message: null });
      expect(ended.linkEnds).toBe(1);
      expect(apply(ended, invalidated)).toBe(ended);
    }
  });

  it("orders GATT sessions exactly per link and remembers invalidation across refreshes", () => {
    const connection = "18446744073709551615";
    const old = "18446744073709551613";
    const session = "18446744073709551614";
    const topology: ServerFrame = { type: "gatt", connection, session, services: [service] };
    const live = fold([
      { type: "connected", connection },
      topology,
      { type: "read", connection, session, characteristic: "2", value: "AQ==" },
      { type: "connected", connection: "4" },
      { type: "gatt", connection: "4", session: "9", services: [] },
      { type: "gatt", connection: "4", session: "10", services: [service] },
    ]);
    expect(apply(live, { ...topology, session: old, services: [] })).toBe(live);
    expect(view(apply(live, { type: "connected", connection }), connection)).toEqual(view(live, connection));
    const refresh = { type: "gattCacheRefreshed", connection } as const;
    const cleared = apply(apply(live, refresh), refresh);
    for (const late of [old, session]) {
      expect(apply(cleared, { ...topology, session: late, services: [] })).toBe(cleared);
    }
    const next = apply(cleared, { ...topology, session: "18446744073709551615" });
    expect(view(next, connection).gattSession).toBe("18446744073709551615");
    expect(view(next, "4").gattSession).toBe("10");
    expect(apply(next, { type: "gatt", connection: "4", session: "9", services: [] })).toBe(next);
  });

  it("honors a restored session without letting stale snapshots undo a newer session or its invalidation", () => {
    const record = { connection: "4", session: "10", characteristic: "2", subscription: "11" };
    const hello: Extract<ServerFrame, { type: "hello" }> = {
      type: "hello", protocolVersion: PROTOCOL_VERSION, contractVersion: 7, backend: "fake", platform: "test",
      adapter: { state: "poweredOn", scanAuthorization: "authorized", connectionAuthorization: "authorized", name: null },
      clientId: "c1", scan: { state: "idle" }, connections: ["4"], subscriptions: [record],
    };
    const gatt: ServerFrame = { type: "gatt", connection: "4", session: "10", services: [service] };
    const live = fold([hello, gatt]);
    expect(view(live, "4").services).toEqual([service]);
    expect(view(live, "4").subscriptions).toEqual({ "2": "11" });
    const stale = apply(live, { ...hello, subscriptions: [{ ...record, session: "9", subscription: "8" }] });
    expect(view(stale, "4")).toEqual(view(live, "4"));
    const ended = apply(live, { type: "notificationEnded", subscription: "11", reason: "gattInvalidated" });
    expect(apply(ended, gatt)).toBe(ended);
    expect(view(apply(ended, hello), "4").gattSession).toBeNull();
    const restored = apply(ended, { ...hello, subscriptions: [{ ...record, session: "12", subscription: "13" }] });
    expect(view(restored, "4").gattSession).toBe("12");
    expect(view(restored, "4").subscriptions).toEqual({ "2": "13" });
    const missing = apply(restored, { ...hello, connections: [], subscriptions: [] });
    expect(apply(missing, gatt)).toBe(missing);
    expect(view(apply(missing, hello), "4").gattSession).toBe("10");
  });

  it("restores the connection and subscription a reattached lease still owns", () => {
    const state = fold([
      {
        type: "hello",
        protocolVersion: PROTOCOL_VERSION,
        contractVersion: 7,
        backend: "fake",
        platform: "test",
        adapter: {
          state: "poweredOn",
          scanAuthorization: "authorized",
          connectionAuthorization: "authorized",
          name: null,
        },
        clientId: "c1",
        scan: { state: "idle" },
        connections: ["4"],
        subscriptions: [
          { connection: "4", session: "5", characteristic: "2", subscription: "6" },
        ],
      },
    ]);

    expect(state.activeConnection).toBe("4");
    expect(view(state, "4").subscriptions).toEqual({ "2": "6" });
    expect(view(state, "4").gattSession).toBe("5");
    const refreshed = apply(state, {
      type: "hello", protocolVersion: PROTOCOL_VERSION, contractVersion: 7, backend: "fake", platform: "test",
      adapter: { state: "poweredOn", scanAuthorization: "authorized", connectionAuthorization: "authorized", name: null },
      clientId: "c1", scan: { state: "idle" }, connections: ["4"], subscriptions: [],
    });
    expect(view(refreshed, "4").subscriptions).toEqual({});
    expect(state.note).toContain("reattached");
    // The topology itself is a machine fact: it must be re-discovered, not guessed.
    expect(view(state, "4").services).toEqual([]);
  });

  it("clears stale characteristic values on a cache refresh but keeps link facts", () => {
    const state = fold([
      { type: "connected", connection: "4" },
      { type: "rssi", connection: "4", rssi: -50 },
      { type: "gatt", connection: "4", session: "5", services: [service] },
      { type: "read", connection: "4", session: "5", characteristic: "2", value: "aGVsbG8=" },
      { type: "gattCacheRefreshed", connection: "4" },
    ]);
    expect(view(state, "4").values["c2"]).toBeUndefined();
    expect(view(state, "4").values["rssi"]).toBe("-50 dBm");
  });

  it("clears the stale topology when the gatt cache is refreshed", () => {
    const state = fold([
      { type: "connected", connection: "4" },
      { type: "gatt", connection: "4", session: "5", services: [service] },
      {
        type: "subscribed",
        connection: "4",
        session: "5",
        characteristic: "2",
        subscription: "6",
        actualMode: null,
      },
      { type: "gattCacheRefreshed", connection: "4" },
    ]);
    expect(state.activeConnection).toBe("4");
    expect(view(state, "4").gattSession).toBeNull();
    expect(view(state, "4").services).toEqual([]);
    expect(view(state, "4").subscriptions).toEqual({});
  });

  it("drops the connection on a passive end", () => {
    const state = fold([
      { type: "connected", connection: "4" },
      { type: "connectionEnded", connection: "4", reason: "unrequested", message: null },
    ]);
    expect(state.connections["4"]).toBeUndefined();
    expect(state.activeConnection).toBeNull();
    // Repeated-end scenes wait on this counter: it is the only per-cycle fact left once the
    // connection row is gone from the page.
    expect(state.linkEnds).toBe(1);
  });

  it("drops every late connection result after either end, including after many later links", () => {
    const connection = "4";
    const attribute = { connection, session: "5", characteristic: "2" };
    const late: ServerFrame[] = [
      { type: "gatt", connection, session: "6", services: [service] },
      { type: "gattCacheRefreshed", connection },
      { type: "rssi", connection, rssi: -55 },
      { type: "mtu", connection, mtu: 247, maximumWriteWithResponse: null, maximumWriteWithoutResponse: null },
      { type: "prioritySet", connection, priority: "high" },
      { type: "bondState", connection, state: "bonded" },
      { type: "written", ...attribute },
      { type: "descriptorWritten", ...attribute, descriptor: "3" },
      { type: "subscribed", ...attribute, subscription: "7", actualMode: null },
      { type: "notification", ...attribute, subscription: "7", value: "AQ==" },
      { type: "notificationEnded", subscription: "7", reason: "gattInvalidated" },
      { type: "unsubscribed", subscription: "7" },
    ];
    const live = fold([
      { type: "connected", connection },
      { type: "gatt", connection, session: "5", services: [service] },
    ]);
    for (const end of [
      { type: "disconnected", connection },
      { type: "connectionEnded", connection, reason: "unrequested", message: null },
    ] as const) {
      let ended = apply(live, end);
      for (const frame of late) expect(apply(ended, frame)).toBe(ended);
      for (let i = 10; i < 300; i++) {
        ended = apply(ended, { type: "connected", connection: String(i) });
        ended = apply(ended, { type: "disconnected", connection: String(i) });
      }
      expect(ended.connections).toEqual({});
      for (const frame of late) expect(apply(ended, frame)).toBe(ended);
    }
  });

  it("counts a requested end on the same counter", () => {
    const state = fold([
      { type: "connected", connection: "4" },
      { type: "disconnected", connection: "4" },
      { type: "connected", connection: "9" },
      { type: "connectionEnded", connection: "9", reason: "unrequested", message: null },
    ]);
    expect(state.linkEnds).toBe(2);
  });

  it("applies one end once when both carriers name it", () => {
    // The Tauri bridge reports the operator end as a retained `connection_end`; the daemon
    // reports the same fact as `disconnected` and suppresses the end. Whichever lands first is
    // the one fact, so the counter and the log must not see two.
    const state = fold([
      { type: "connected", connection: "4" },
      { type: "connectionEnded", connection: "4", reason: "requested", message: null },
      { type: "disconnected", connection: "4" },
    ]);
    expect(state.linkEnds).toBe(1);
    // One requested end has one wording whichever carrier reported it, so a plan can wait on it.
    expect(state.log.map((line) => line.text)).toEqual([
      "connected: 4",
      "disconnected: 4",
    ]);
  });

  it("ignores a retained end for a link this page does not show", () => {
    const state = fold([
      { type: "connectionEnded", connection: "9", reason: "unrequested", message: null },
    ]);
    expect(state.linkEnds).toBe(0);
    expect(state.log).toEqual([]);
  });

  it("keeps one view per connection and shows the newest one", () => {
    const state = fold([
      { type: "connected", connection: "4" },
      { type: "gatt", connection: "4", session: "5", services: [service] },
      { type: "connected", connection: "7" },
      { type: "gatt", connection: "7", session: "8", services: [] },
      { type: "read", connection: "7", session: "8", characteristic: "2", value: "aGVsbG8=" },
    ]);

    // The daemon owns both links; the page keeps them apart instead of overwriting one
    // connection's topology and values with another's.
    expect(Object.keys(state.connections).sort()).toEqual(["4", "7"]);
    expect(state.activeConnection).toBe("7");
    expect(view(state, "4").services).toHaveLength(1);
    expect(view(state, "4").values["c2"]).toBeUndefined();
    expect(view(state, "7").services).toEqual([]);
    expect(view(state, "7").values["c2"]).toBe('"hello" (68 65 6c 6c 6f)');

    // Ending one link leaves the other alone, and the view choice moves to it.
    const after = apply(state, {
      type: "connectionEnded",
      connection: "7",
      reason: "unrequested",
      message: null,
    });
    expect(Object.keys(after.connections)).toEqual(["4"]);
    expect(after.activeConnection).toBe("4");
  });

  it("retires all live state on bye without inventing individual link ends", () => {
    const live = fold([
      { type: "connected", connection: "1" },
      { type: "disconnected", connection: "1" },
      { type: "connected", connection: "4" },
      { type: "gatt", connection: "4", session: "5", services: [service] },
      { type: "scanStarted", session: "6" },
    ]);
    const stopped = apply({ ...live, pending: [{ requestId: "p", peripheral: "9" }] }, { type: "bye" });
    expect(stopped).toMatchObject({
      fatal: true, phase: "stopped", activeConnection: null, pending: [], scanning: false, scanSession: null,
      linkEnds: 1,
    });
    expect(stopped.connections).toEqual({});
    expect(stopped.log.at(-1)?.text).toBe("bye");
    expect(apply(stopped, { type: "connected", connection: "9" })).toBe(stopped);
    expect(apply(stopped, { type: "gattInvalidated", connection: "4", session: "5" })).toBe(stopped);
  });

  it("treats protocol errors as fatal and host errors as recoverable", () => {
    const hostError = fold([
      { type: "error", category: "host", domain: "operation", code: "not_supported", message: "not supported" },
    ]);
    expect(hostError.fatal).toBe(false);
    const protocolError = fold([
      { type: "error", category: "protocol", domain: "input", code: "protocol", message: "bad version" },
    ]);
    expect(protocolError.fatal).toBe(true);
  });

  it("renders an absent mtu as unknown, never as zero", () => {
    const state = fold([
      {
        type: "mtu",
        connection: "4",
        mtu: null,
        maximumWriteWithResponse: null,
        maximumWriteWithoutResponse: null,
      },
    ]);
    expect(view(state, "4").values["mtu"]).toBe("mtu unknown (write unknown/unknown)");
  });

  it("renders connection PHY updates onto the link view", () => {
    const state = fold([
      {
        type: "phy",
        connection: "4",
        txPhy: "le2m",
        rxPhy: "le2m",
      },
    ]);
    expect(view(state, "4").values["phy"]).toBe("phy le2m/le2m");
  });
});

describe("transport loss and lease reattachment", () => {
  const hello: Extract<ServerFrame, { type: "hello" }> = {
    type: "hello", protocolVersion: PROTOCOL_VERSION, contractVersion: 7, backend: "fake", platform: "test",
    adapter: { state: "poweredOn", scanAuthorization: "authorized", connectionAuthorization: "authorized", name: null },
    clientId: "c1", scan: { state: "idle" }, connections: ["4"], subscriptions: [],
  };
  const target = { connection: "4", session: "5", characteristic: "2" };
  const topology: ServerFrame = { type: "gatt", connection: "4", session: "5", services: [service] };
  const read = { type: "read", ...target, value: "AQ==" } as const;

  it("discards an unverified database when invalidation was missed during grace without subscriptions", () => {
    const live = fold([
      { type: "connected", connection: "1" },
      { type: "disconnected", connection: "1" },
      hello, topology, read,
      { type: "scanStarted", session: "8" },
    ]);
    const lost = transportLost({
      ...live,
      phase: "connected",
      pending: [{ requestId: "a", peripheral: "9" }],
      platformAdopt: { phase: "pending", platformId: "peer", key: null, detail: null },
    });
    expect(lost).toMatchObject({
      phase: "reconnecting", fatal: false, scanning: false, scanSession: null, pending: [],
      platformAdopt: null, activeConnection: null, linkEnds: 1,
    });
    expect(lost.connections).toEqual({});
    expect(lost.log).toBe(live.log);
    expect(apply(lost, topology)).toBe(lost);

    // The same lease and link are still present, but no invalidation frame was delivered.
    const restored = apply(lost, hello);
    expect(restored.activeConnection).toBe("4");
    expect(view(restored, "4")).toEqual({
      connection: "4", gattSession: null, services: [], subscriptions: {}, values: {},
    });
    expect(apply(restored, read)).toBe(restored);
    expect(view(apply(restored, { ...topology, session: "9" }), "4").services).toEqual([service]);
  });

  it("restores a surviving subscription with the same session and accepts new values", () => {
    const record = { ...target, subscription: "6" };
    const snapshot: typeof hello = { ...hello, subscriptions: [record], scan: { state: "active", session: "8" } };
    const live = fold([snapshot, topology, read]);
    const restored = apply(transportLost(live), snapshot);
    expect(restored.scanning).toBe(true);
    expect(restored.scanSession).toBe("8");
    expect(view(restored, "4")).toMatchObject({ gattSession: "5", services: [], subscriptions: { "2": "6" } });
    expect(view(restored, "4").values).toEqual({});
    const updated = apply(restored, { type: "notification", ...record, value: "bm90aWZ5" });
    expect(view(updated, "4").values.c2).toContain("notify");
    expect(updated.linkEnds).toBe(0);
  });

  it("keeps topology, values and pending operations on a status reply on the same transport", () => {
    const live: DaemonState = {
      ...fold([{ type: "connected", connection: "4" }, topology, read]),
      phase: "connected",
      pending: [{ requestId: "a", peripheral: "9" }],
    };
    const status = apply(live, hello);
    expect(view(status, "4")).toEqual(view(live, "4"));
    expect(status.pending).toEqual(live.pending);
    expect(status.note).toBe(live.note);
  });
});

describe("platform adoption state", () => {
  const asked: DaemonState = {
    ...initialState(),
    platformAdopt: { platformId: "AA:BB:CC", phase: "pending", key: null, detail: null },
  };

  it("records a platform resolution as an answer to the identity it asked for", () => {
    const state = apply(asked, { type: "peripheralAdopted", peripheral: "7", source: "platform" });
    expect(state.platformAdopt).toEqual({
      platformId: "AA:BB:CC",
      phase: "answered",
      key: "7",
      detail: null,
    });
    expect(state.log.at(-1)?.text).toContain("adopted platform peer 7");
  });

  it("keeps a local key admission out of the platform record", () => {
    // Both requests answer with the same frame shape, so only the frame's own `source` may decide.
    const state = apply(asked, { type: "peripheralAdopted", peripheral: "7", source: "key" });
    expect(state.platformAdopt).toEqual(asked.platformAdopt);
    expect(state.log.at(-1)?.text).toContain("adopted peripheral 7");
  });

  it("renders the refusal that ended the wait as a failure", () => {
    const state = apply(asked, {
      type: "error",
      category: "host",
      domain: "operation",
      code: "operation/bleng.not_found",
      message: "the platform never allocated this identity",
    });
    expect(state.platformAdopt).toEqual({
      platformId: "AA:BB:CC",
      phase: "failed",
      key: null,
      detail: "the platform never allocated this identity",
    });
  });

  it("does not invent a pending adoption for an error with nothing in flight", () => {
    const state = apply(initialState(), {
      type: "error",
      category: "host",
      domain: "operation",
      code: "not_supported",
      message: "not supported",
    });
    expect(state.platformAdopt).toBeNull();
  });
});

describe("cancellation state", () => {
  const first = { requestId: "a", peripheral: "1" };
  const second = { requestId: "b", peripheral: "2" };
  const both = { ...initialState(), pending: [first, second] };
  const error = {
    type: "error", category: "host", domain: "operation",
    code: "bleng.cancelled", message: "Cancelled",
  } as const;

  it("retires only the matching attempt, even when cancel and terminal race", () => {
    let state = apply(both, {
      type: "cancelResult", requestId: "a", operation: "connect", outcome: "requested",
    });
    expect(state.pending).toEqual([first, second]);
    state = apply(state, { ...error, requestId: "a" });
    expect(state.pending).toEqual([second]);
    state = apply(state, {
      type: "cancelResult", requestId: "a", operation: null, outcome: "notInFlight",
    });
    expect(state.log.at(-1)?.text).toContain("nothing was in flight");
    expect(state.pending).toEqual([second]);
    state = apply(state, { type: "connected", requestId: "b", connection: "9" });
    expect(state.pending).toEqual([]);
    expect(state.activeConnection).toBe("9");
  });

  it("ignores unrelated errors, cancel faults, old replies and other link ends", () => {
    let state = apply(both, error);
    state = apply(state, { ...error, cancelRequestId: "a" });
    state = apply(state, { ...error, requestId: "stale" });
    state = apply(state, { type: "connected", connection: "3" });
    state = apply(state, { type: "connectionEnded", connection: "3", reason: "unrequested", message: null });
    state = apply(state, { type: "cancelResult", requestId: "a", operation: null, outcome: "notInFlight" });
    expect(state.pending).toEqual([first, second]);
    state = apply(state, { type: "connected", requestId: "b", connection: "4" });
    expect(state.pending).toEqual([first]);
  });

  it("keeps the original connect and pending adoption after an ID refusal", () => {
    const platformAdopt = { platformId: "dev", phase: "pending", key: null, detail: null } as const;
    const state = apply({ ...both, platformAdopt }, {
      type: "error",
      category: "request",
      domain: "input",
      code: "duplicate_request_id",
      message: "requestId already in use on this lease",
    });
    expect(state.pending).toEqual([first, second]);
    expect(state.platformAdopt).toEqual(platformAdopt);
    expect(state.fatal).toBe(false);
  });

  it("does not treat a connect failure as a platform adoption refusal", () => {
    const platformAdopt = { platformId: "dev", phase: "pending", key: null, detail: null } as const;
    const state = apply({ ...both, platformAdopt }, { ...error, requestId: "b" });
    expect(state.platformAdopt).toEqual(platformAdopt);
    expect(state.pending).toEqual([first]);
  });

  it("does not treat unrelated delivery or link-scope errors as a platform adoption refusal", () => {
    const platformAdopt = { platformId: "dev", phase: "pending", key: null, detail: null } as const;
    for (const unrelated of [
      { type: "error", category: "adapter", domain: "delivery", code: "delivery.pull_busy", message: "busy" } as const,
      { type: "error", category: "request", domain: "input", code: "no_scan", message: "no scan" } as const,
      { type: "error", category: "request", domain: "input", code: "stale_session", message: "stale" } as const,
    ]) {
      const state = apply({ ...initialState(), platformAdopt }, unrelated);
      expect(state.platformAdopt).toEqual(platformAdopt);
    }
  });
});
