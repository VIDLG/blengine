import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { PROTOCOL_VERSION, buildScanFilters, parseHexBytes } from "@/protocol";

/**
 * The wire revision is the one thing this page cannot import: `ts-rs` generates *types*, and a
 * Rust `const` has no TypeScript counterpart. So it is a literal here — held equal to the Rust
 * one by this test rather than by memory.
 */
const RUST_PROTOCOL = fileURLToPath(
  new URL("../../../crates/bleng-protocol/src/lib.rs", import.meta.url),
);

describe("the wire revision", () => {
  it("is the version the Rust protocol declares", () => {
    const source = readFileSync(RUST_PROTOCOL, "utf8");
    const declared = /pub const PROTOCOL_VERSION: u32 = (\d+);/.exec(source)?.[1];
    expect(declared).toBeDefined();
    expect(PROTOCOL_VERSION).toBe(Number(declared));
  });
});

/** The fully populated shape: every wire field is written out, none of them is a predicate. */
const NO_PREDICATES = {
  service_uuids: [],
  name_prefix: null,
  exact_name: null,
  min_rssi: null,
  company_id: null,
  manufacturer_data: null,
  allow_duplicates: false,
};

describe("buildScanFilters", () => {
  it("turns a blank form into the unfiltered scan", () => {
    expect(
      buildScanFilters({ service: "", namePrefix: "", minRssi: "", duplicates: false }),
    ).toEqual({ filters: NO_PREDICATES });
    // Whitespace is not a filter either.
    expect(
      buildScanFilters({ service: "  ", namePrefix: " ", minRssi: " ", duplicates: false }),
    ).toEqual({ filters: NO_PREDICATES });
  });

  it("forwards the fields the person filled in", () => {
    expect(
      buildScanFilters({
        service: " 1815 ",
        namePrefix: "BleHub",
        minRssi: "-70",
        duplicates: true,
      }),
    ).toEqual({
      filters: {
        ...NO_PREDICATES,
        service_uuids: ["1815"],
        name_prefix: "BleHub",
        min_rssi: -70,
        allow_duplicates: true,
      },
    });
  });

  it("refuses an unusable RSSI instead of dropping it", () => {
    const result = buildScanFilters({
      service: "",
      namePrefix: "",
      minRssi: "-7x",
      duplicates: false,
    });
    expect("error" in result).toBe(true);
    if ("error" in result) {
      expect(result.error).toContain("whole number");
    }
  });
});

describe("parseHexBytes", () => {
  it("accepts spaced, colon and dash separated hex", () => {
    expect(Array.from(parseHexBytes("68 65 6c 6c 6f") ?? [])).toEqual([
      0x68, 0x65, 0x6c, 0x6c, 0x6f,
    ]);
    expect(Array.from(parseHexBytes("68:65-6C") ?? [])).toEqual([0x68, 0x65, 0x6c]);
  });

  it("refuses empty, odd and non-hex input instead of guessing", () => {
    expect(parseHexBytes("")).toBeNull();
    expect(parseHexBytes("   ")).toBeNull();
    expect(parseHexBytes("6")).toBeNull();
    expect(parseHexBytes("zz")).toBeNull();
    expect(parseHexBytes("6 8 6")).toBeNull();
  });
});
