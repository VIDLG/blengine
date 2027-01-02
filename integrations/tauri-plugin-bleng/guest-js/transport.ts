import { invoke } from "@tauri-apps/api/core";
import type { BlengOperation } from "./bleng-types";
import { BlengError, isFailure } from "./errors";
import {
  scanInteger,
  validateMtu,
  validateOptionalDuration,
  validatePhyPreference,
} from "./shared-js";
import type {
  CancelOutcome,
  CancelView,
  Capability,
  ScanFiltersInput,
} from "./types";

/**
 * The subset of the standard `AbortSignal` accepted by {@link run}.
 *
 * A DOM/RN `AbortSignal` (from `new AbortController().signal`) is structurally assignable.
 */
export interface AbortSignalLike {
  readonly aborted: boolean;
  addEventListener(type: "abort", listener: () => void, options?: { once?: boolean }): void;
  removeEventListener(type: "abort", listener: () => void): void;
}

/** Options accepted by {@link run}. */
export interface BlengRunOptions {
  timeoutMs?: number | undefined;
  signal?: AbortSignalLike | undefined;
}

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

export type Command = (typeof COMMANDS)[number];

/** Default bounded wait budget (10 seconds), matching React Native and Flutter. */
export const DEFAULT_OPERATION_TIMEOUT_MS = 10_000;

/** The plugin's own idle bound for a watcher pull; a timeout is not a terminal. */
export const WATCH_TIMEOUT_MS = 30_000;

const MAX_BATCH_LIMIT = 256;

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
export function validateScanFilters({
  companyId,
  manufacturerData,
  minRssi,
  android,
}: ScanFiltersInput): void {
  if (companyId != null) scanInteger("companyId", companyId, BlengError);
  if (manufacturerData != null) {
    scanInteger("manufacturerData.companyId", manufacturerData.companyId, BlengError);
  }
  if (minRssi != null) scanInteger("minRssi", minRssi, BlengError);
  if (android?.reportDelayMs != null) {
    scanInteger("android.reportDelayMs", android.reportDelayMs, BlengError);
  }
}

export function validateArgs(args: Record<string, unknown>): void {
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

export async function call<T>(command: Command, args: Record<string, unknown> = {}): Promise<T> {
  validateArgs(args);
  return invokeCommand<T>(command, args);
}

export async function invokeCommand<T>(
  command: Command,
  args: Record<string, unknown>,
): Promise<T> {
  try {
    return await invoke<T>(`plugin:${PLUGIN_NAME}|${command}`, args);
  } catch (error) {
    if (error instanceof BlengError) throw error;
    if (isFailure(error)) throw new BlengError(error);
    throw error;
  }
}

/**
 * Waits for a submitted {@link BlengOperation} or {@link Capability}, forwarding an optional
 * {@link AbortSignalLike} to `operation.cancel()`.
 */
export async function run<T>(
  operation: BlengOperation<T>,
  options: BlengRunOptions = {},
): Promise<T> {
  const { timeoutMs, signal } = options;
  validateOptionalDuration(timeoutMs, "timeoutMs", BlengError);
  const onAbort = () => {
    void operation.cancel().catch(() => undefined);
  };
  if (signal !== undefined) {
    if (signal.aborted) {
      onAbort();
    } else {
      signal.addEventListener("abort", onAbort, { once: true });
    }
  }
  try {
    return await operation.wait(timeoutMs);
  } finally {
    signal?.removeEventListener("abort", onAbort);
  }
}

export function cancelOperation(operation: number): Promise<CancelOutcome> {
  return call<CancelView>("cancel_operation", { operation }).then((view) => view.outcome);
}

/**
 * The guest half of a submission: the numeric id becomes `{ wait, cancel }`.
 *
 * `project` is the per-verb view the native side projected (a read's bytes, an MTU snapshot, an
 * empty acknowledgement) — the submission already fixed the type, so a wrapper never has to guess.
 */
export function capability<T>(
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
