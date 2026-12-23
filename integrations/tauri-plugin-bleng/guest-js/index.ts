/**
 * The typed JavaScript surface of `tauri-plugin-bleng`.
 *
 * The same three shapes as `@blengine/react-native-bleng`, in the same vocabulary:
 *
 * - **capability** — `begin*()` submits and resolves with `{ operation, wait, cancel }`; `wait`
 *   consumes the single terminal, `cancel` only requests cancellation;
 * - **lane** — `beginScan` / `beginSubscription` resolve with a cursor whose `nextEvent` pulls the
 *   next item, one pull at a time;
 * - **retained end** — `connectionEnd` and `awaitGattInvalidated` allow repeated waits.
 *
 * The only thing that differs from React Native is *how* a capability travels: RN hands back a
 * native object, and a webview gets a numeric `operation` id that the guest wrappers below turn back
 * into `{ wait, cancel }`. A rejected promise is a {@link Failure}: data with a stable `domain` and
 * `code`, never a transport error.
 *
 * Two facts that are global to a window are pulls as well: `adapterNext` reads the latest adapter
 * snapshot with its version, and `connectionEnd` reads a link's retained end. `watchAdapter` and
 * `watchEnd` are optional JavaScript sugar over those pulls; they add no second native surface and
 * no private queue.
 */

import { invoke } from "@tauri-apps/api/core";
import {
  pullEvents,
  scanInteger,
  validateMtu,
  validateOptionalDuration,
  validatePhyPreference,
} from "./shared-js";

// `binding::shared-js-update` projects the Rust-generated contract into this package
// so source clients and installed guests resolve the same types.
import type {
  AdapterSnapshot,
  AdapterState,
  AuthorizationState,
  BlePhy,
  BondState,
  CancelOutcome,
  CodedPhyOption,
  CompanionPresence,
  ConnectionEndReason,
  ConnectionPriority,
  DeviceRecord,
  DeviceQueryKind,
  FailureDomain,
  GattService,
  MtuInfo,
  NotificationEndReason,
  NotificationModeRequest,
  NotificationMode,
  OperationFailure,
  PhyInfo,
  PhyMask,
  PhyPreference,
  PlatformErrorDetails,
  Platform,
  ScanFilters,
  ScanState,
  WriteType,
} from "./core-types";

export type { DeviceRecord, GattService, ScanFilters };
export type {
  AdapterSnapshot,
  AdapterState,
  AuthorizationState,
  BlePhy,
  BondState,
  CancelOutcome,
  CodedPhyOption,
  CompanionPresence,
  ConnectionEndReason,
  ConnectionPriority,
  DeviceQueryKind,
  FailureDomain,
  MtuInfo,
  NotificationEndReason,
  NotificationModeRequest,
  NotificationMode,
  PhyInfo,
  PhyMask,
  PhyPreference,
  PlatformErrorDetails,
  Platform,
  ScanState,
  WriteType,
};

/** The plugin name, which is also its ACL key. Pinned by the Rust side and by tests. */
export const PLUGIN_NAME = "bleng";

/** Every command this package may call, in the order `commands.txt` lists them. */
export const COMMANDS = [
  "initialize",
  "status",
  "check_permissions",
  "request_permissions",
  "adapter_next",
  "shutdown",
  "begin_scan",
  "wait_scan_started",
  "scan_next",
  "scan_next_batch",
  "begin_scan_stop",
  "detach_scan",
  "begin_connect",
  "begin_auto_connect",
  "wait_connect",
  "connection_end",
  "begin_disconnect",
  "begin_discover_gatt",
  "gatt_invalidated",
  "begin_read_characteristic",
  "begin_write_characteristic",
  "begin_read_descriptor",
  "begin_write_descriptor",
  "begin_read_rssi",
  "begin_query_mtu",
  "begin_request_mtu",
  "begin_query_phy",
  "begin_request_phy",
  "begin_set_connection_priority",
  "begin_gatt_cache_refresh",
  "begin_bond",
  "begin_remove_bond",
  "bond_next",
  "begin_device_query",
  "adopt_peripheral",
  "begin_adopt_platform",
  "begin_companion_presence",
  "companion_presence_next",
  "detach_companion_presence",
  "begin_subscription",
  "wait_subscription_enabled",
  "subscription_next",
  "subscription_next_batch",
  "begin_disable_subscription",
  "detach_subscription",
  "wait_operation",
  "cancel_operation",
] as const;

/** The plugin accepts omitted scan predicates and fills them from the shared core defaults. */
export type ScanFiltersInput = Partial<ScanFilters>;

/** One command failure. Branch on `code`; `message` is display only. */
export type Failure = OperationFailure;

/**
 * Structured error thrown by `@blengine/tauri-bleng` commands and validation.
 *
 * Extends `Error` so stack traces and error boundaries work out of the box while implementing
 * {@link Failure} (`domain`, `code`, `message`, optional `platform`).
 */
export class BlengError extends Error implements Failure {
  readonly domain: FailureDomain;
  readonly code: string;
  readonly platform?: PlatformErrorDetails;

  constructor(failure: Failure) {
    super(failure.message);
    this.name = "BlengError";
    this.domain = failure.domain;
    this.code = failure.code;
    if (failure.platform !== undefined) {
      this.platform = failure.platform;
    }
    Object.setPrototypeOf(this, new.target.prototype);
  }

