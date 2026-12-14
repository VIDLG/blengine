import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { MAX_REQUEST_ID_BYTES, PROTOCOL_VERSION, buildScanFilters, parseCompanyId, parseHexBytes } from "@/protocol";

/**
 * Wire constants cannot be imported: `ts-rs` generates *types*, and a
 * Rust `const` has no TypeScript counterpart. So it is a literal here — held equal to the Rust
 * one by this test rather than by memory.
 */
const RUST_PROTOCOL = fileURLToPath(
  new URL("../../../crates/bleng-wire/src/lib.rs", import.meta.url),
);

describe("the wire revision", () => {
  it("is the version the Rust protocol declares", () => {
    const source = readFileSync(RUST_PROTOCOL, "utf8");
    const declared = /pub const PROTOCOL_VERSION: u32 = (\d+);/.exec(source)?.[1];
    expect(declared).toBeDefined();
    expect(PROTOCOL_VERSION).toBe(Number(declared));
    const limit = /pub const MAX_REQUEST_ID_BYTES: usize = (\d+);/.exec(source)?.[1];
    expect(MAX_REQUEST_ID_BYTES).toBe(Number(limit));
  });
});

/** The fully populated shape: every wire field is written out, none of them is a predicate. */
const NO_PREDICATES = {
  serviceUuids: [],
  namePrefix: null,
  exactName: null,
  minRssi: null,
  companyId: null,
  manufacturerData: null,
  android: null,
  allowDuplicates: false,
};

describe("buildScanFilters", () => {
  it("turns a blank form into the unfiltered scan", () => {
    expect(
      buildScanFilters({
        service: "",
        namePrefix: "",
        minRssi: "",
        companyId: "",
        duplicates: false,
      }),
    ).toEqual({ filters: NO_PREDICATES });
    // Whitespace is not a filter either.
    expect(
      buildScanFilters({
        service: "  ",
        namePrefix: " ",
        minRssi: " ",
        companyId: "  ",
        duplicates: false,
      }),
    ).toEqual({ filters: NO_PREDICATES });
  });

  it("forwards the fields the person filled in", () => {
    expect(
      buildScanFilters({
        service: " 1815 ",
        namePrefix: "Sensor",
        minRssi: "-70",
        companyId: "76",
        duplicates: true,
      }),
    ).toEqual({
      filters: {
        ...NO_PREDICATES,
        serviceUuids: ["1815"],
        namePrefix: "Sensor",
        minRssi: -70,
        companyId: 0x004c,
        allowDuplicates: true,
      },
    });
  });

  it("refuses an unusable RSSI instead of dropping it", () => {
    for (const invalid of ["-7x", "-32769", "32768", "999999"]) {
      const result = buildScanFilters({
        service: "",
        namePrefix: "",
        minRssi: invalid,
        companyId: "",
        duplicates: false,
      });
      expect("error" in result, `${invalid} should be rejected`).toBe(true);
      if ("error" in result) {
        expect(result.error).toContain("whole number");
      }
    }
    expect(
      buildScanFilters({
        service: "",
        namePrefix: "",
        minRssi: "-32768",
        companyId: "",
        duplicates: false,
      }),
    ).toEqual({ filters: { ...NO_PREDICATES, minRssi: -32768 } });
    expect(
      buildScanFilters({
        service: "",
        namePrefix: "",
        minRssi: "32767",
        companyId: "",
        duplicates: false,
      }),
    ).toEqual({ filters: { ...NO_PREDICATES, minRssi: 32767 } });
  });

  it("refuses a company id it cannot mean instead of truncating it", () => {
    const result = buildScanFilters({
      service: "",
      namePrefix: "",
      minRssi: "",
      companyId: "65536",
      duplicates: false,
    });
    expect("error" in result).toBe(true);
    if ("error" in result) {
      expect(result.error).toContain("0-65535");
    }
  });
});

describe("parseCompanyId", () => {
  it("accepts decimal and 0x hex, and reads a blank field as no predicate", () => {
    expect(parseCompanyId("")).toBeNull();
    expect(parseCompanyId(" 76 ")).toBe(0x004c);
    expect(parseCompanyId("0x4C")).toBe(0x004c);
    expect(parseCompanyId("0xffff")).toBe(0xffff);
  });

  it("rejects values that are not a 16-bit company id", () => {
    expect(parseCompanyId("0x10000")).toBe("invalid");
    expect(parseCompanyId("65536")).toBe("invalid");
    expect(parseCompanyId("-1")).toBe("invalid");
    expect(parseCompanyId("0x")).toBe("invalid");
    expect(parseCompanyId("12ab")).toBe("invalid");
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
