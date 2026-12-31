/**
 * The dashboard's view of the daemon's client protocol.
 *
 * **The schema is not defined here.** `crates/bleng-wire/src/lib.rs` owns it, `ts-rs`
 * generates `crates/bleng-wire/ts/`, and the types below are re-exports of that output (the
 * alias is `@blengine/bleng-wire`). So a wire change breaks this project's type check instead of
 * drifting silently — which is the whole reason the generated files are checked in.
 *
 * What *is* hand-written here is behaviour: rendering helpers, the base64 bridge, and the
 * translation from the scan form to a request. A Rust `const` (like the protocol version) and a
 * `fn` are not part of the generated schema, which is why the version below is a literal.
 */

import type { ClientRequest, ScanFilters, ScanState, ServerFrame } from "@blengine/bleng-wire";

/**
 * The wire schema, re-exported under the names this dashboard uses. Every type here comes from
 * `crates/bleng-wire/ts/index.ts` (generated from Rust); nothing in this file defines a
 * protocol shape.
 */
export type {
  AdapterSnapshot,
  ClientRequest,
  ConnectionPriority,
  DeviceQueryKind,
  DeviceRecord,
  GattCharacteristic,
  GattDescriptor,
  GattService,
  NotificationModeRequest as NotificationMode,
  OperationKind,
  CharacteristicProperties as GattProperties,
  ScanFilters,
  ScanState,
  ServerFrame,
  WriteType,
} from "@blengine/bleng-wire";

/**
 * The wire revision this page speaks. A Rust `const` has no TypeScript counterpart, so it is a
 * literal here — held equal to `crates/bleng-wire/src/lib.rs` by a test, not by memory.
 * A request is only dispatch acceptance, never a result.
 */
export const PROTOCOL_VERSION = 13;
export const MAX_REQUEST_ID_BYTES = 64;
export const WS_TOKEN_PATTERN = /^[A-Za-z0-9_-]+$/;