  /** True when this error is a caller wait deadline (`bleng.timeout`). */
  get isTimeout(): boolean {
    return this.code === "bleng.timeout";
  }
}

/** True when `error` is a {@link BlengError} raised by this package. */
export function isBlengError(error: unknown): error is BlengError {
  return error instanceof BlengError;
}

/**
 * True when `error` reports a caller wait deadline (`bleng.timeout`).
 *
 * Matches both {@link BlengError} instances and plain serialized {@link Failure} objects.
 */
export function isBlengTimeout(error: unknown): boolean {
  return isFailure(error) && error.code === "bleng.timeout";
}

/**
 * Narrow a caught rejection to a {@link Failure}.
 *
 * Matches both {@link BlengError} instances and plain serialized failure objects.
 */
export function isFailure(error: unknown): error is Failure {
  return (
    typeof error === "object" &&
    error !== null &&
    typeof (error as Failure).code === "string" &&
    typeof (error as Failure).domain === "string" &&
    typeof (error as Failure).message === "string"
  );
}

/** Alias for {@link isBlengTimeout}: `bleng.timeout` is the caller's own idle bound, never a statement about the link. */
export function isIdle(error: unknown): boolean {
  return isBlengTimeout(error);
}

/** One live link. */
export interface ConnectionView {
  connection: string;
}

/** One open subscription: its id and the mode the platform actually enabled. */
export interface SubscriptionView {
  subscription: string;
  actualMode: NotificationMode | null;
}

/**
 * The adapter's reported state: the wire's own snapshot (`AdapterSnapshot`), not a second shape.
 *
 * The name is kept because it is part of this package's published surface; the type is the one
 * `crates/bleng-core` generates for the contract as well.
 */
export type AdapterView = AdapterSnapshot;

/** What `initialize`/`status` report. */
export interface StartView {
  platform: Platform;
  contractVersion: number;
  adapter: AdapterView;
  adapterVersion: number;
  /** The live scan, one value: `active` carries the session it owns. */
  scan: ScanState;
  connections: ConnectionView[];
  subscriptions: SubscriptionView[];
}

/** A submitted operation: pass it to {@link Capability.wait} or {@link Capability.cancel}. */
export interface Operation {
  operation: number;
}

/**
 * A submitted operation and its two exits.
 *
 * `wait` consumes the single terminal; a caller deadline leaves the operation available to wait again.
 * `cancel` only *requests* cancellation and resolves with the platform's typed answer. Nothing here
 * rolls anything back.
 */
export interface Capability<T> extends Operation {
  wait(timeoutMs?: number): Promise<T>;
  cancel(): Promise<CancelOutcome>;
}

/** Raw IPC envelope returned by `cancel_operation`; guest wrappers unwrap to {@link CancelOutcome}. */
interface CancelView {
  outcome: CancelOutcome;
}

/** The scan's confirmed start. */
export interface ScanStartedView {
  session: string;
}

/** One item on a scan lane. */
export type ScanEndReason = "requested" | "systemSuspended" | "failed";

/** Manufacturer data reported on an advertisement. */
export interface ManufacturerDataView {
  companyId: number;
  payload: Uint8Array;
}

/** Service data reported on an advertisement. */
export interface ServiceDataView {
  serviceUuid: string;
  payload: Uint8Array;
}

interface RawManufacturerDataView {
  companyId: number;
  payload: string;
}

interface RawServiceDataView {
  serviceUuid: string;
  payload: string;
}

type ScanEnded = {
  kind: "ended";
  session: string;
  /** Display-only alias of failure.message, or null on a clean end. */
  error: string | null;
} & (
  | { reason: "failed"; failure: Failure }
  | { reason: Exclude<ScanEndReason, "failed">; failure?: never }
);

type RawScanEvent =
  | {
      kind: "advertisement";
      peripheral: string;
      rssi: number | null;
      name: string | null;
      services: string[];
      manufacturerData?: RawManufacturerDataView[];
      serviceData?: RawServiceDataView[];
      connectable?: boolean | null;
    }
  | ScanEnded;

export type ScanEvent =
  | {
      kind: "advertisement";
      peripheral: string;
      rssi: number | null;
      name: string | null;
      services: string[];
      manufacturerData?: ManufacturerDataView[];
      serviceData?: ServiceDataView[];
      connectable?: boolean | null;
    }
  | ScanEnded;

/** Default bounded wait budget (10 seconds), matching React Native and Flutter. */
export const DEFAULT_OPERATION_TIMEOUT_MS = 10_000;

/** Options for pull-lane `events()` async iterables. */
export interface EventsOptions {
  /** Per-pull idle poll budget in milliseconds (defaults to 30 000 ms). */
  timeoutMs?: number;
}

/**
 * A running scan: the submission, its start receipt, and the advertisement cursor.
 *
 * Every item is pulled: `nextEvent` resolves with the next advertisement or the lane's terminal,
 * and rejects with a `Failure` when nothing arrives inside its budget (`code: "bleng.timeout"`) or
 * when a second pull is already outstanding (`code: "delivery.pull_busy"`). Dropping a pending pull
 * never stops the scan; `beginStop` is the teardown authority.
 *
 * `isScanning` is this lane's own knowledge: `true` only between the start it confirmed and a
 * terminal it observed — the same rule the React Native and Flutter surfaces state.
 */
