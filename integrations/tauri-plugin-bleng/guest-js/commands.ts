/**
 * Low-level Tauri IPC command surface for `tauri-plugin-bleng` (`@blengine/tauri/commands`).
 *
 * Prefer the primary `@blengine/tauri` entry (`createBlengCentral()`) for cross-platform BLE
 * application code shared with `@blengine/react-native`. Use this subpath when integrating with
 * Tauri-specific host controls (`checkPermissions`, `requestPermissions`, `status`, raw string
 * operation/connection handles, or `COMMANDS` / `PLUGIN_NAME` metadata).
 */

import { bytesView, encodeBase64 } from "./codec";
import { BlengError, isBlengTimeout } from "./errors";
import { WATCH_TIMEOUT_MS, call, cancelOperation, capability } from "./transport";
import type {
  AdapterNextView,
  AdapterView,
  BondCapability,
  BondProgress,
  BondView,
  Capability,
  CloseView,
  ConnectionEndedView,
  ConnectionPriority,
  ConnectionView,
  DeviceQueryKind,
  DeviceRecord,
  GattView,
  MtuInfo,
  Operation,
  PeripheralView,
  PermissionsView,
  PhyInfo,
  PhyPreference,
  StartView,
  StopListening,
  WriteType,
} from "./types";

export * from "./types";
export { BlengError, isBlengError, isBlengTimeout, isFailure, isIdle } from "./errors";
export { COMMANDS, DEFAULT_OPERATION_TIMEOUT_MS, PLUGIN_NAME, run } from "./transport";
export {
  beginCompanionPresence,
  beginScan,
  beginStopScan,
  beginSubscription,
  companionPresenceNext,
  detachCompanionPresence,
} from "./lanes";

// Session and adapter.

/** Resolves once an owner exists and its adapter state is known. */
export function initialize(): Promise<StartView> {
  return call("initialize");
}

/** The same snapshot, taken now. */
export function status(): Promise<StartView> {
  return call("status");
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
  if (!Number.isSafeInteger(after) || after < 0) {
    return Promise.reject(
      new BlengError({
        domain: "input",
        code: "invalid_id",
        message: "adapter version must be a non-negative integer",
      }),
    );
  }
  return call("adapter_next", { after, timeoutMs });
}

/** Retires the owner and reports the resources it released. Call it once, on the exit path (the command keeps its own name). */
export function close(): Promise<CloseView> {
  return call("shutdown");
}

/**
 * Adapter state changes, as JavaScript sugar over `adapterNext`.
 *
 * Pass `fromVersion` from `initialize()`/`status()` to avoid missing transitions between seeding
 * the UI and starting this watcher; when omitted, reads the current version from `status()`.
 */
export async function watchAdapter(
  onEvent: (adapter: AdapterView) => void,
  fromVersion?: number,
  onError?: (error: unknown) => void,
): Promise<StopListening> {
  if (fromVersion !== undefined && (!Number.isSafeInteger(fromVersion) || fromVersion < 0)) {
    throw new BlengError({
      domain: "input",
      code: "invalid_id",
      message: "adapter version must be a non-negative integer",
    });
  }
  let version = fromVersion ?? (await call<StartView>("status")).adapterVersion;
  let stopped = false;
  void (async () => {
    while (!stopped) {
      let next: AdapterNextView;
      try {
        next = await call<AdapterNextView>("adapter_next", {
          after: version,
          timeoutMs: WATCH_TIMEOUT_MS,
        });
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
 * A link's end, as JavaScript sugar over `connectionEnd`.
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
        end = await call<ConnectionEndedView>("connection_end", {
          connection,
          timeoutMs: WATCH_TIMEOUT_MS,
        });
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

// Connections.

async function submitConnect(
  peripheral: string,
  autoConnect: boolean,
): Promise<Capability<ConnectionView>> {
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
 * webview reload does not lose the fact — and otherwise waits for it up to `timeoutMs`.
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
  if (
    !(value instanceof Uint8Array) &&
    Object.prototype.toString.call(value) !== "[object Uint8Array]"
  ) {
    throw new BlengError({
      domain: "input",
      code: "invalid_value",
      message: "write value must be a Uint8Array",
    });
  }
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
  if (!(value instanceof Uint8Array) && Object.prototype.toString.call(value) !== "[object Uint8Array]") {
    throw new BlengError({
      domain: "input",
      code: "invalid_value",
      message: "descriptor write value must be a Uint8Array",
    });
  }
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
