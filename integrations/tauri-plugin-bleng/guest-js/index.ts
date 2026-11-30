/**
 * The typed JavaScript surface of `tauri-plugin-bleng`.
 *
 * The same three shapes as `@blengine/react-native-bleng`, in the same vocabulary:
 *
 * - **capability** — `begin*()` submits and resolves with `{ operation, wait, cancel }`; `wait`
 *   consumes the single terminal, `cancel` only requests cancellation;
 * - **lane** — `beginScan` / `beginSubscription` resolve with a cursor whose `nextEvent` pulls the
 *   next item, one pull at a time;
 * - **retained end** — `connectionEnd` reads a link's end more than once.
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

// The wire DTOs are the ones `crates/bleng-protocol` generates; this package never hand-copies them.
// It imports them by *package name*, not by a checkout path, because this file ships inside its own
// tarball: `../../../crates/...` would dangle once an integrator installs it under `node_modules/`.
import type {
  AdapterDto,
  AdapterStateDto,
  AuthorizationStateDto,
  BondStateDto,
  ConnectionEndByDto,
  ConnectionPriorityDto,
  DeviceDto,
  DeviceQueryKindDto,
  GattServiceDto,
  NotificationEndReasonDto,
  NotificationModeDto,
  NotificationModeStateDto,
  PlatformDetailsDto,
  PlatformDto,
  ScanFilters,
  WriteTypeDto,
} from "@blengine/bleng-protocol";

export type { DeviceDto, GattServiceDto, ScanFilters };
export type {
  AdapterDto,
  AdapterStateDto,
  AuthorizationStateDto,
  BondStateDto,
  ConnectionEndByDto,
  ConnectionPriorityDto,
  DeviceQueryKindDto,
  NotificationEndReasonDto,
  NotificationModeDto,
  NotificationModeStateDto,
  PlatformDetailsDto,
  PlatformDto,
  WriteTypeDto,
};

/** The plugin name, which is also its ACL key. Pinned by the Rust side and by tests. */
export const PLUGIN_NAME = "bleng";

/** Every command this package may call, in the order `commands.txt` lists them. */
export const COMMANDS = [
  "initialize",
  "status",
  "adapter_next",
  "shutdown",
  "begin_adapter_control",
  "begin_scan",
  "wait_scan_started",
  "scan_next",
  "begin_scan_stop",
  "begin_connect",
  "begin_auto_connect",
  "wait_connect",
  "connection_end",
  "begin_disconnect",
  "begin_discover_gatt",
  "begin_read_characteristic",
  "begin_write_characteristic",
  "begin_read_descriptor",
  "begin_write_descriptor",
  "begin_read_rssi",
  "begin_query_mtu",
  "begin_request_mtu",
  "begin_set_connection_priority",
  "begin_gatt_cache_refresh",
  "begin_bond",
  "begin_remove_bond",
  "bond_next",
  "begin_device_query",
  "adopt_peripheral",
  "adopt_platform",
  "begin_companion_association",
  "begin_companion_presence",
  "companion_presence_next",
  "begin_subscription",
  "wait_subscription_enabled",
  "subscription_next",
  "begin_disable_subscription",
  "wait_operation",
  "cancel_operation",
] as const;

/**
 * A scan filter as a *caller* writes it: every field optional, because the wire's fields are all
 * `serde(default)`. `ScanFilters` (the generated type) is the shape after serde filled the gaps.
 */
export interface ScanFiltersInput {
  service_uuids?: string[];
  name_prefix?: string | null;
  exact_name?: string | null;
  min_rssi?: number | null;
  company_id?: number | null;
  manufacturer_data?: { company_id: number; data: string; mask?: string | null } | null;
  allow_duplicates?: boolean;
}

/** Which boundary produced a failure. Coarse; `code` is what to branch on. */
export type FailureDomain =
  | "input"
  | "submission"
  | "operation"
  | "observation"
  | "delivery"
  | "lifecycle";