export interface ScanLane extends Operation {
  readonly isScanning: boolean;
  waitUntilStarted(timeoutMs?: number): Promise<ScanStartedView>;
  cancelStart(): Promise<CancelOutcome>;
  nextEvent(timeoutMs?: number): Promise<ScanEvent>;
  nextEvents(maxItems?: number, timeoutMs?: number): Promise<ScanEvent[]>;
  events(options?: EventsOptions): AsyncIterable<ScanEvent>;
  beginStop(): Promise<Capability<void>>;
  detach(): Promise<void>;
}

/** A confirmed subscription: its mode, its disable, and the value cursor. */
export interface SubscriptionLane extends Operation {
  waitUntilEnabled(timeoutMs?: number): Promise<SubscriptionView>;
  cancelEnable(): Promise<CancelOutcome>;
  nextEvent(timeoutMs?: number): Promise<NotificationEvent>;
  nextEvents(maxValues?: number, timeoutMs?: number): Promise<NotificationEvent[]>;
  events(options?: EventsOptions): AsyncIterable<NotificationEvent>;
  beginDisable(): Promise<Capability<void>>;
  detach(): Promise<void>;
}

/** A submitted bond: its receipt, and the platform's interim states. */
export interface BondCapability extends Capability<BondView> {
  /** One progress step; branch on `kind` (`"state"` or `"ended"`). */
  nextState(timeoutMs?: number): Promise<BondProgress>;
}

/** A discovery's topology. The session id is new on every discovery. */
export interface GattView {
  session: string;
  services: GattService[];
}

/** A platform bond receipt. */
export interface BondView {
  state: BondState;
}

/** One bond progress step, discriminated by `kind`. */
export type BondProgress =
  | { kind: "state"; state: BondState; ended: boolean }
  | { kind: "ended" };

/** One item on a subscription lane. */
type RawNotificationEvent =
  | {
      kind: "value";
      connection: string;
      session: string;
      subscription: string;
      characteristic: string;
      value: string;
    }
  | {
      kind: "ended";
      connection: string;
      session: string;
      subscription: string;
      reason: NotificationEndReason;
    };

export type NotificationEvent =
  | {
      kind: "value";
      connection: string;
      session: string;
      subscription: string;
      characteristic: string;
      value: Uint8Array;
    }
  | {
      kind: "ended";
      connection: string;
      session: string;
      subscription: string;
      reason: NotificationEndReason;
    };

/** Edge-triggered companion-presence observation cursor. */
export interface CompanionPresenceLane {
  nextEvent(timeoutMs?: number): Promise<CompanionPresence>;
  events(options?: EventsOptions): AsyncIterable<CompanionPresence>;
  detach(): Promise<void>;
}

/** Options for {@link run}. */
export interface RunOptions {
  timeoutMs?: number;
  signal?: AbortSignal;
}

/** One adopted inventory key. Nothing is connected until `beginConnect`. */
export interface PeripheralView {
  peripheral: string;
}

/** How one link ended, as this window observed it. */
export interface ConnectionEndedView {
  connection: string;
  reason: ConnectionEndReason;
  message: string | null;
  failure?: Failure | null;
}

/**
 * What `close` proved: the native resources the owner retired, by name.
 *
 * React Native's `close` returns `Promise<void>` (exposing `central.isClosed` and rejecting on
 * cleanup failure); this surface returns the owner's own resource snapshot, which is the stronger
 * receipt (every value must be zero). The verb is shared, the payload says more.
 */
export type CloseView = Record<string, number>;

/** A stop handle for the JavaScript watchers; it only stops the local loop. */
export type StopListening = () => void;

/** The adapter snapshot and the version that identifies it. */
export interface AdapterNextView {
  adapter: AdapterView;
  version: number;
}


const MAX_BATCH_LIMIT = 256;

function decodeBase64(encoded: string): Uint8Array {
  if (encoded.length === 0) return new Uint8Array(0);
  const binary = atob(encoded);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

function encodeBase64(bytes: Uint8Array): string {
  if (bytes.length === 0) return "";
  let binary = "";
  const chunkSize = 0x8000;
  for (let i = 0; i < bytes.length; i += chunkSize) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunkSize));
  }
  return btoa(binary);
}

function decodeScanEvent(raw: RawScanEvent): ScanEvent {
  if (raw.kind === "ended") return raw;
  const decoded: Extract<ScanEvent, { kind: "advertisement" }> = {
    kind: "advertisement",
    peripheral: raw.peripheral,
    rssi: raw.rssi,
    name: raw.name,
    services: raw.services,
  };
  if (raw.manufacturerData !== undefined) {
    decoded.manufacturerData = raw.manufacturerData.map((item) => ({
      companyId: item.companyId,
      payload: decodeBase64(item.payload),
    }));
  }
  if (raw.serviceData !== undefined) {
    decoded.serviceData = raw.serviceData.map((item) => ({
      serviceUuid: item.serviceUuid,
      payload: decodeBase64(item.payload),
    }));
  }
  if (raw.connectable !== undefined) {
    decoded.connectable = raw.connectable;
  }
  return decoded;
}