export function isValidWsToken(token: string): boolean {
  return WS_TOKEN_PATTERN.test(token);
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isString(value: unknown): value is string {
  return typeof value === "string";
}

function isNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function isNullableString(value: unknown): value is string | null {
  return value === null || isString(value);
}

function isNullableNumber(value: unknown): value is number | null {
  return value === null || isNumber(value);
}

function isNullableBoolean(value: unknown): value is boolean | null {
  return value === null || typeof value === "boolean";
}

function isAdapterSnapshot(value: unknown): boolean {
  return (
    isPlainObject(value) &&
    isString(value.state) &&
    isString(value.scanAuthorization) &&
    isString(value.connectionAuthorization) &&
    isNullableString(value.name)
  );
}

function isScanState(value: unknown): boolean {
  if (!isPlainObject(value) || !isString(value.state)) return false;
  if (value.state === "idle") return true;
  if (value.state === "active") return isString(value.session);
  return false;
}

function isSubscriptionRecord(value: unknown): boolean {
  return (
    isPlainObject(value) &&
    isString(value.connection) &&
    isString(value.session) &&
    isString(value.characteristic) &&
    isString(value.subscription)
  );
}

function isGattDescriptor(value: unknown): boolean {
  return isPlainObject(value) && isString(value.id) && isString(value.uuid);
}

function isGattCharacteristic(value: unknown): boolean {
  return (
    isPlainObject(value) &&
    isString(value.id) &&
    isString(value.uuid) &&
    isPlainObject(value.properties) &&
    typeof value.properties.readable === "boolean" &&
    typeof value.properties.writableWithResponse === "boolean" &&
    typeof value.properties.writableWithoutResponse === "boolean" &&
    typeof value.properties.notifiable === "boolean" &&
    typeof value.properties.indicatable === "boolean" &&
    Array.isArray(value.descriptors) &&
    value.descriptors.every(isGattDescriptor)
  );
}

function isGattService(value: unknown): boolean {
  return (
    isPlainObject(value) &&
    isString(value.id) &&
    isString(value.uuid) &&
    typeof value.primary === "boolean" &&
    Array.isArray(value.characteristics) &&
    value.characteristics.every(isGattCharacteristic)
  );
}

function isDeviceRecord(value: unknown): boolean {
  return (
    isPlainObject(value) &&
    isString(value.key) &&
    isNullableString(value.platformId) &&
    isNullableString(value.localName) &&
    typeof value.connected === "boolean" &&
    typeof value.bonded === "boolean"
  );
}

function isWireManufacturerData(value: unknown): boolean {
  return isPlainObject(value) && isNumber(value.companyId) && isString(value.payload);
}

function isWireServiceData(value: unknown): boolean {
  return isPlainObject(value) && isString(value.serviceUuid) && isString(value.payload);
}

function isOptionalPlatformErrorDetails(value: unknown): boolean {
  if (value === undefined) return true;
  return (
    isPlainObject(value) &&
    isString(value.platform) &&
    ["apple", "android", "windows", "linux", "test"].includes(value.platform) &&
    isNullableString(value.code) &&
    isNullableString(value.name) &&
    isNullableString(value.message) &&
    isNullableNumber(value.status) &&
    isNullableNumber(value.attCode)
  );
}

function isOperationFailure(value: unknown): boolean {
  return (
    isPlainObject(value) &&
    isString(value.domain) &&
    ["input", "submission", "operation", "observation", "delivery", "lifecycle"].includes(value.domain) &&
    isString(value.code) &&
    isString(value.message) &&
    isOptionalPlatformErrorDetails(value.platform)
  );
}

const CONNECTION_FRAME_TYPES = new Set([
  "connected",
  "disconnected",
  "connectionEnded",
  "gatt",
  "gattInvalidated",
  "read",
  "written",
  "descriptorRead",
  "descriptorWritten",
  "rssi",
  "mtu",
  "phy",
  "prioritySet",
  "gattCacheRefreshed",
  "bondState",
  "subscribed",
  "notification",
]);

const SESSION_FRAME_TYPES = new Set([
  "scanStarted",
  "watching",
  "scanDone",
  "stopRequested",
  "gatt",
  "gattInvalidated",
  "read",
  "written",
  "descriptorRead",
  "descriptorWritten",
  "subscribed",
  "notification",
]);

/**
 * Runtime structural guard for untrusted WebSocket JSON payloads before they reach the UI reducer.
 */
export function isServerFrame(value: unknown): value is ServerFrame {
  if (!isPlainObject(value) || !isString(value.type)) {
    return false;
  }
  if ("lostGattObservation" in value) {
    return false;
  }
  if ("connection" in value && !CONNECTION_FRAME_TYPES.has(value.type)) {
    return false;
  }
  if ("session" in value && !SESSION_FRAME_TYPES.has(value.type)) {
    return false;
  }
  switch (value.type) {
    case "hello":
      return (
        value.protocolVersion === PROTOCOL_VERSION &&
        isNumber(value.contractVersion) &&
        isString(value.backend) &&
        ["fake", "apple", "android", "custom"].includes(value.backend) &&
        isString(value.platform) &&
        isAdapterSnapshot(value.adapter) &&
        isString(value.clientId) &&
        isScanState(value.scan) &&
        Array.isArray(value.connections) &&
        value.connections.every(isString) &&
        Array.isArray(value.subscriptions) &&
        value.subscriptions.every(isSubscriptionRecord)
      );
    case "adapter":
      return isAdapterSnapshot(value.adapter);
    case "scanDone":
      return isString(value.session) && (value.failure === undefined || isOperationFailure(value.failure));
    case "scanStarted":
    case "watching":
    case "stopRequested":
      return isString(value.session);
    case "busy":
      return isString(value.owner);
    case "event":
      return (
        isString(value.peripheral) &&
        isNullableNumber(value.rssi) &&
        isNullableString(value.name) &&
        Array.isArray(value.services) &&
        value.services.every(isString) &&
        (value.manufacturerData === undefined ||
          (Array.isArray(value.manufacturerData) &&
            value.manufacturerData.every(isWireManufacturerData))) &&
        (value.serviceData === undefined ||
          (Array.isArray(value.serviceData) &&
            value.serviceData.every(isWireServiceData))) &&
        (value.connectable === undefined || isNullableBoolean(value.connectable))
      );
    case "connected":
      return (
        isString(value.connection) &&
        (value.requestId === undefined || isNullableString(value.requestId))
      );
    case "disconnected":
    case "gattCacheRefreshed":
      return isString(value.connection);
    case "connectionEnded":
      return (
        isString(value.connection) &&
        isString(value.reason) &&
        isNullableString(value.message)
      );
    case "gatt":
      return (
        isString(value.connection) &&
        isString(value.session) &&
        Array.isArray(value.services) &&
        value.services.every(isGattService)
      );
    case "gattInvalidated":
      return isString(value.connection) && isString(value.session);
    case "read":
      return (
        isString(value.connection) &&
        isString(value.session) &&
        isString(value.characteristic) &&
        isString(value.value)
      );
    case "written":
      return (
        isString(value.connection) &&
        isString(value.session) &&
        isString(value.characteristic)
      );
    case "descriptorRead":
      return (
        isString(value.connection) &&
        isString(value.session) &&
        isString(value.characteristic) &&
        isString(value.descriptor) &&
        isString(value.value)
      );
    case "descriptorWritten":
      return (
        isString(value.connection) &&
        isString(value.session) &&
        isString(value.characteristic) &&
        isString(value.descriptor)
      );
    case "rssi":
      return isString(value.connection) && isNumber(value.rssi);
    case "mtu":
      return (
        isString(value.connection) &&
        isNullableNumber(value.mtu) &&
        isNullableNumber(value.maximumWriteWithResponse) &&
        isNullableNumber(value.maximumWriteWithoutResponse)
      );
    case "phy":
      return isString(value.connection) && isString(value.txPhy) && isString(value.rxPhy);
    case "prioritySet":
      return isString(value.connection) && isString(value.priority);
    case "bondState":
      return isString(value.connection) && isString(value.state);
    case "devices":
      return (
        isString(value.kind) &&
        Array.isArray(value.devices) &&
        value.devices.every(isDeviceRecord)
      );
    case "peripheralAdopted":
      return isString(value.peripheral) && isString(value.source);
    case "subscribed":
      return (
        isString(value.connection) &&
        isString(value.session) &&
        isString(value.characteristic) &&
        isString(value.subscription) &&
        isNullableString(value.actualMode)
      );
    case "unsubscribed":
      return isString(value.subscription);
    case "notification":
      return (
        isString(value.connection) &&
        isString(value.session) &&
        isString(value.characteristic) &&
        isString(value.subscription) &&
        isString(value.value)
      );
    case "notificationEnded":
      return isString(value.subscription) && isString(value.reason);
    case "cancelResult":
      return (
        isString(value.outcome) &&
        isNullableString(value.operation) &&
        (value.requestId === undefined || isNullableString(value.requestId))
      );
    case "error":
      return (
        !("lostGattObservation" in value) &&
        isString(value.category) &&
        isString(value.domain) &&
        isString(value.code) &&
        isString(value.message) &&
        (value.requestId === undefined || isNullableString(value.requestId)) &&
        (value.cancelRequestId === undefined || isNullableString(value.cancelRequestId)) &&
        isOptionalPlatformErrorDetails(value.platform)
      );
    case "bye":
      return true;
    default:
      return false;
  }
}

/** Admission errors must not carry the original connect's terminal requestId. */
export function requestIdError(
  request: ClientRequest,
  inUse: (id: string) => boolean,
): Extract<ServerFrame, { type: "error" }> | null {
  if (request.type !== "connect" && request.type !== "cancel") return null;
  const id = request.requestId;
  if (id == null) return null;
  const error = { type: "error", category: "request", domain: "input" } as const;
  if (id.length === 0 || new TextEncoder().encode(id).length > MAX_REQUEST_ID_BYTES) {
    return {
      ...error,
      code: "invalid_request_id",
      message: `requestId must be 1..=${MAX_REQUEST_ID_BYTES} UTF-8 bytes`,
    };
  }
  if (request.type === "connect" && inUse(id)) {
    return { ...error, code: "duplicate_request_id", message: "requestId already in use on this lease" };
  }
  return null;
}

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
  return `mtu ${show(frame.mtu)} (write ${show(frame.maximumWriteWithResponse)}/${show(
    frame.maximumWriteWithoutResponse,
  )})`;
}