/** One command failure. Branch on `code`; `message` is display only. */
export interface Failure {
  domain: FailureDomain;
  code: string;
  message: string;
  /** The platform's own diagnostics, when it reported any (numeric status, ATT code, …). */
  platform?: PlatformDetailsDto;
}

/**
 * Narrow a caught rejection to a {@link Failure}.
 *
 * The rejection payload *is* the failure (Tauri rejects; React Native resolves with a `{ failure }`
 * arm), so this is the one adapter between the two surfaces.
 */
export function isFailure(error: unknown): error is Failure {
  return (
    typeof error === "object" &&
    error !== null &&
    typeof (error as Failure).code === "string" &&
    typeof (error as Failure).domain === "string"
  );
}

/** `bleng.timeout` is the caller's own idle bound, never a statement about the link. */
export function isIdle(error: unknown): boolean {
  return isFailure(error) && error.code === "bleng.timeout";
}

/** One live link. */
export interface ConnectionView {
  connection: string;
}

/** One open subscription. */
export interface SubscriptionView {
  subscription: string;
  actual_mode: NotificationModeStateDto | null;
}

/**
 * The adapter's reported state: the wire's own snapshot (`AdapterDto`), not a second shape.
 *
 * The name is kept because it is part of this package's published surface; the type is the one
 * `crates/bleng-protocol` generates for the `adapter` frame as well.
 */
export type AdapterView = AdapterDto;

