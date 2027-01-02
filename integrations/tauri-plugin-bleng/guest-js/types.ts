// `binding::shared-js-update` projects the Rust-generated contract into this package
// so source clients and installed guests resolve the same types.
import type {
  AdapterSnapshot,
  AdapterState,
  AndroidScanOptions,
  AuthorizationState,
  BlePhy,
  BondState,
  CancelOutcome,
  CodedPhyOption,
  CompanionPresence,
  ConnectionEndReason,
  ConnectionPriority,
  DeviceQueryKind,
  DeviceRecord,
  FailureDomain,
  GattService,
  MtuInfo,
  NotificationEndReason,
  NotificationMode,
  NotificationModeRequest,
  OperationFailure,
  PhyInfo,
  PhyMask,
  PhyPreference,
  Platform,
  PlatformErrorDetails,
  ScanFilters,
  ScanState,
  WriteType,
} from "./core-types";

export type {
  AdapterSnapshot,
  AdapterState,
  AndroidScanOptions,
  AuthorizationState,
  BlePhy,
  BondState,
  CancelOutcome,
  CodedPhyOption,
  CompanionPresence,
  ConnectionEndReason,
  ConnectionPriority,
  DeviceQueryKind,
  DeviceRecord,
  FailureDomain,
  GattService,
  MtuInfo,
  NotificationEndReason,
  NotificationMode,
  NotificationModeRequest,
  PhyInfo,
  PhyMask,
  PhyPreference,
  Platform,
  PlatformErrorDetails,
  ScanFilters,
  ScanState,
  WriteType,
};

/** The plugin accepts omitted scan predicates and fills them from the shared core defaults. */
export type ScanFiltersInput = Omit<Partial<ScanFilters>, "android"> & {
  android?: Partial<AndroidScanOptions> | null;
};

/** One command failure. Branch on `code`; `message` is display only. */
export type Failure = OperationFailure;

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
export interface CancelView {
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

export interface RawManufacturerDataView {
  companyId: number;
  payload: string;
}

export interface RawServiceDataView {
  serviceUuid: string;
  payload: string;
}

export type ScanEnded = {
  kind: "ended";
  session: string;
  /** Display-only alias of failure.message, or null on a clean end. */
  error: string | null;
} & (
  | { reason: "failed"; failure: Failure }
  | { reason: Exclude<ScanEndReason, "failed">; failure?: never }
);

export type RawScanEvent =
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

/** One raw item on a subscription lane before base64 decoding. */
export type RawNotificationEvent =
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
import type { AbortSignalLike } from "./transport";
export interface RunOptions {
  timeoutMs?: number | undefined;
  signal?: AbortSignalLike | undefined;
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

/**
 * The radio permission, in the vocabulary {@link StartView.adapter} reports.
 *
 * `notDetermined` means asking raises a dialog; `denied` means it will not (the user answered
 * definitively, or the platform refused in a way it will not revisit).
 */
export interface PermissionsView {
  state: AuthorizationState;
}