function decodeNotificationEvent(raw: RawNotificationEvent): NotificationEvent {
  if (raw.kind === "ended") return raw;
  return {
    ...raw,
    value: decodeBase64(raw.value),
  };
}


function validateOptionalBatchLimit(
  value: number | undefined,
  field: "maxItems" | "maxValues",
): number | undefined {
  if (value === undefined) return undefined;
  if (!Number.isSafeInteger(value) || value < 1 || value > MAX_BATCH_LIMIT) {
    throw new BlengError({
      domain: "input",
      code: "invalid_batch_limit",
      message: `${field} must be an integer between 1 and ${MAX_BATCH_LIMIT}`,
    });
  }
  return value;
}


// JSON turns non-finite numbers into null, which means an omitted predicate on the wire.
function validateScanFilters({ companyId, manufacturerData, minRssi, android }: ScanFiltersInput): void {
  if (companyId != null) scanInteger("companyId", companyId, BlengError);
  if (manufacturerData != null) {
    scanInteger("manufacturerData.companyId", manufacturerData.companyId, BlengError);
  }
  if (minRssi != null) scanInteger("minRssi", minRssi, BlengError);
  if (android?.reportDelayMs != null) {
    scanInteger("android.reportDelayMs", android.reportDelayMs, BlengError);
  }
}


type Command = (typeof COMMANDS)[number];

function validateArgs(args: Record<string, unknown>): void {
  if ("timeoutMs" in args) {
    validateOptionalDuration(args.timeoutMs as number | undefined, "timeoutMs", BlengError);
  }
  if ("millis" in args) {
    validateOptionalDuration(args.millis as number | undefined, "millis", BlengError);
  }
  if ("maxItems" in args) {
    validateOptionalBatchLimit(args.maxItems as number | undefined, "maxItems");
  }
  if ("maxValues" in args) {
    validateOptionalBatchLimit(args.maxValues as number | undefined, "maxValues");
  }
  if ("mtu" in args) {
    validateMtu(args.mtu as number, BlengError);
  }
  if ("preference" in args) {
    validatePhyPreference(args.preference, BlengError);
  }
}

async function call<T>(command: Command, args: Record<string, unknown> = {}): Promise<T> {
  validateArgs(args);
  return invokeCommand<T>(command, args);
}

async function invokeCommand<T>(command: Command, args: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(`plugin:${PLUGIN_NAME}|${command}`, args);
  } catch (error) {
    if (error instanceof BlengError) throw error;
    if (isFailure(error)) throw new BlengError(error);
    throw error;
  }
}

/**
 * Waits for a submitted {@link Capability}, forwarding an optional {@link AbortSignal} to
 * `capability.cancel()`.
 */
export async function run<T>(
  capability: Capability<T>,
  options: RunOptions = {},
): Promise<T> {
  const { timeoutMs, signal } = options;
  validateOptionalDuration(timeoutMs, "timeoutMs", BlengError);
  const onAbort = () => {
    void capability.cancel().catch(() => undefined);
  };
  if (signal !== undefined) {
    if (signal.aborted) {
      onAbort();
    } else {
      signal.addEventListener("abort", onAbort, { once: true });
    }
  }
  try {
    return await capability.wait(timeoutMs);
  } finally {
    signal?.removeEventListener("abort", onAbort);
  }
}

function cancelOperation(operation: number): Promise<CancelOutcome> {
  return call<CancelView>("cancel_operation", { operation }).then((view) => view.outcome);
}

/**
 * The guest half of a submission: the numeric id becomes `{ wait, cancel }`.
 *
 * `project` is the per-verb view the native side projected (a read's bytes, an MTU snapshot, an
 * empty acknowledgement) — the submission already fixed the type, so a wrapper never has to guess.
 */
function capability<T>(
  operation: number,
  project: (raw: unknown) => T = (raw) => raw as T,
): Capability<T> {
  return {
    operation,
    wait: (timeoutMs?: number) =>
      call<unknown>("wait_operation", { operation, timeoutMs }).then(project),
    cancel: () => cancelOperation(operation),
  };
}

function bytesView(raw: unknown): Uint8Array {
  return decodeBase64((raw as { value: string }).value);
}

// Session and adapter.

/** Resolves once an owner exists and its adapter state is known. */
export function initialize(): Promise<StartView> {
  return call("initialize");
}

/** The same snapshot, taken now. */
export function status(): Promise<StartView> {
  return call("status");
}

/**
 * The radio permission, in the vocabulary {@link StartView.adapter} reports.
 *
 * `notDetermined` means asking raises a dialog; `denied` means it will not (the user answered
 * definitively, or the platform refused in a way it will not revisit).
 */
export interface PermissionsView {
  state: AuthorizationState;
}

/** The permission state now, with no side effect: no dialog, nothing persisted. */
export function checkPermissions(): Promise<PermissionsView> {
  return call("check_permissions");
}

/**
 * Requests the permission, resolving once the platform has answered.
 *
 * Android raises its dialog here. Apple has no explicit request — CoreBluetooth prompts the first
 * time a central is used — so there this reports the authorization the adapter already observed.
 */