/** What `initialize`/`status` report. */
export interface StartView {
  platform: PlatformDto;
  contract_version: number;
  adapter: AdapterView;
  adapter_version: number;
  scanning: boolean;
  scan_session: string | null;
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
 * `wait` consumes the single terminal (`bleng.operation_result_consumed` on a second call);
 * `cancel` only *requests* cancellation and resolves with the platform's typed answer. Nothing here
 * rolls anything back.
 */
export interface Capability<T> extends Operation {
  wait(timeoutMs?: number): Promise<T>;
  cancel(): Promise<CancelView>;
}

/**
 * The typed answer to one cancellation request.
 *
 * `requested` is the only outcome that means a controller accepted the request (the operation's
 * own terminal still follows). The other values are answers, not failures: the operation was
 * already terminal, nothing of that kind was in flight, the capability cannot be cancelled, or the
 * owner is closing.
 */
export type CancelOutcome =
  | "requested"
  | "already_terminal"
  | "not_in_flight"
  | "not_cancellable"
  | "owner_unavailable";

/** One cancellation receipt; a rejection is still a {@link Failure}, never an outcome. */
export interface CancelView {
  outcome: CancelOutcome;
}

/** The scan's confirmed start. */
export interface ScanStartedView {
  session: string;
}

/** One item on a scan lane. */
export type ScanEvent =
  | {
      kind: "advertisement";
      peripheral: string;
      rssi: number | null;
      name: string | null;
      services: string[];
    }
  | { kind: "ended"; session: string; reason: string; error: string | null };

/**
 * A running scan: the submission, its start receipt, and the advertisement cursor.
 *
 * Every item is pulled: `nextEvent` resolves with the next advertisement or the lane's terminal,
 * and rejects with a `Failure` when nothing arrives inside its budget (`code: "bleng.timeout"`) or
 * when a second pull is already outstanding (`code: "delivery.pull_busy"`). Dropping a pending pull
 * never stops the scan; `beginStop` is the teardown authority.
 *
 * `isScanning()` is this lane's own knowledge: `true` only between the start it confirmed and a
 * terminal it observed — the same rule the React Native surface states.
 */
export interface ScanLane extends Operation {
  waitUntilStarted(timeoutMs?: number): Promise<ScanStartedView>;
  cancelStart(): Promise<CancelView>;
  nextEvent(timeoutMs?: number): Promise<ScanEvent>;
  beginStop(): Promise<Capability<void>>;
  isScanning(): boolean;
}

/** A confirmed subscription: its mode, its disable, and the value cursor. */
export interface SubscriptionLane extends Operation {
  waitUntilEnabled(timeoutMs?: number): Promise<SubscribedView>;
  cancel(): Promise<CancelView>;
  nextEvent(timeoutMs?: number): Promise<NotificationEvent>;
  beginDisable(): Promise<Capability<void>>;
}

/** A submitted bond: its receipt, and the platform's interim states. */
export interface BondCapability extends Capability<BondView> {
  /** One progress step; `ended` is true only on the terminal state. */
  nextState(timeoutMs?: number): Promise<BondStateView>;
}

/** Link facts from `beginQueryMtu`/`beginRequestMtu`. */
export interface MtuView {
  mtu: number | null;
  maximum_write_with_response: number | null;
  maximum_write_without_response: number | null;
}

/** A discovery's topology. The session id is new on every discovery. */
export interface GattView {
  session: string;
  services: GattServiceDto[];
}

/** A platform bond receipt. */
export interface BondView {
  state: BondStateDto;
}

/** One bond progress step. */
export interface BondStateView {
  state: BondStateDto;
  ended: boolean;
}

/** The subscription an enable established. */
export interface SubscribedView {
  subscription: string;
  actual_mode: NotificationModeStateDto | null;
}

/** One item on a subscription lane. */
export type NotificationEvent =
  | {
      kind: "value";
      connection: string;
      session: string;
      subscription: string;
      characteristic: string;
      /** Base64. */
      value: string;
    }
  | {
      kind: "ended";
      connection: string;
      session: string;
      subscription: string;
      reason: NotificationEndReasonDto;
    };

/** One companion-presence transition. `present` never means connected. */
export interface CompanionPresenceView {
  present: boolean;
  key: string;
  local_name: string | null;
}

/** One adopted inventory key. Nothing is connected until `beginConnect`. */
export interface PeripheralView {
  peripheral: string;
}

/** How one link ended, as this window observed it. */
export interface ConnectionEndedView {
  connection: string;
  by: ConnectionEndByDto;
  error: string | null;
}

/** What `shutdown` proved: the native resources retired, by name. */
export type ShutdownView = Record<string, number>;

/** A stop handle for the JavaScript watchers; it only stops the local loop. */
export type StopListening = () => void;

/** The adapter snapshot and the version that identifies it. */
export interface AdapterNextView {
  adapter: AdapterView;
  version: number;
}

function call<T>(
  command: (typeof COMMANDS)[number],
  args: Record<string, unknown> = {},
): Promise<T> {
  return invoke<T>(`plugin:${PLUGIN_NAME}|${command}`, args);
}

/**
 * The guest half of a submission: the numeric id becomes `{ wait, cancel }`.
 *
 * `project` is the per-verb view the native side projected (a read's base64, an MTU snapshot, an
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
    cancel: () => call<CancelView>("cancel_operation", { operation }),
  };
}

function bytesView(raw: unknown): string {
  return (raw as { value: string }).value;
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

/** The adapter snapshot and its version. Pass the version to {@link adapterNext} to wait. */
export function adapterNext(after: number, timeoutMs?: number): Promise<AdapterNextView> {
  return call("adapter_next", { after, timeoutMs });
}

/** Retires the owner and reports the resources it released. Call it once, on the exit path. */
export function shutdown(): Promise<ShutdownView> {
  return call("shutdown");
}

/** Submits a radio power change. Adapter state arrives on {@link watchAdapter}. */
export async function beginAdapterControl(enabled: boolean): Promise<Capability<void>> {
  const submitted = await call<Operation>("begin_adapter_control", { enabled });
  return capability(submitted.operation, () => undefined);
}

// Scan.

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
  const submitted = await call<Operation>("begin_scan", {
    millis: options.millis,
    filters: options.filters,
  });
  const operation = submitted.operation;
  let scanning = false;
  return {
    operation,
    async waitUntilStarted(timeoutMs?: number) {
      const started = await call<ScanStartedView>("wait_scan_started", {
        operation,
        timeoutMs,
      });
      scanning = true;
      return started;
    },
    cancelStart: () => call<CancelView>("cancel_operation", { operation }),
    async nextEvent(timeoutMs?: number) {
      const item = await call<ScanEvent>("scan_next", { timeoutMs });
      if (item.kind === "ended") scanning = false;
      return item;
    },
    async beginStop() {
      const stop = await call<Operation>("begin_scan_stop");
      return capability<void>(stop.operation, () => undefined);
    },
    isScanning: () => scanning,
  };
}

