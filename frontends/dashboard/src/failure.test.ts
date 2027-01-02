import { describe, expect, it } from "vitest";

import type { PlatformErrorDetails } from "@blengine/tauri/commands";

import { platformIdentity } from "./failure";

/** One platform record, with only the fields this test cares about overridden. */
function details(overrides: Partial<PlatformErrorDetails>): PlatformErrorDetails {
  return {
    platform: "apple",
    code: null,
    name: null,
    message: null,
    status: null,
    attCode: null,
    ...overrides,
  };
}

describe("the platform identity a log line carries", () => {
  it("is the same sentence the engine's own display prints", () => {
    // `crates/bleng-core`'s `platform_identity_keeps_the_att_code` is the twin of this case: a peer's
    // ATT refusal is proved by the code, and the sentence a scene reads must not depend on which
    // carrier delivered it.
    expect(
      platformIdentity(
        details({
          code: "14",
          name: "CBATTErrorDomain",
          message: "The request was not supported.",
          status: 14,
          attCode: 14,
        }),
      ),
    ).toBe("Apple CBATTErrorDomain/14, att 14");
  });

  it("falls back to the numeric status only when nothing named the failure", () => {
    expect(platformIdentity(details({ platform: "android", status: 133 }))).toBe(
      "Android status 133",
    );
    // A named failure does not repeat the same number twice.
    expect(platformIdentity(details({ code: "13", name: "GATT_ERROR", status: 13 }))).toBe(
      "Apple GATT_ERROR/13",
    );
  });

  it("keeps a bare code, and adds nothing when the platform reported nothing", () => {
    expect(platformIdentity(details({ code: "13" }))).toBe("Apple code 13");
    expect(platformIdentity(details({}))).toBeNull();
    expect(platformIdentity(null)).toBeNull();
    expect(platformIdentity(undefined)).toBeNull();
  });
});