export function requestPermissions(): Promise<PermissionsView> {
  return call("request_permissions");
}

/** The adapter snapshot and its version. Pass the version to {@link adapterNext} to wait. */
export function adapterNext(after: number, timeoutMs?: number): Promise<AdapterNextView> {
  return call("adapter_next", { after, timeoutMs });
}

/** Retires the owner and reports the resources it released. Call it once, on the exit path (the command keeps its own name). */
export function close(): Promise<CloseView> {
  return call("shutdown");
}

// The host can release its pull guard before the webview receives the reply.
function createLaneCursor<Raw, Event>(
  kind: "scan" | "notification" | "companion presence",
  decode: (raw: Raw) => Event,
) {
  let pending: { detached: boolean } | undefined;

  async function pull<T, U>(command: Command, args: Record<string, unknown>, project: (raw: T) => U): Promise<U> {
    validateArgs(args);
    if (pending) {
      throw new BlengError({
        domain: "delivery", code: "delivery.pull_busy", message: `another ${kind} pull is pending`,
      });
    }
    const current = { detached: false };
    pending = current;
    try {
      const raw = await invokeCommand<T>(command, args);
      if (current.detached) {
        throw new BlengError({
          domain: "delivery", code: "delivery.detached", message: `${kind} observation was detached`,
        });
      }
      return project(raw);
    } finally {
      pending = undefined;
    }
  }

  return {
    single: (command: Command, args: Record<string, unknown>) => pull(command, args, decode),
    batch: (command: Command, args: Record<string, unknown>) => pull(command, args, (items: Raw[]) => {
      if (items.length === 0) {
        throw new BlengError({
          domain: "delivery", code: "bridge_failure", message: `The plugin returned an empty ${kind} batch`,
        });
      }
      return items.map(decode);
    }),
    detached() {
      if (pending) pending.detached = true;
    },
  };
}

function pullLaneEvents<TEvent>(
  nextEvent: (timeoutMs?: number) => Promise<TEvent>,
  isTerminal: (event: TEvent) => boolean,
  detach: () => Promise<void>,
  options: EventsOptions = {},
): AsyncIterable<TEvent> {
  const pollTimeoutMs = validateOptionalDuration(options.timeoutMs, "timeoutMs", BlengError) ?? WATCH_TIMEOUT_MS;
  return pullEvents(
    () => nextEvent(pollTimeoutMs),
    isTerminal,
    () => detach().catch(() => undefined),
    isFailure,
  );
}

/**
 * Submits a scan and resolves with its cursor.
 *
 * The filters reach the platform's scan predicate, so a peer the radio excludes is never
 * delivered; an unusable filter rejects. `millis` asks the plugin to stop the scan itself. Every
 * filter field is `serde(default)` on the wire, so a partial filter is exactly "the unfiltered
 * scan plus these predicates".
 */
export async function beginScan(
  options: { millis?: number | undefined; filters?: ScanFiltersInput | undefined } = {},
): Promise<ScanLane> {
  if (options.filters != null) validateScanFilters(options.filters);
  const submitted = await call<Operation>("begin_scan", {
    millis: options.millis,
    filters: options.filters,
  });
  const operation = submitted.operation;
  let scanning = false;
  let session: string | undefined;
  const requireSession = (): string => {
    if (session === undefined) {
      throw new BlengError({
        domain: "input",
        code: "scan_not_started",
        message: "call waitUntilStarted before pulling, stopping, or detaching this scan",
      });
    }
    return session;
  };
  const cursor = createLaneCursor("scan", decodeScanEvent);
  const lane: ScanLane = {
    operation,
    get isScanning() {
      return scanning;
    },
    async waitUntilStarted(timeoutMs?: number) {
      const started = await call<ScanStartedView>("wait_scan_started", {
        operation,
        timeoutMs,
      });
      session = started.session;
      scanning = true;
      return started;
    },
    cancelStart: () => cancelOperation(operation),
    async nextEvent(timeoutMs?: number) {
      const activeSession = requireSession();
      try {
        const item = await cursor.single("scan_next", { session: activeSession, timeoutMs });
        if (item.kind === "ended") scanning = false;
        return item;
      } catch (error) {
        if (
          isFailure(error) &&
          error.code !== "bleng.timeout" &&
          error.code !== "invalid_timeout" &&
          error.code !== "delivery.pull_busy"
        ) {
          scanning = false;
        }
        throw error;
      }
    },
    async nextEvents(maxItems?: number, timeoutMs?: number) {
      const activeSession = requireSession();
      try {
        const items = await cursor.batch("scan_next_batch", {
          session: activeSession,
          maxItems,
          timeoutMs,
        });

        if (items.some((item) => item.kind === "ended")) scanning = false;
        return items;
      } catch (error) {
        if (
          isFailure(error) &&
          error.code !== "bleng.timeout" &&
          error.code !== "invalid_timeout" &&
          error.code !== "invalid_batch_limit" &&
          error.code !== "delivery.pull_busy"
        ) {
          scanning = false;
        }
        throw error;
      }
    },
    events(options?: EventsOptions) {
      return pullLaneEvents(
        (timeoutMs) => lane.nextEvent(timeoutMs),
        (item) => item.kind === "ended",
        () => lane.detach(),
        options,
      );
    },
    async beginStop() {
      const stop = await call<Operation>("begin_scan_stop", {
        session: requireSession(),
      });
      return capability<void>(stop.operation, () => undefined);
    },
    async detach() {
      await call<void>("detach_scan", { session: requireSession() });
      cursor.detached();
      scanning = false;
    },
  };
  return lane;
}