export function describePhy(frame: Extract<ServerFrame, { type: "phy" }>): string {
  return `phy ${frame.txPhy}/${frame.rxPhy}`;
}

export function encodeText(text: string): string {
  return bytesToBase64(new TextEncoder().encode(text));
}

/**
 * What the scan controls mean as a request.
 *
 * An empty field adds no predicate, so a blank form is the unfiltered scan. A field
 * that is filled in but unusable is an error rather than an omitted filter: silently
 * dropping `minRssi = "-7x"` would run the scan the person did not ask for.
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
    serviceUuids: [],
    namePrefix: null,
    exactName: null,
    minRssi: null,
    companyId: null,
    manufacturerData: null,
    android: null,
    allowDuplicates: input.duplicates,
  };
  const service = input.service.trim();
  if (service !== "") {
    filters.serviceUuids = [service];
  }
  const prefix = input.namePrefix.trim();
  if (prefix !== "") {
    filters.namePrefix = prefix;
  }
  const rssi = input.minRssi.trim();
  if (rssi !== "") {
    const parsed = Number(rssi);
    if (!/^-?\d+$/.test(rssi) || !Number.isInteger(parsed) || parsed < -32768 || parsed > 32767) {
      return {
        error: `minimum RSSI must be a whole number between -32768 and 32767, not ${JSON.stringify(rssi)}`,
      };
    }
    filters.minRssi = parsed;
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
    filters.companyId = company;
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