// Connections.

async function submitConnect(peripheral: string, autoConnect: boolean): Promise<Capability<ConnectionView>> {
  const command = autoConnect ? "begin_auto_connect" : "begin_connect";
  const submitted = await call<Operation>(command, { peripheral });
  return {
    operation: submitted.operation,
    wait: (timeoutMs?: number) =>
      call<ConnectionView>("wait_connect", { operation: submitted.operation, timeoutMs }),
    cancel: () => call<CancelView>("cancel_operation", { operation: submitted.operation }),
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

/** Reads one characteristic. The value is base64, exactly as the BLE contract carries bytes. */
export async function beginReadCharacteristic(where: {
  connection: string;
  session: string;
  characteristic: string;
}): Promise<Capability<string>> {
  const submitted = await call<Operation>("begin_read_characteristic", where);
  return capability(submitted.operation, bytesView);
}

export async function beginWriteCharacteristic(
  where: { connection: string; session: string; characteristic: string },
  value: string,
  writeType: WriteTypeDto,
): Promise<Capability<void>> {
  const submitted = await call<Operation>("begin_write_characteristic", {
    ...where,
    value,
    writeType,
  });
  return capability(submitted.operation, () => undefined);
}

export async function beginReadDescriptor(where: {
  connection: string;
  session: string;
  characteristic: string;
  descriptor: string;
}): Promise<Capability<string>> {
  const submitted = await call<Operation>("begin_read_descriptor", where);
  return capability(submitted.operation, bytesView);
}

/** A write receipt is not a read-back; read the descriptor to see what the peer holds. */
export async function beginWriteDescriptor(
  where: { connection: string; session: string; characteristic: string; descriptor: string },
  value: string,
): Promise<Capability<void>> {
  const submitted = await call<Operation>("begin_write_descriptor", { ...where, value });
  return capability(submitted.operation, () => undefined);
}

/** Connected RSSI. A bounded request, not a subscription. */
export async function beginReadRssi(connection: string): Promise<Capability<number>> {
  const submitted = await call<Operation>("begin_read_rssi", { connection });
  return capability(submitted.operation);
}

export async function beginQueryMtu(connection: string): Promise<Capability<MtuView>> {
  const submitted = await call<Operation>("begin_query_mtu", { connection });
  return capability(submitted.operation);
}

/** The result is the platform's snapshot after the request, never an echo of `mtu`. */
export async function beginRequestMtu(
  connection: string,
  mtu: number,
): Promise<Capability<MtuView>> {
  const submitted = await call<Operation>("begin_request_mtu", { connection, mtu });
  return capability(submitted.operation);
}

/** Acceptance only: no platform reports the effective scheduling back. */
export async function beginSetConnectionPriority(
  connection: string,
  priority: ConnectionPriorityDto,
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
    cancel: () => call<CancelView>("cancel_operation", { operation }),
    nextState: (timeoutMs?: number) => call<BondStateView>("bond_next", { operation, timeoutMs }),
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
  kind: DeviceQueryKindDto,
  services: string[] = [],
): Promise<Capability<DeviceDto[]>> {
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
export async function adoptPlatform(platformId: string): Promise<Capability<PeripheralView>> {
  const submitted = await call<Operation>("adopt_platform", { platformId });
  return capability(submitted.operation);
}

/** One companion association. A platform without a companion model rejects. */
export async function beginCompanionAssociation(
  serviceUuids: string[] = [],
  displayName?: string,
): Promise<Capability<void>> {
  const submitted = await call<Operation>("begin_companion_association", {
    serviceUuids,
    displayName,
  });
  return capability(submitted.operation, () => undefined);
}

/** Opens the window's companion-presence lane. Presence is an association fact, not a link. */
export function beginCompanionPresence(): Promise<void> {
  return call("begin_companion_presence");
}

/** The next companion-presence transition. */
export function companionPresenceNext(timeoutMs?: number): Promise<CompanionPresenceView> {
  return call("companion_presence_next", { timeoutMs });
}

// Subscriptions.

/**
 * Submits an enable-subscription and resolves with its cursor.
 *
 * The delivery lane is registered with the enable, so a value the peer sent while this submission
 * was pending is already readable. `beginDisable` is the only way to retire it: an end stays
 * readable until then.
 */
export async function beginSubscription(
  where: { connection: string; session: string; characteristic: string },
  mode: NotificationModeDto,
): Promise<SubscriptionLane> {
  const submitted = await call<Operation>("begin_subscription", { ...where, mode });
  const operation = submitted.operation;
  // The id exists only once the enable settles; the native lane is already bound to it, so a pull
  // or disable before `waitUntilEnabled` is a caller bug, reported as such.
  let subscription: string | undefined;
  const requireId = (): string => {
    if (subscription === undefined) {
      throw {
        domain: "input",
        code: "subscription_not_enabled",
        message: "call waitUntilEnabled before pulling or disabling this subscription",
      } satisfies Failure;
    }
    return subscription;
  };
  return {
    operation,
    async waitUntilEnabled(timeoutMs?: number) {
      const confirmed = await call<SubscribedView>("wait_subscription_enabled", {
        operation,
        timeoutMs,
      });
      subscription = confirmed.subscription;
      return confirmed;
    },
    cancel: () => call<CancelView>("cancel_operation", { operation }),
    nextEvent: (timeoutMs?: number) =>
      call<NotificationEvent>("subscription_next", {
        ...where,
        subscription: requireId(),
        timeoutMs,
      }),
    async beginDisable() {
      const disabled = await call<Operation>("begin_disable_subscription", {
        connection: where.connection,
        session: where.session,
        subscription: requireId(),
      });
      return capability<void>(disabled.operation, () => undefined);
    },
  };
}

/** The plugin's own idle bound for a watcher pull; a timeout is not a terminal. */
const WATCH_TIMEOUT_MS = 30_000;

/**
 * Adapter state changes, as JavaScript sugar over {@link adapterNext}.
 *
 * It reads the current version and delivers every later change, and stops on owner retirement.
 * Seed the UI from `initialize()`/`status()`; this watcher reports changes only. The stop handle
 * ends only this local loop; the native lane is independent and keeps no queue.
 */
export async function watchAdapter(
  onEvent: (adapter: AdapterView) => void,
): Promise<StopListening> {
  let version = (await status()).adapter_version;
  let stopped = false;
  void (async () => {
    while (!stopped) {
      try {
        const next = await adapterNext(version, WATCH_TIMEOUT_MS);
        version = next.version;
        if (!stopped) onEvent(next.adapter);
      } catch (error) {
        if (!isIdle(error)) stopped = true;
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
 * started. A timeout is idle and retried; retirement or an unknown link stops the watcher.
 */
export async function watchEnd(
  connection: string,
  onEvent: (event: ConnectionEndedView) => void,
): Promise<StopListening> {
  let stopped = false;
  void (async () => {
    while (!stopped) {
      try {
        const end = await connectionEnd(connection, WATCH_TIMEOUT_MS);
        if (!stopped) onEvent(end);
        return;
      } catch (error) {
        if (!isIdle(error)) stopped = true;
      }
    }
  })();
  return () => {
    stopped = true;
  };
}