/** Submits a stop for the window's active scan even when its original ScanLane was dropped (e.g. after reload). */
export async function beginStopScan(session?: string): Promise<Capability<void>> {
  const stop = await call<Operation>("begin_scan_stop", session === undefined ? {} : { session });
  return capability<void>(stop.operation, () => undefined);
}

// Connections.

async function submitConnect(peripheral: string, autoConnect: boolean): Promise<Capability<ConnectionView>> {
  const command = autoConnect ? "begin_auto_connect" : "begin_connect";
  const submitted = await call<Operation>(command, { peripheral });
  return {
    operation: submitted.operation,
    wait: (timeoutMs?: number) =>
      call<ConnectionView>("wait_connect", { operation: submitted.operation, timeoutMs }),
    cancel: () => cancelOperation(submitted.operation),
  };
}

/** Submits a connect. The link is not up yet: `wait` is the answer. */
export function beginConnect(peripheral: string): Promise<Capability<ConnectionView>> {
  return submitConnect(peripheral, false);
}

/**
 * Submits a standing "connect whenever the peer appears" link.
 *
 * A separate verb rather than an option: a platform without a native equivalent refuses with
 * `bleng.dispatch_rejected.not_supported` instead of silently connecting once.
 */
export function beginAutoConnect(peripheral: string): Promise<Capability<ConnectionView>> {
  return submitConnect(peripheral, true);
}

/**
 * The retained end of one link.
 *
 * Resolves immediately when the end was already observed — including by an earlier window, so a
 * webview reload does not lose the fact — and otherwise waits for it up to `timeoutMs`. Repeated
 * calls return the same end. {@link watchEnd} is a callback over this pull, and the same shape the
 * React Native adapter exposes as `connection.awaitEnd`.
 */
export function connectionEnd(
  connection: string,
  timeoutMs?: number,
): Promise<ConnectionEndedView> {
  return call("connection_end", { connection, timeoutMs });
}

/** Submits a disconnect. The link's end stays the lane's fact. */
export async function beginDisconnect(connection: string): Promise<Capability<void>> {
  const submitted = await call<Operation>("begin_disconnect", { connection });
  return capability(submitted.operation, () => undefined);
}

// GATT.

/** Submits a discovery. The session id is new on every discovery. */
export async function beginDiscoverGatt(connection: string): Promise<Capability<GattView>> {
  const submitted = await call<Operation>("begin_discover_gatt", { connection });
  return capability(submitted.operation);
}

/**
 * Waits for this discovery's database to become invalid, even without a subscription.
 * A timeout leaves the observation available for retry. Rediscover before reusing the link's attributes.
 */
export async function awaitGattInvalidated(
  connection: string,
  session: string,
  timeoutMs?: number,
): Promise<void> {
  await call<void>("gatt_invalidated", { connection, session, timeoutMs });
}

/** Reads one characteristic as raw bytes. */
export async function beginReadCharacteristic(where: {
  connection: string;
  session: string;
  characteristic: string;
}): Promise<Capability<Uint8Array>> {
  const submitted = await call<Operation>("begin_read_characteristic", where);
  return capability(submitted.operation, bytesView);
}

export async function beginWriteCharacteristic(
  where: { connection: string; session: string; characteristic: string },
  value: Uint8Array,
  writeType: WriteType,
): Promise<Capability<void>> {
  const submitted = await call<Operation>("begin_write_characteristic", {
    ...where,
    value: encodeBase64(value),
    writeType,
  });
  return capability(submitted.operation, () => undefined);
}

export async function beginReadDescriptor(where: {
  connection: string;
  session: string;
  characteristic: string;
  descriptor: string;
}): Promise<Capability<Uint8Array>> {
  const submitted = await call<Operation>("begin_read_descriptor", where);
  return capability(submitted.operation, bytesView);
}

/** A write receipt is not a read-back; read the descriptor to see what the peer holds. */
export async function beginWriteDescriptor(
  where: { connection: string; session: string; characteristic: string; descriptor: string },
  value: Uint8Array,
): Promise<Capability<void>> {
  const submitted = await call<Operation>("begin_write_descriptor", {
    ...where,
    value: encodeBase64(value),
  });
  return capability(submitted.operation, () => undefined);
}

/** Connected RSSI. A bounded request, not a subscription. */
export async function beginReadRssi(connection: string): Promise<Capability<number>> {
  const submitted = await call<Operation>("begin_read_rssi", { connection });
  return capability(submitted.operation);
}

export async function beginQueryMtu(connection: string): Promise<Capability<MtuInfo>> {
  const submitted = await call<Operation>("begin_query_mtu", { connection });
  return capability(submitted.operation);
}

/** The result is the platform's snapshot after the request, never an echo of `mtu`. */
export async function beginRequestMtu(
  connection: string,
  mtu: number,
): Promise<Capability<MtuInfo>> {
  const submitted = await call<Operation>("begin_request_mtu", { connection, mtu });
  return capability(submitted.operation);
}

