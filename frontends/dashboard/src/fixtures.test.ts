import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

import { PROTOCOL_VERSION, isServerFrame, type ClientRequest, type ServerFrame } from "@/protocol";
import { apply, initialState } from "@/useDaemon";

/**
 * The TypeScript half of the wire contract.
 *
 * `crates/bleng-wire/fixtures/{request,frame}/*.json` are the shared bytes: the Rust side
 * parses them in `crates/bleng-wire/tests/fixtures.rs`, and here the **real reducer** (and
 * the invariants the other language relies on) reads the very same files. Round-tripping one
 * language against itself cannot catch a disagreement; this can.
 *
 * A fixture with no expectation below fails the suite on purpose: adding a wire sample means
 * stating what the other side should see, not just dropping a file in a directory.
 */

const ROOT = fileURLToPath(
  new URL("../../../crates/bleng-wire/fixtures/", import.meta.url),
);

const ID_FIELDS = new Set([
  "peripheral",
  "connection",
  "session",
  "characteristic",
  "descriptor",
  "subscription",
  "id",
]);

const BASE64 = /^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/;

function fixtureNames(kind: "request" | "frame"): string[] {
  return readdirSync(`${ROOT}${kind}`)
    .filter((name) => name.endsWith(".json"))
    .sort();
}

function fixture(kind: "request" | "frame", name: string): unknown {
  return JSON.parse(readFileSync(`${ROOT}${kind}/${name}`, "utf8"));
}

/** The invariants a JavaScript reader depends on: ids are strings, bytes are canonical base64. */
function walk(value: unknown, path: string): void {
  if (Array.isArray(value)) {
    value.forEach((item, index) => walk(item, `${path}[${index}]`));
    return;
  }
  if (value === null || typeof value !== "object") {
    return;
  }
  for (const [key, item] of Object.entries(value as Record<string, unknown>)) {
    const here = `${path}.${key}`;
    if (ID_FIELDS.has(key)) {
      expect(typeof item, `${here} must be a decimal string`).toBe("string");
    }
    if (key === "value" || key === "data") {
      expect(typeof item, `${here} must be a base64 string`).toBe("string");
      expect(BASE64.test(item as string), `${here} must be canonical base64`).toBe(true);
    }
    walk(item, here);
  }
}

describe("the request fixtures", () => {
  const NAMES = fixtureNames("request");

  it("cover the shapes this UI actually sends", () => {
    expect(NAMES).toEqual([
      "cancel.json",
      "connect.json",
      "hello.json",
      "query_devices.json",
      "scan_start.json",
      "subscribe.json",
      "write_characteristic.json",
    ]);
  });

  it.each(NAMES)("%s keeps the wire invariants", (name) => {
    const request = fixture("request", name);
    walk(request, name);
    const parsed = request as ClientRequest;
    expect(typeof parsed.type).toBe("string");
    if (parsed.type === "hello") expect(parsed.protocolVersion).toBe(PROTOCOL_VERSION);
  });

  it("a cancel names the operation it is waiting for", () => {
    const request = fixture("request", "cancel.json") as ClientRequest;
    if (request.type !== "cancel") {
      throw new Error("cancel.json is not a cancel request");
    }
    expect(request.operation).toBe("connect");
  });

  it("carries every filter field in scan_start, so the request is self-describing", () => {
    const request = fixture("request", "scan_start.json") as ClientRequest;
    if (request.type !== "scanStart") {
      throw new Error("scan_start.json is not a scan_start request");
    }
    expect(Object.keys(request.filters).sort()).toEqual([
      "allowDuplicates",
      "android",
      "companyId",
      "exactName",
      "manufacturerData",
      "minRssi",
      "namePrefix",
      "serviceUuids",
    ]);
  });
});

