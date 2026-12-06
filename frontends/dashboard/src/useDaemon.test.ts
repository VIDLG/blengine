import { describe, expect, it } from "vitest";
import type { GattService, ServerFrame } from "@/protocol";
import { apply, initialState, type DaemonState } from "@/useDaemon";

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
        protocolVersion: 10,
        contractVersion: 7,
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

    expect(state.host).toEqual({ client: "c1", platform: "test", contract: 7 });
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
      { type: "notification", connection: "4", session: "5", characteristic: "2", value: "bm90aWZ5" },
      { type: "unsubscribed", subscription: "6" },
    ]);
    expect(view(state, "4").services).toHaveLength(1);
    expect(view(state, "4").values["c2"]).toBe('"notify" (6e 6f 74 69 66 79)');
    expect(view(state, "4").subscriptions).toEqual({});
  });

  it("restores the connection and subscription a reattached lease still owns", () => {
    const state = fold([
      {
        type: "hello",
        protocolVersion: 10,
        contractVersion: 7,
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
    expect(state.note).toContain("reattached");
    // The topology itself is a machine fact: it must be re-discovered, not guessed.
    expect(view(state, "4").services).toEqual([]);
  });

  it("clears stale characteristic values on a cache refresh but keeps link facts", () => {
    const state = fold([
      { type: "connected", connection: "4" },
      { type: "rssi", connection: "4", rssi: -50 },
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
  it("keeps waiting after an accepted cancel, then clears on the terminal", () => {
    let state: DaemonState = { ...initialState(), pending: "connect" };
    state = apply(state, { type: "cancelResult", operation: "connect", outcome: "requested" });
    // The platform accepted the request; the operation's own terminal is still coming, so
    // the Cancel control must not disappear and pretend the wait is over.
    expect(state.pending).toBe("connect");
    state = apply(state, {
      type: "error",
      category: "host",
      domain: "operation",
      code: "bleng.cancelled",
      message: "Cancelled",
    });
    expect(state.pending).toBeNull();
  });

  it("clears pending when the cancel found nothing to stop", () => {
    const pending: DaemonState = { ...initialState(), pending: "connect" };
    const state = apply(pending, {
      type: "cancelResult",
      operation: null,
      outcome: "notInFlight",
    });
    expect(state.pending).toBeNull();
    expect(state.log.at(-1)?.text).toContain("nothing was in flight");
  });
});