/** Queries the link's active TX/RX PHY without asking the platform to negotiate. */
export async function beginQueryPhy(connection: string): Promise<Capability<PhyInfo>> {
  const submitted = await call<Operation>("begin_query_phy", { connection });
  return capability(submitted.operation);
}

/** Requests a preferred TX/RX PHY; the result is the active PHY reported by the platform. */
export async function beginRequestPhy(
  connection: string,
  preference: PhyPreference,
): Promise<Capability<PhyInfo>> {
  const submitted = await call<Operation>("begin_request_phy", { connection, preference });
  return capability(submitted.operation);
}

/** Acceptance only: no platform reports the effective scheduling back. */
export async function beginSetConnectionPriority(
  connection: string,
  priority: ConnectionPriority,
): Promise<Capability<void>> {
  const submitted = await call<Operation>("begin_set_connection_priority", {
    connection,
    priority,
  });
  return capability(submitted.operation, () => undefined);
}

/** Drops the cached topology on both sides; the next discovery yields a new session. */
export async function beginGattCacheRefresh(connection: string): Promise<Capability<void>> {
  const submitted = await call<Operation>("begin_gatt_cache_refresh", { connection });
  return capability(submitted.operation, () => undefined);
}

// Bonding.

async function submitBond(
  command: "begin_bond" | "begin_remove_bond",
  args: Record<string, unknown>,
): Promise<BondCapability> {
  const submitted = await call<Operation>(command, args);
  const operation = submitted.operation;
  return {
    operation,
    wait: (timeoutMs?: number) => call<BondView>("wait_operation", { operation, timeoutMs }),
    cancel: () => cancelOperation(operation),
    nextState: (timeoutMs?: number) => call<BondProgress>("bond_next", { operation, timeoutMs }),
  };
}

/**
 * Submits a bond. `pin` is Android's numeric PIN pairing input and is never logged; omit it to
 * leave the system pairing UI in charge.
 */
export function beginBond(connection: string, pin?: string): Promise<BondCapability> {
  return submitBond("begin_bond", { connection, pin });
}

/** Submits the reverse direction. Success is the platform-reported `none` state. */
export function beginRemoveBond(connection: string): Promise<BondCapability> {
  return submitBond("begin_remove_bond", { connection });
}

// Inventory and companion association.

/** Read-only inventory. Records are not connectable capabilities. */
export async function beginDeviceQuery(
  kind: DeviceQueryKind,
  services: string[] = [],
): Promise<Capability<DeviceRecord[]>> {
  const submitted = await call<Operation>("begin_device_query", { kind, services });
  return capability(submitted.operation);
}

/**
 * Adopts one inventory key as an addressable peripheral.
 *
 * Nothing is connected here: the returned id submits a normal {@link beginConnect}. This is how an
 * iOS state-restored connection is re-addressed after a relaunch.
 */
export function adoptPeripheral(key: string): Promise<PeripheralView> {
  return call("adopt_peripheral", { key });
}

/**
 * Resolves a platform identity (an inventory record's `platform_id`) into an addressable peripheral,
 * without scanning.
 *
 * Unlike {@link adoptPeripheral}, the backend has to ask the platform whether it knows the identity,
 * so `wait` answers `{ peripheral }` or a typed failure (`not_found` when the platform does not).
 */
export async function beginAdoptPlatform(platformId: string): Promise<Capability<PeripheralView>> {
  const submitted = await call<Operation>("begin_adopt_platform", { platformId });
  return capability(submitted.operation);
}

function createPresenceCursor() {
  return createLaneCursor("companion presence", (event: CompanionPresence) => event);
}

// Host ids are monotonic u64s even across owner reopen. IPC replies can arrive out of order.
let presenceGeneration = BigInt(0);
let presenceCursor = createPresenceCursor();

/** Opens the window's companion-presence lane. Presence is an association fact, not a link. */
export async function beginCompanionPresence(): Promise<CompanionPresenceLane> {
  const id = await call<string>("begin_companion_presence");
  // An older plugin returns null. Never let a handle fall back to the unscoped helpers.
  if (typeof id !== "string" || !/^[1-9][0-9]*$/.test(id)) {
    throw new BlengError({
      domain: "delivery",
      code: "bridge_failure",
      message: "The plugin did not return a companion-presence lane id",
    });
  }
  const generation = BigInt(id);
  const cursor = createPresenceCursor();
  if (generation > presenceGeneration) {
    presenceCursor.detached();
    presenceGeneration = generation;
    presenceCursor = cursor;
  }
  const lane: CompanionPresenceLane = {
    async nextEvent(timeoutMs?: number) {
      if (cursor !== presenceCursor) {
        throw new BlengError({
          domain: "delivery", code: "delivery.detached", message: "companion presence was replaced",
        });
      }
      return cursor.single("companion_presence_next", { lane: id, timeoutMs });
    },
    events: (options?: EventsOptions) =>
      pullLaneEvents(
        (timeoutMs) => lane.nextEvent(timeoutMs),
        () => false,
        () => lane.detach(),
        options,
      ),
    async detach() {
      await call<void>("detach_companion_presence", { lane: id });
      cursor.detached();
    },
  };
  return lane;
}