describe("the frame fixtures", () => {
  const NAMES = fixtureNames("frame");

  it("cover the answers this UI renders", () => {
    expect(NAMES).toEqual([
      "adapter.json",
      "advertisement.json",
      "cancel_result.json",
      "error-adapter.json",
      "error.json",
      "gatt.json",
      "hello-active.json",
      "hello-idle.json",
      "mtu.json",
      "notification.json",
      "scan_done.json",
      "scan_done_failed.json",
      "scan_started.json",
    ]);
  });

  it.each(NAMES)("%s keeps the wire invariants", (name) => {
    const frame = fixture("frame", name) as ServerFrame;
    expect(isServerFrame(frame)).toBe(true);
    walk(frame, name);
    if (frame.type === "hello") expect(frame.protocolVersion).toBe(PROTOCOL_VERSION);
  });

  it("accepts only compatible hello frames with canonical backend provenance", () => {
    const hello = fixture("frame", "hello-idle.json") as Record<string, unknown>;
    for (const backend of ["fake", "apple", "android", "custom"]) {
      expect(isServerFrame({ ...hello, backend })).toBe(true);
    }
    for (const backend of [undefined, null, 1, "", "in-memory", "private-recovery-label"]) {
      expect(isServerFrame({ ...hello, backend })).toBe(false);
    }
    expect(isServerFrame({ ...hello, protocolVersion: PROTOCOL_VERSION - 1 })).toBe(false);
  });

  it("hello-active is what a reattached lease sees", () => {
    const state = apply(initialState(), fixture("frame", "hello-active.json") as ServerFrame);
    expect(state.fatal).toBe(false);
    expect(state.host?.backend).toBe("apple");
    expect(state.host?.platform).toBe("apple");
    expect(state.adapter?.state).toBe("poweredOn");
    expect(state.scanning).toBe(true);
    expect(state.scanSession).toBe("7");
    expect(Object.keys(state.connections)).toEqual(["1"]);
  });

  it("hello-idle is what a fresh window sees", () => {
    const state = apply(initialState(), fixture("frame", "hello-idle.json") as ServerFrame);
    expect(state.fatal).toBe(false);
    expect(state.scanning).toBe(false);
    expect(state.scanSession).toBeNull();
    expect(state.host?.backend).toBe("fake");
    expect(state.host?.platform).toBe("test");
  });

  it("only ends the matching scan and keeps its failure separate from other requests", () => {
    const active = apply(initialState(), fixture("frame", "hello-active.json") as ServerFrame);
    const clean = apply(active, fixture("frame", "scan_done.json") as ServerFrame);
    expect(clean).toMatchObject({ scanning: false, scanSession: null, note: "scan finished" });
    const failed = fixture("frame", "scan_done_failed.json") as ServerFrame;
    const platformAdopt = { phase: "pending", platformId: "peer", key: null, detail: null } as const;
    const state = apply({ ...active, platformAdopt }, failed);
    expect(state).toMatchObject({ scanning: false, scanSession: null, platformAdopt, fatal: false });
    expect(state.note).toBe("scan failed: scanner failed [Android code 3]");
    expect(state.log.at(-1)?.text).toContain("session 7 [operation/ble.backend]");
    expect(apply(state, { type: "stopRequested", session: "7" })).toBe(state);
    const newer = apply(active, { type: "scanStarted", session: "8" });
    expect(apply(newer, failed)).toBe(newer);
  });

  it("rejects malformed scan failures before they reach the reducer", () => {
    const done = fixture("frame", "scan_done_failed.json") as Extract<ServerFrame, { type: "scanDone" }>;
    for (const failure of [
      null, "error", {},
      { ...done.failure, domain: "other" },
      { ...done.failure, code: 1 },
      { ...done.failure, message: null },
      { ...done.failure, platform: {} },
      { ...done.failure, platform: { ...done.failure?.platform, platform: "other" } },
    ]) {
      expect(isServerFrame({ ...done, failure })).toBe(false);
    }
  });

  it("an adapter frame replaces the snapshot a window already shows", () => {
    // `AdapterSnapshot` is flattened into the frame, so this also proves the flat shape a Rust host
    // produces is what this reducer reads — no nested `adapter` key.
    const connected = apply(initialState(), fixture("frame", "hello-active.json") as ServerFrame);
    const state = apply(connected, fixture("frame", "adapter.json") as ServerFrame);
    // The dashboard renames the two authorisations for its own table; the wire keeps the long
    // names, and a flattened snapshot is exactly what it reads.
    expect(state.adapter?.state).toBe("poweredOff");
    expect(state.adapter?.scanAuth).toBe("authorized");
    expect(state.adapter?.linkAuth).toBe("notDetermined");
    expect(state.adapter?.name).toBe("Mac mini");
  });

  it("an advertisement becomes the peer the scan list shows", () => {
    const state = apply(initialState(), fixture("frame", "advertisement.json") as ServerFrame);
    expect(state.advertisements).toEqual([
      {
        peripheral: "1",
        name: "RF-Test-A",
        rssi: -51,
        services: ["0000fff0-0000-1000-8000-00805f9b34fb"],
        count: 1,
      },
    ]);
  });

  it("gatt carries the topology with string ids and a fresh session", () => {
    const state = apply(initialState(), fixture("frame", "gatt.json") as ServerFrame);
    const view = state.connections["1"];
    expect(view?.gattSession).toBe("2");
    expect(view?.services).toHaveLength(1);
    expect(view?.services[0]?.characteristics[0]?.descriptors[0]?.id).toBe("3");
  });

  it("mtu renders as link facts, not as a promise about negotiation", () => {
    const connected = apply(initialState(), fixture("frame", "hello-active.json") as ServerFrame);
    const state = apply(connected, fixture("frame", "mtu.json") as ServerFrame);
    expect(state.connections["1"]?.values.mtu).toContain("247");
    expect(state.connections["1"]?.values.mtu).toContain("write 244/244");
  });

  it("a notification value is decoded for the characteristic it belongs to", () => {
    const notification = fixture("frame", "notification.json") as ServerFrame;
    const initial = initialState();
    expect(apply(initial, notification)).toBe(initial);
    const attached = apply(initial, fixture("frame", "hello-active.json") as ServerFrame);
    const state = apply(attached, notification);
    expect(state.connections["1"]?.values.c3).toContain("notify");
  });

  it("a legacy cancel receipt cannot retire a tagged connect", () => {
    const pending = [{ requestId: "new", peripheral: "1" }];
    const state = apply({ ...initialState(), pending }, fixture("frame", "cancel_result.json") as ServerFrame);
    expect(state.pending).toEqual(pending);
    expect(state.log.at(-1)?.text).toContain("cancel");
  });

  it("an adapter error names the boundary and keeps its own code", () => {
    const state = apply(initialState(), fixture("frame", "error-adapter.json") as ServerFrame);
    expect(state.fatal).toBe(false);
    expect(state.log.at(-1)?.text).toContain("adapter/submission/scan_active");
  });

  it("a protocol error is fatal here, which is why the version is checked at hello", () => {
    const state = apply(initialState(), fixture("frame", "error.json") as ServerFrame);
    expect(state.fatal).toBe(true);
    expect(state.log.at(-1)?.text).toContain("protocol");
  });

  it("scan_started names the session the lane will use", () => {
    const state = apply(initialState(), fixture("frame", "scan_started.json") as ServerFrame);
    expect(state.scanning).toBe(true);
    expect(state.scanSession).toBe("7");
  });
});
