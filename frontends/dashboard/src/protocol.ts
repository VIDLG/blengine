/**
 * The dashboard's view of the daemon's client protocol.
 *
 * **The schema is not defined here.** `crates/bleng-protocol/src/lib.rs` owns it, `ts-rs`
 * generates `crates/bleng-protocol/ts/`, and the types below are re-exports of that output (the
 * alias is `@blengine/bleng-protocol`). So a wire change breaks this project's type check instead of
 * drifting silently — which is the whole reason the generated files are checked in.
 *
 * What *is* hand-written here is behaviour: rendering helpers, the base64 bridge, and the
 * translation from the scan form to a request. A Rust `const` (like the protocol version) and a
 * `fn` are not part of the generated schema, which is why the version below is a literal.
 */

import type { ScanFilters, ScanState, ServerFrame } from "@blengine/bleng-protocol";

/**
 * The wire schema, re-exported under the names this dashboard uses. Every type here comes from
 * `crates/bleng-protocol/ts/index.ts` (generated from Rust); nothing in this file defines a
 * protocol shape.
 */
export type {
  AdapterDto as AdapterSnapshot,
  ClientRequest,
  ConnectionPriorityDto as ConnectionPriority,
  DeviceDto as DeviceRecordDto,
  DeviceQueryKindDto as DeviceQueryKind,
  GattCharacteristicDto as GattCharacteristic,
  GattDescriptorDto as GattDescriptor,
  GattServiceDto as GattService,
  NotificationModeDto as NotificationMode,
  OperationKindDto as OperationKind,
  PropertiesDto as GattProperties,
  ScanFilters,
  ScanState,
  ServerFrame,
  SubscriptionDto,
  WriteTypeDto as WriteType,
} from "@blengine/bleng-protocol";

/**
 * The wire revision this page speaks. A Rust `const` has no TypeScript counterpart, so it is a
 * literal here — held equal to `crates/bleng-protocol/src/lib.rs` by a test, not by memory.
 * A request is only dispatch acceptance, never a result.
 */
export const PROTOCOL_VERSION = 5;

export function scanSession(scan: ScanState): string | null {
  return scan.state === "active" ? scan.session : null;
}

export function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }
  return btoa(binary);
}

export function base64ToBytes(base64: string): Uint8Array | null {
  try {
    const binary = atob(base64);
    const bytes = new Uint8Array(binary.length);
    for (let index = 0; index < binary.length; index += 1) {
      bytes[index] = binary.charCodeAt(index);
    }
    return bytes;
  } catch {
    return null;
  }
}

/** `"text" (68 65 …)` when the payload is printable ASCII, otherwise hex. */
export function describeValue(base64: string): string {
  const bytes = base64ToBytes(base64);
  if (!bytes) {
    return base64;
  }
  if (bytes.length === 0) {
    return "(empty)";
  }
  const hex = [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join(" ");
  const printable = bytes.every((byte) => byte >= 0x20 && byte < 0x7f);
  return printable ? `"${new TextDecoder().decode(bytes)}" (${hex})` : hex;
}

export function describeMtu(frame: Extract<ServerFrame, { type: "mtu" }>): string {
  const show = (value: number | null): string => (value === null ? "unknown" : String(value));
  return `mtu ${show(frame.mtu)} (write ${show(frame.max_write_with_response)}/${show(
    frame.max_write_without_response,
  )})`;
}

export function encodeText(text: string): string {
  return bytesToBase64(new TextEncoder().encode(text));
}

/**
 * What the scan controls mean as a request.
 *
 * An empty field adds no predicate, so a blank form is the unfiltered scan. A field
 * that is filled in but unusable is an error rather than an omitted filter: silently
 * dropping `min_rssi = "-7x"` would run the scan the person did not ask for.
 */
export type ScanFilterRequest = { filters: ScanFilters } | { error: string };

export function buildScanFilters(input: {
  service: string;
  namePrefix: string;
  minRssi: string;
  companyId: string;
  duplicates: boolean;
}): ScanFilterRequest {
  // The generated type is the fully populated shape: serde defaults every field, so writing
  // them out changes nothing on the wire and keeps the request self-describing in a log.
  const filters: ScanFilters = {
    service_uuids: [],
    name_prefix: null,
    exact_name: null,
    min_rssi: null,
    company_id: null,
    manufacturer_data: null,
    allow_duplicates: input.duplicates,
  };
  const service = input.service.trim();
  if (service !== "") {
    filters.service_uuids = [service];
  }
  const prefix = input.namePrefix.trim();
  if (prefix !== "") {
    filters.name_prefix = prefix;
  }
  const rssi = input.minRssi.trim();
  if (rssi !== "") {
    if (!/^-?\d+$/.test(rssi) || !Number.isInteger(Number(rssi))) {
      return { error: `minimum RSSI must be a whole number, not ${JSON.stringify(rssi)}` };
    }
    filters.min_rssi = Number(rssi);
  }
  const company = parseCompanyId(input.companyId);
  if (company === "invalid") {
    return {
      error: `company id must be 0-65535, decimal or 0x hex, not ${JSON.stringify(
        input.companyId.trim(),
      )}`,
    };
  }
  if (company !== null) {
    filters.company_id = company;
  }
  return { filters };
}

/**
 * One company identifier: decimal, or hex with an `0x` prefix.
 *
 * `null` is the empty field (no predicate). `"invalid"` is a filled-in field that cannot mean a
 * company id — an out-of-range value is refused rather than truncated to 16 bits, because that
 * would filter on a company the person did not type.
 */
export function parseCompanyId(text: string): number | null | "invalid" {
  const value = text.trim().toLowerCase();
  if (value === "") {
    return null;
  }
  const hex = value.startsWith("0x");
  const digits = hex ? value.slice(2) : value;
  if (digits === "" || !(hex ? /^[0-9a-f]+$/ : /^\d+$/).test(digits)) {
    return "invalid";
  }
  const parsed = Number.parseInt(digits, hex ? 16 : 10);
  return parsed <= 0xffff ? parsed : "invalid";
}

/**
 * Hex text to bytes. Spaces, colons and dashes between bytes are ignored; an empty string, an
 * odd digit count or a non-hex character returns `null` so the caller can refuse the write
 * instead of sending something the person did not type.
 */
export function parseHexBytes(text: string): Uint8Array | null {
  const digits = text.replace(/[\s:-]/g, "");
  if (digits.length === 0 || digits.length % 2 !== 0 || !/^[0-9a-fA-F]+$/.test(digits)) {
    return null;
  }
  const bytes = new Uint8Array(digits.length / 2);
  for (let index = 0; index < bytes.length; index += 1) {
    bytes[index] = Number.parseInt(digits.slice(index * 2, index * 2 + 2), 16);
  }
  return bytes;
}