/** The next companion-presence transition. */
export function companionPresenceNext(timeoutMs?: number): Promise<CompanionPresence> {
  return presenceCursor.single("companion_presence_next", { timeoutMs });
}

/** Detaches the window's local companion-presence observation lane. */
export async function detachCompanionPresence(): Promise<void> {
  const cursor = presenceCursor;
  await call<void>("detach_companion_presence");
  cursor.detached();
}

// Subscriptions.

/**
 * Submits an enable-subscription and resolves with its cursor.
 *
 * The delivery lane is registered with the enable, so a value the peer sent while this submission
 * was pending is already readable. The host retires a draining lane when its end is read.
 */
export async function beginSubscription(
  where: { connection: string; session: string; characteristic: string },
  mode: NotificationModeRequest = "platformDefault",
): Promise<SubscriptionLane> {
  const submitted = await call<Operation>("begin_subscription", { ...where, mode });
  const operation = submitted.operation;
  // The id exists only once the enable settles; the native lane is already bound to it, so a pull
  // or disable before `waitUntilEnabled` is a caller bug, reported as such.
  let subscription: string | undefined;
  const requireId = (): string => {
    if (subscription === undefined) {
      throw new BlengError({
        domain: "input",
        code: "subscription_not_enabled",
        message: "call waitUntilEnabled before pulling or disabling this subscription",
      });
    }
    return subscription;
  };
  const cursor = createLaneCursor("notification", decodeNotificationEvent);
  const lane: SubscriptionLane = {
    operation,
    async waitUntilEnabled(timeoutMs?: number) {
      const confirmed = await call<SubscriptionView>("wait_subscription_enabled", {
        operation,
        timeoutMs,
      });
      subscription = confirmed.subscription;
      return confirmed;
    },
    cancelEnable: () => cancelOperation(operation),
    async nextEvent(timeoutMs?: number) {
      return cursor.single("subscription_next", { subscription: requireId(), timeoutMs });
    },
    async nextEvents(maxValues?: number, timeoutMs?: number) {
      return cursor.batch("subscription_next_batch", { subscription: requireId(), maxValues, timeoutMs });
    },
    events(options?: EventsOptions) {
      return pullLaneEvents(
        (timeoutMs) => lane.nextEvent(timeoutMs),
        (item) => item.kind === "ended",
        () => lane.detach(),
        options,
      );
    },
    async beginDisable() {
      const disabled = await call<Operation>("begin_disable_subscription", {
        subscription: requireId(),
      });
      return capability<void>(disabled.operation, () => undefined);
    },
    async detach() {
      await call<void>("detach_subscription", {
        subscription: requireId(),
      });
      cursor.detached();
    },
  };
  return lane;
}

/** The plugin's own idle bound for a watcher pull; a timeout is not a terminal. */
const WATCH_TIMEOUT_MS = 30_000;

/**
 * Adapter state changes, as JavaScript sugar over {@link adapterNext}.
 *
 * Pass `fromVersion` from `initialize()`/`status()` to avoid missing transitions between seeding
 * the UI and starting this watcher; when omitted, reads the current version from `status()`.
 */
export async function watchAdapter(
  onEvent: (adapter: AdapterView) => void,
  fromVersion?: number,
  onError?: (error: unknown) => void,
): Promise<StopListening> {
  let version = fromVersion ?? (await status()).adapterVersion;
  let stopped = false;
  void (async () => {
    while (!stopped) {
      let next: AdapterNextView;
      try {
        next = await adapterNext(version, WATCH_TIMEOUT_MS);
      } catch (error) {
        if (stopped) return;
        if (isBlengTimeout(error)) continue;
        stopped = true;
        try {
          onError?.(error);
        } catch {
          // Isolate error-handler exceptions.
        }
        return;
      }
      version = next.version;
      if (!stopped) {
        try {
          onEvent(next.adapter);
        } catch {
          // Isolate subscriber errors so they never kill the adapter watch loop.
        }
      }
    }
  })();
  return () => {
    stopped = true;
  };
}

/**
 * A link's end, as JavaScript sugar over {@link connectionEnd}.
 *
 * The end is a retained fact: this resolves with it once, even when it happened before the watcher
 * started. A timeout is idle and retried; retirement or an unknown link stops the watcher and
 * forwards the error to `onError` when supplied.
 */
export async function watchEnd(
  connection: string,
  onEvent: (event: ConnectionEndedView) => void,
  onError?: (error: unknown) => void,
): Promise<StopListening> {
  let stopped = false;
  void (async () => {
    while (!stopped) {
      let end: ConnectionEndedView;
      try {
        end = await connectionEnd(connection, WATCH_TIMEOUT_MS);
      } catch (error) {
        if (stopped) return;
        if (isBlengTimeout(error)) continue;
        stopped = true;
        try {
          onError?.(error);
        } catch {
          // Isolate error-handler exceptions.
        }
        return;
      }
      if (!stopped) {
        try {
          onEvent(end);
        } catch {
          // Isolate subscriber errors from watcher teardown.
        }
      }
      return;
    }
  })();
  return () => {
    stopped = true;
  };
}
