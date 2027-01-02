import type {
  BlengAdapterEvent,
  BlengAdapterObservation,
  BlengAdapterSnapshot,
  BlengBond,
  BlengBondProgress,
  BlengBondState,
  BlengCancelOutcome,
  BlengCentral,
  BlengCompanionPresence,
  BlengCompanionPresenceEvent,
  BlengConnection,
  BlengConnectionPriority,
  BlengDeviceInfo,
  BlengDeviceQueryKind,
  BlengEnd,
  BlengEventsOptions,
  BlengGattCharacteristic,
  BlengGattDescriptor,
  BlengGattService,
  BlengGattSession,
  BlengMtuInfo,
  BlengNotificationMode,
  BlengNotificationModeRequest,
  BlengOperation,
  BlengPeripheral,
  BlengPhyInfo,
  BlengPhyPreference,
  BlengScan,
  BlengScanAdvertisement,
  BlengScanEvent,
  BlengScanOptions,
  BlengSubscription,
  BlengSubscriptionEvent,
  BlengWriteType,
} from "./bleng-types";
import { bytesView, encodeBase64 } from "./codec";
import { BlengError, isFailure, toBlengFailureInfo } from "./errors";
import {
  beginCompanionPresence as tauriBeginCompanionPresence,
  beginScan as tauriBeginScan,
  beginSubscription as tauriBeginSubscription,
} from "./lanes";
import {
  attachSymbolDispose,
  pullEvents,
  validateMtu,
  validateOptionalDuration,
  validatePhyPreference,
} from "./shared-js";
import {
  WATCH_TIMEOUT_MS,
  call,
  cancelOperation,
  capability,
  validateScanFilters,
  type Command,
} from "./transport";
import type {
  GattCharacteristic,
  GattDescriptor,
} from "./core-types";
import type {
  AdapterNextView,
  AdapterView,
  BondCapability,
  BondProgress,
  BondView,
  Capability,
  CloseView,
  CompanionPresence,
  ConnectionEndedView,
  ConnectionView,
  DeviceRecord,
  GattService,
  GattView,
  MtuInfo,
  NotificationModeRequest,
  Operation,
  PeripheralView,
  ScanEvent,
  ScanFiltersInput,
  ScanLane,
  StartView,
  SubscriptionLane,
} from "./types";

function toBlengAdapterSnapshot(adapter: AdapterView): BlengAdapterSnapshot {
  const snapshot: BlengAdapterSnapshot = {
    state: adapter.state,
    scanAuthorization: adapter.scanAuthorization,
    connectionAuthorization: adapter.connectionAuthorization,
  };
  if (adapter.name != null) {
    snapshot.name = adapter.name;
  }
  return snapshot;
}

function toBlengDeviceInfo(record: DeviceRecord): BlengDeviceInfo {
  const info: BlengDeviceInfo = {
    key: record.key,
    connected: record.connected,
    bonded: record.bonded,
  };
  if (record.platformId != null) info.platformId = record.platformId;
  if (record.localName != null) info.localName = record.localName;
  return info;
}

function toBlengMtuInfo(info: MtuInfo): BlengMtuInfo {
  const out: BlengMtuInfo = {};
  if (info.mtu != null) out.mtu = info.mtu;
  if (info.maximumWriteWithResponse != null) {
    out.maximumWriteWithResponse = info.maximumWriteWithResponse;
  }
  if (info.maximumWriteWithoutResponse != null) {
    out.maximumWriteWithoutResponse = info.maximumWriteWithoutResponse;
  }
  return out;
}

function toBlengEnd(end: ConnectionEndedView): BlengEnd {
  const out: BlengEnd = { reason: end.reason };
  if (end.failure != null) {
    out.failure = toBlengFailureInfo(end.failure);
  }
  return out;
}

const CENTRAL_BATCH_SIZE = 64;

function toBridgeError(error: unknown): BlengError {
  if (error instanceof BlengError) return error;
  if (isFailure(error)) return new BlengError(error);
  return new BlengError({
    domain: "delivery",
    code: "bridge_failure",
    message: error instanceof Error ? error.message : String(error),
  });
}

async function centralCall<T>(command: Command, args: Record<string, unknown> = {}): Promise<T> {
  try {
    return await call<T>(command, args);
  } catch (error) {
    throw toBridgeError(error);
  }
}

function isOwnerRetiredCode(code: string): boolean {
  return (
    code === "bleng.closed" ||
    code === "delivery.owner_retired" ||
    code === "central.closed" ||
    code === "adapter.owner_retired" ||
    code === "companion.presence_owner_retired"
  );
}

function isOverflowCode(code: string): boolean {
  return (
    code === "delivery.advertisement_overflow" ||
    code === "delivery.byte_overflow" ||
    code === "delivery.value_overflow" ||
    code === "delivery.snapshot_overflow" ||
    code === "delivery.presence_overflow" ||
    code === "delivery.stop_data_overflow" ||
    code === "delivery.pending_event_overflow"
  );
}

function toWireNotificationMode(
  mode: BlengNotificationModeRequest | undefined,
): NotificationModeRequest {
  if (mode === undefined || mode === "platformDefault") return "platformDefault";
  if (mode === "requireNotification") return "notification";
  if (mode === "requireIndication") return "indication";
  throw new BlengError({
    domain: "input",
    code: "invalid_notification_mode",
    message: `invalid notification mode: ${String(mode)}`,
  });
}

function isUint8ArrayLike(value: unknown): value is Uint8Array {
  return (
    value instanceof Uint8Array || Object.prototype.toString.call(value) === "[object Uint8Array]"
  );
}

function toTauriScanFilters(options: BlengScanOptions | undefined): ScanFiltersInput | undefined {
  if (options === undefined) return undefined;
  if (options === null || typeof options !== "object" || Array.isArray(options)) {
    throw new BlengError({
      domain: "input",
      code: "invalid_scan_options",
      message: "scan options must be an object",
    });
  }
  const filters: ScanFiltersInput = {};
  if (options.serviceUuids !== undefined) {
    if (
      !Array.isArray(options.serviceUuids) ||
      options.serviceUuids.some((uuid) => typeof uuid !== "string")
    ) {
      throw new BlengError({
        domain: "input",
        code: "invalid_scan_options",
        message: "serviceUuids must be an array of strings",
      });
    }
    filters.serviceUuids = options.serviceUuids;
  }
  if (options.namePrefix !== undefined) filters.namePrefix = options.namePrefix;
  if (options.exactName !== undefined) filters.exactName = options.exactName;
  if (options.companyId !== undefined) filters.companyId = options.companyId;
  if (options.minRssi !== undefined) filters.minRssi = options.minRssi;
  if (options.allowDuplicates !== undefined) filters.allowDuplicates = options.allowDuplicates;
  if (options.manufacturerData !== undefined) {
    const mf = options.manufacturerData;
    if (mf === null || typeof mf !== "object" || !isUint8ArrayLike(mf.data)) {
      throw new BlengError({
        domain: "input",
        code: "invalid_scan_options",
        message: "manufacturerData.data must be a Uint8Array",
      });
    }
    if (mf.mask !== undefined && !isUint8ArrayLike(mf.mask)) {
      throw new BlengError({
        domain: "input",
        code: "invalid_scan_options",
        message: "manufacturerData.mask must be a Uint8Array",
      });
    }
    filters.manufacturerData = {
      companyId: mf.companyId,
      data: encodeBase64(mf.data),
      mask: mf.mask !== undefined ? encodeBase64(mf.mask) : null,
    };
  }
  if (options.android !== undefined) {
    if (options.android === null || typeof options.android !== "object") {
      throw new BlengError({
        domain: "input",
        code: "invalid_scan_options",
        message: "android scan options must be an object",
      });
    }
    const android: NonNullable<ScanFiltersInput["android"]> = {};
    if (options.android.scanMode !== undefined) android.scanMode = options.android.scanMode;
    if (options.android.phy !== undefined) android.phy = options.android.phy;
    if (options.android.reportDelayMs !== undefined) {
      android.reportDelayMs = options.android.reportDelayMs;
    }
    if (options.android.legacy !== undefined) android.legacy = options.android.legacy;
    filters.android = android;
  }
  return filters;
}

function deferredOperation<Raw, Out>(
  submit: Promise<Capability<Raw>>,
  map: (raw: Raw) => Out,
): BlengOperation<Out> {
  // Attach a no-op rejection handler so dropping a capability never triggers an unhandled rejection.
  submit.catch(() => undefined);
  return {
    async wait(timeoutMs?: number): Promise<Out> {
      try {
        const cap = await submit;
        return map(await cap.wait(timeoutMs));
      } catch (error) {
        throw toBridgeError(error);
      }
    },
    async cancel(): Promise<BlengCancelOutcome> {
      try {
        const cap = await submit;
        return await cap.cancel();
      } catch (error) {
        throw toBridgeError(error);
      }
    },
  };
}

function deferredBond(submit: Promise<BondCapability>): BlengBond {
  submit.catch(() => undefined);
  return {
    async wait(timeoutMs?: number): Promise<BlengBondState> {
      try {
        const cap = await submit;
        return (await cap.wait(timeoutMs)).state;
      } catch (error) {
        throw toBridgeError(error);
      }
    },
    async cancel(): Promise<BlengCancelOutcome> {
      try {
        const cap = await submit;
        return await cap.cancel();
      } catch (error) {
        throw toBridgeError(error);
      }
    },
    async nextState(timeoutMs?: number): Promise<BlengBondProgress> {
      try {
        const cap = await submit;
        const progress: BondProgress = await cap.nextState(timeoutMs);
        return progress;
      } catch (error) {
        throw toBridgeError(error);
      }
    },
  };
}

function assertUint8Array(value: Uint8Array, message: string): void {
  if (!isUint8ArrayLike(value)) {
    throw new BlengError({
      domain: "input",
      code: "invalid_value",
      message,
    });
  }
}

interface PeripheralIdentity {
  owner: TauriCentralOwner;
  key: string;
}

interface ConnectionIdentity {
  owner: TauriCentralOwner;
  id: string;
}

interface SessionIdentity {
  owner: TauriCentralOwner;
  connectionId: string;
  sessionId: string;
}

const peripheralIdentities = new WeakMap<BlengPeripheral, PeripheralIdentity>();
const connectionIdentities = new WeakMap<BlengConnection, ConnectionIdentity>();
const sessionIdentities = new WeakMap<BlengGattSession, SessionIdentity>();

function createEventsIterable<TEvent>(
  nextEvent: (timeoutMs: number, token: symbol) => Promise<TEvent>,
  isTerminal: (event: TEvent) => boolean,
  detach: () => void,
  ownsPull: (token: symbol) => boolean,
  options: BlengEventsOptions = {},
): AsyncIterable<TEvent> {
  const pollTimeoutMs =
    validateOptionalDuration(options.timeoutMs, "timeoutMs", BlengError) ?? WATCH_TIMEOUT_MS;
  return {
    [Symbol.asyncIterator](): AsyncIterator<TEvent> {
      const token = Symbol();
      return pullEvents(
        () => nextEvent(pollTimeoutMs, token),
        isTerminal,
        () => {
          try {
            detach();
          } catch {
            // Best-effort observation cleanup.
          }
        },
        isFailure,
        () => ownsPull(token),
      )[Symbol.asyncIterator]();
    },
  };
}

type CentralState = "idle" | "starting" | "running" | "closing" | "closed";

class TauriCentralOwner implements BlengCentral {
  private state: CentralState = "idle";
  private adapterVersion = 0;
  private adapterSnapshot: BlengAdapterSnapshot | undefined;
  private startingPromise: Promise<BlengAdapterSnapshot> | undefined;
  private closeRequested = false;
  private closePromise: Promise<void> | undefined;
  private closeFailure: BlengError | undefined;
  private startupFailure: BlengError | undefined;

  get isClosed(): boolean {
    return this.state === "closed";
  }

  private assertRunning(): void {
    if (this.state === "running") return;
    if (this.state === "closed" || this.state === "closing" || this.closeRequested) {
      throw new BlengError({
        domain: "lifecycle",
        code: "central.closed",
        message: "The central is closed; create and initialize a new owner to use Bluetooth again.",
      });
    }
    if (this.startupFailure !== undefined) {
      throw this.startupFailure;
    }
    throw new BlengError({
      domain: "lifecycle",
      code: "owner_uninitialized",
      message: "call initialize() and wait for it to resolve before using this central",
    });
  }

  async initialize(): Promise<BlengAdapterSnapshot> {
    if (this.state === "closed" || this.state === "closing" || this.closeRequested) {
      throw new BlengError({
        domain: "lifecycle",
        code: "central.closed",
        message: "The central is closed; create and initialize a new owner to use Bluetooth again.",
      });
    }
    if (this.state === "running" && this.adapterSnapshot !== undefined) {
      return { ...this.adapterSnapshot };
    }
    if (this.startingPromise !== undefined) {
      return this.startingPromise;
    }
    this.state = "starting";
    const pending = (async () => {
      try {
        const start = await centralCall<StartView>("initialize");
        const snapshot = toBlengAdapterSnapshot(start.adapter);
        this.adapterVersion = start.adapterVersion;
        this.adapterSnapshot = snapshot;
        this.startupFailure = undefined;
        if (this.closeRequested) {
          throw new BlengError({
            domain: "lifecycle",
            code: "central.closed",
            message:
              "The central is closed; create and initialize a new owner to use Bluetooth again.",
          });
        }
        this.state = "running";
        return { ...snapshot };
      } catch (error) {
        const bridged = toBridgeError(error);
        if (!this.closeRequested) {
          this.state = "idle";
          this.startupFailure = bridged;
        }
        throw bridged;
      } finally {
        this.startingPromise = undefined;
      }
    })();
    this.startingPromise = pending;
    return pending;
  }

  async close(): Promise<void> {
    if (this.state === "closed") {
      if (this.closeFailure !== undefined) {
        throw this.closeFailure;
      }
      return;
    }
    if (this.closePromise !== undefined) {
      return this.closePromise;
    }
    if (this.state === "idle" && this.startingPromise === undefined) {
      this.closeRequested = true;
      this.state = "closed";
      return;
    }
    this.closeRequested = true;
    const inFlightStart = this.startingPromise;
    this.state = "closing";
    const retiring = (async () => {
      let startSucceeded = inFlightStart === undefined;
      if (inFlightStart !== undefined) {
        try {
          await inFlightStart;
          startSucceeded = true;
        } catch (error) {
          // If initialize itself failed (not because closeRequested aborted it after native init),
          // native host was never initialized and shutdown does not need to run.
          startSucceeded = this.adapterSnapshot !== undefined;
          void error;
        }
      }
      if (!startSucceeded) {
        this.state = "closed";
        return;
      }
      try {
        const receipt = await centralCall<CloseView>("shutdown");
        const remaining = Object.entries(receipt).filter(([, count]) => count > 0);
        this.state = "closed";
        if (remaining.length > 0) {
          const detail = remaining.map(([k, v]) => `${k}=${v}`).join(", ");
          const err = new BlengError({
            domain: "lifecycle",
            code: "central.resources_not_zero",
            message: `Native resources remained after shutdown: ${detail}`,
          });
          this.closeFailure = err;
          throw err;
        }
      } catch (error) {
        const bridged = toBridgeError(error);
        this.closeFailure = bridged;
        this.state = "closed";
        throw bridged;
      } finally {
        this.closePromise = undefined;
      }
    })();
    this.closePromise = retiring;
    return retiring;
  }

  beginScan(options?: BlengScanOptions): BlengScan {
    this.assertRunning();
    const owner = this;
    const filters = toTauriScanFilters(options);
    if (filters !== undefined) {
      validateScanFilters(filters);
    }
    const lanePromise: Promise<ScanLane> = tauriBeginScan(
      filters === undefined ? {} : { filters },
    );
    lanePromise.catch(() => undefined);

    let scanning = false;
    let started = false;
    let detached = false;
    let pendingToken: symbol | undefined;
    const queued: BlengScanEvent[] = [];

    const projectScanEvent = (raw: ScanEvent): BlengScanEvent => {
      if (raw.kind === "ended") {
        scanning = false;
        const ended: BlengEnd = { reason: raw.reason };
        if (raw.reason === "failed") {
          ended.failure = toBlengFailureInfo(raw.failure);
        }
        return { kind: "ended", ended };
      }
      const peripheral = this.makePeripheral(
        raw.peripheral,
        raw.name ?? undefined,
        Promise.resolve(raw.peripheral),
      );
      const advertisement: BlengScanAdvertisement = {
        peripheral,
        advertisedServices: raw.services,
        manufacturerData: raw.manufacturerData ?? [],
        serviceData: raw.serviceData ?? [],
      };
      if (raw.name != null) advertisement.localName = raw.name;
      if (raw.rssi != null) advertisement.rssi = raw.rssi;
      if (raw.connectable != null) advertisement.connectable = raw.connectable;
      return { kind: "advertisement", advertisement };
    };

    const pullNext = async (timeoutMs?: number, token?: symbol): Promise<BlengScanEvent> => {
      validateOptionalDuration(timeoutMs, "timeoutMs", BlengError);
      if (detached) {
        return { kind: "ended", ended: { reason: "detached" } };
      }
      if (owner.state === "closed" || owner.state === "closing" || owner.closeRequested) {
        scanning = false;
        queued.length = 0;
        return { kind: "ended", ended: { reason: "ownerClosed" } };
      }
      if (queued.length > 0) {
        return queued.shift()!;
      }
      if (pendingToken !== undefined) {
        throw new BlengError({
          domain: "delivery",
          code: "delivery.pull_busy",
          message: "another scan pull is pending",
        });
      }
      const activeToken = token ?? Symbol();
      pendingToken = activeToken;
      try {
        const lane = await lanePromise;
        if (detached) {
          return { kind: "ended", ended: { reason: "detached" } };
        }
        const batch = await lane.nextEvents(CENTRAL_BATCH_SIZE, timeoutMs);
        if (detached) {
          return { kind: "ended", ended: { reason: "detached" } };
        }
        for (const item of batch) {
          queued.push(projectScanEvent(item));
        }
        return queued.shift()!;
      } catch (error) {
        if (detached) {
          return { kind: "ended", ended: { reason: "detached" } };
        }
        const bridged = toBridgeError(error);
        if (bridged.code === "delivery.detached") {
          scanning = false;
          return { kind: "ended", ended: { reason: "detached" } };
        }
        if (isOwnerRetiredCode(bridged.code)) {
          scanning = false;
          return { kind: "ended", ended: { reason: "ownerClosed" } };
        }
        if (isOverflowCode(bridged.code)) {
          scanning = false;
          return { kind: "ended", ended: { reason: "overflowed" } };
        }
        if (
          bridged.code !== "bleng.timeout" &&
          bridged.code !== "invalid_timeout" &&
          bridged.code !== "delivery.pull_busy"
        ) {
          scanning = false;
        }
        throw bridged;
      } finally {
        if (pendingToken === activeToken) {
          pendingToken = undefined;
        }
      }
    };

    const scan: BlengScan = {
      get isScanning(): boolean {
        return scanning && !detached && !owner.isClosed;
      },
      async waitUntilStarted(timeoutMs?: number): Promise<void> {
        try {
          const lane = await lanePromise;
          await lane.waitUntilStarted(timeoutMs);
          started = true;
          if (detached) {
            void lane.detach().catch(() => undefined);
          } else {
            scanning = true;
          }
        } catch (error) {
          throw toBridgeError(error);
        }
      },
      async cancelStart(): Promise<BlengCancelOutcome> {
        try {
          const lane = await lanePromise;
          return await lane.cancelStart();
        } catch (error) {
          throw toBridgeError(error);
        }
      },
      nextEvent(timeoutMs?: number): Promise<BlengScanEvent> {
        return pullNext(timeoutMs);
      },
      events(eventsOptions?: BlengEventsOptions): AsyncIterable<BlengScanEvent> {
        return createEventsIterable(
          (timeoutMs, token) => pullNext(timeoutMs, token),
          (event) => event.kind === "ended",
          () => scan.detach(),
          (token) => pendingToken === token,
          eventsOptions,
        );
      },
      beginStop(): BlengOperation<void> {
        return deferredOperation(
          lanePromise.then((lane) => lane.beginStop()),
          () => {
            scanning = false;
            return undefined;
          },
        );
      },
      detach(): void {
        detached = true;
        scanning = false;
        queued.length = 0;
        if (started) {
          void lanePromise.then((lane) => lane.detach()).catch(() => undefined);
        }
      },
    } as BlengScan;
    return attachSymbolDispose(scan, "sync", "detach");
  }

  beginDeviceQuery(
    kind: BlengDeviceQueryKind,
    serviceUuids: string[] = [],
  ): BlengOperation<BlengDeviceInfo[]> {
    this.assertRunning();
    if (kind !== "connected" && kind !== "bonded" && kind !== "companion") {
      throw new BlengError({
        domain: "input",
        code: "invalid_value",
        message: `device query kind must be "connected", "bonded", or "companion", got ${String(kind)}`,
      });
    }
    if (!Array.isArray(serviceUuids) || serviceUuids.some((u) => typeof u !== "string")) {
      throw new BlengError({
        domain: "input",
        code: "invalid_value",
        message: "serviceUuids must be an array of strings",
      });
    }
    const submit = centralCall<Operation>("begin_device_query", { kind, services: serviceUuids }).then(
      (op) => capability<DeviceRecord[]>(op.operation),
    );
    return deferredOperation(submit, (records) => records.map(toBlengDeviceInfo));
  }

  adoptPeripheral(key: string): BlengPeripheral {
    this.assertRunning();
    if (typeof key !== "string" || key.trim().length === 0) {
      throw new BlengError({
        domain: "input",
        code: "invalid_id",
        message: "peripheral key must be a non-empty string",
      });
    }
    const adopted = centralCall<PeripheralView>("adopt_peripheral", { key }).then(
      (v) => v.peripheral,
    );
    adopted.catch(() => undefined);
    return this.makePeripheral(key, undefined, adopted);
  }

  beginAdoptPlatform(platformId: string): BlengOperation<BlengPeripheral> {
    this.assertRunning();
    if (typeof platformId !== "string" || platformId.trim().length === 0) {
      throw new BlengError({
        domain: "input",
        code: "invalid_id",
        message: "platformId must be a non-empty string",
      });
    }
    const submit = centralCall<Operation>("begin_adopt_platform", { platformId }).then((op) =>
      capability<PeripheralView>(op.operation),
    );
    return deferredOperation(submit, (view) =>
      this.makePeripheral(view.peripheral, undefined, Promise.resolve(view.peripheral)),
    );
  }

  beginAdapterObservation(): BlengAdapterObservation {
    this.assertRunning();
    const owner = this;
    let version = owner.adapterVersion;
    let detached = false;
    let pendingToken: symbol | undefined;
    let resolveDetach!: () => void;
    const detachSignal = new Promise<"detached">((resolve) => {
      resolveDetach = () => resolve("detached");
    });

    const pullNext = async (timeoutMs?: number, token?: symbol): Promise<BlengAdapterEvent> => {
      validateOptionalDuration(timeoutMs, "timeoutMs", BlengError);
      if (detached) {
        return { kind: "ended", ended: { reason: "detached" } };
      }
      if (owner.state === "closed" || owner.state === "closing" || owner.closeRequested) {
        return { kind: "ended", ended: { reason: "ownerClosed" } };
      }
      if (pendingToken !== undefined) {
        throw new BlengError({
          domain: "delivery",
          code: "delivery.pull_busy",
          message: "another adapter observation pull is pending",
        });
      }
      const activeToken = token ?? Symbol();
      pendingToken = activeToken;
      try {
        const ipcCall = centralCall<AdapterNextView>("adapter_next", {
          after: version,
          timeoutMs,
        });
        // Prevent late unhandled rejection if detach() wakes this pull before IPC settles.
        ipcCall.catch(() => undefined);
        const raced = await Promise.race([ipcCall, detachSignal]);
        if (detached || raced === "detached") {
          return { kind: "ended", ended: { reason: "detached" } };
        }
        version = raced.version;
        owner.adapterVersion = Math.max(owner.adapterVersion, raced.version);
        return {
          kind: "snapshot",
          snapshot: toBlengAdapterSnapshot(raced.adapter),
        };
      } catch (error) {
        if (detached) {
          return { kind: "ended", ended: { reason: "detached" } };
        }
        const bridged = toBridgeError(error);
        if (bridged.code === "delivery.detached") {
          return { kind: "ended", ended: { reason: "detached" } };
        }
        if (isOwnerRetiredCode(bridged.code)) {
          return { kind: "ended", ended: { reason: "ownerClosed" } };
        }
        if (isOverflowCode(bridged.code)) {
          return { kind: "ended", ended: { reason: "overflowed" } };
        }
        throw bridged;
      } finally {
        if (pendingToken === activeToken) {
          pendingToken = undefined;
        }
      }
    };

    const observation: BlengAdapterObservation = {
      nextEvent(timeoutMs?: number): Promise<BlengAdapterEvent> {
        return pullNext(timeoutMs);
      },
      events(options?: BlengEventsOptions): AsyncIterable<BlengAdapterEvent> {
        return createEventsIterable(
          (timeoutMs, token) => pullNext(timeoutMs, token),
          (event) => event.kind === "ended",
          () => observation.detach(),
          (token) => pendingToken === token,
          options,
        );
      },
      detach(): void {
        detached = true;
        resolveDetach();
      },
    } as BlengAdapterObservation;
    return attachSymbolDispose(observation, "sync", "detach");
  }

  beginCompanionPresence(): BlengCompanionPresence {
    this.assertRunning();
    const lanePromise = tauriBeginCompanionPresence();
    lanePromise.catch(() => undefined);
    let detached = false;
    let pendingToken: symbol | undefined;

    const pullNext = async (
      timeoutMs?: number,
      token?: symbol,
    ): Promise<BlengCompanionPresenceEvent> => {
      validateOptionalDuration(timeoutMs, "timeoutMs", BlengError);
      if (detached) {
        return { kind: "ended", ended: { reason: "detached" } };
      }
      if (pendingToken !== undefined) {
        throw new BlengError({
          domain: "delivery",
          code: "delivery.pull_busy",
          message: "another companion presence pull is pending",
        });
      }
      const activeToken = token ?? Symbol();
      pendingToken = activeToken;
      try {
        const lane = await lanePromise;
        if (detached) {
          return { kind: "ended", ended: { reason: "detached" } };
        }
        const event: CompanionPresence = await lane.nextEvent(timeoutMs);
        if (detached) {
          return { kind: "ended", ended: { reason: "detached" } };
        }
        const out: BlengCompanionPresenceEvent = {
          kind: "presence",
          present: event.present,
          key: event.key,
        };
        if (event.localName != null) {
          out.localName = event.localName;
        }
        return out;
      } catch (error) {
        if (detached) {
          return { kind: "ended", ended: { reason: "detached" } };
        }
        const bridged = toBridgeError(error);
        if (bridged.code === "delivery.detached") {
          return { kind: "ended", ended: { reason: "detached" } };
        }
        if (isOwnerRetiredCode(bridged.code)) {
          return { kind: "ended", ended: { reason: "ownerClosed" } };
        }
        if (isOverflowCode(bridged.code)) {
          return { kind: "ended", ended: { reason: "overflowed" } };
        }
        throw bridged;
      } finally {
        if (pendingToken === activeToken) {
          pendingToken = undefined;
        }
      }
    };

    const presence: BlengCompanionPresence = {
      nextEvent(timeoutMs?: number): Promise<BlengCompanionPresenceEvent> {
        return pullNext(timeoutMs);
      },
      events(options?: BlengEventsOptions): AsyncIterable<BlengCompanionPresenceEvent> {
        return createEventsIterable(
          (timeoutMs, token) => pullNext(timeoutMs, token),
          (event) => event.kind === "ended",
          () => presence.detach(),
          (token) => pendingToken === token,
          options,
        );
      },
      detach(): void {
        detached = true;
        void lanePromise.then((lane) => lane.detach()).catch(() => undefined);
      },
    } as BlengCompanionPresence;
    return attachSymbolDispose(presence, "sync", "detach");
  }

  private makePeripheral(
    key: string,
    localName: string | undefined,
    resolvedId: Promise<string>,
  ): BlengPeripheral {
    const owner = this;
    const submitConnect = (autoConnect: boolean): BlengOperation<BlengConnection> => {
      owner.assertRunning();
      const command = autoConnect ? "begin_auto_connect" : "begin_connect";
      const submit: Promise<Capability<ConnectionView>> = resolvedId.then(async (peripheral) => {
        const op = await call<Operation>(command, { peripheral });
        return {
          operation: op.operation,
          wait: (timeoutMs?: number) =>
            call<ConnectionView>("wait_connect", { operation: op.operation, timeoutMs }),
          cancel: () => cancelOperation(op.operation),
        };
      });
      return deferredOperation(submit, (view) => owner.makeConnection(view.connection, localName));
    };

    const peripheral: BlengPeripheral = {
      key,
      localName,
      samePeripheral(other: BlengPeripheral): boolean {
        const id = peripheralIdentities.get(other);
        return id !== undefined && id.owner === owner && id.key === key;
      },
      beginConnect(): BlengOperation<BlengConnection> {
        return submitConnect(false);
      },
      beginAutoConnect(): BlengOperation<BlengConnection> {
        return submitConnect(true);
      },
    };
    peripheralIdentities.set(peripheral, { owner, key });
    return peripheral;
  }

  private makeConnection(connectionId: string, localName: string | undefined): BlengConnection {
    const owner = this;
    let connected = true;

    const submitSimple = <Raw, Out = Raw>(
      command:
        | "begin_disconnect"
        | "begin_discover_gatt"
        | "begin_read_rssi"
        | "begin_request_mtu"
        | "begin_query_mtu"
        | "begin_query_phy"
        | "begin_request_phy"
        | "begin_set_connection_priority"
        | "begin_gatt_cache_refresh",
      extraArgs: Record<string, unknown>,
      map: (raw: Raw) => Out,
    ): BlengOperation<Out> => {
      owner.assertRunning();
      const submit = call<Operation>(command, { connection: connectionId, ...extraArgs }).then(
        (op) => capability<Raw>(op.operation),
      );
      return deferredOperation(submit, map);
    };

    const submitBondOp = (
      command: "begin_bond" | "begin_remove_bond",
      pin?: string,
    ): BlengBond => {
      owner.assertRunning();
      const args: Record<string, unknown> =
        pin === undefined ? { connection: connectionId } : { connection: connectionId, pin };
      const submit: Promise<BondCapability> = call<Operation>(command, args).then((op) => ({
        operation: op.operation,
        wait: (timeoutMs?: number) =>
          call<BondView>("wait_operation", { operation: op.operation, timeoutMs }),
        cancel: () => cancelOperation(op.operation),
        nextState: (timeoutMs?: number) =>
          call<BondProgress>("bond_next", { operation: op.operation, timeoutMs }),
      }));
      return deferredBond(submit);
    };

    const connection: BlengConnection = {
      get isConnected(): boolean {
        return connected && !owner.isClosed;
      },
      localName,
      sameConnection(other: BlengConnection): boolean {
        const id = connectionIdentities.get(other);
        return id !== undefined && id.owner === owner && id.id === connectionId;
      },
      beginDisconnect(): BlengOperation<void> {
        return submitSimple<unknown, void>("begin_disconnect", {}, () => {
          connected = false;
          return undefined;
        });
      },
      beginDiscoverGatt(): BlengOperation<BlengGattSession> {
        return submitSimple<GattView, BlengGattSession>("begin_discover_gatt", {}, (view) =>
          owner.makeGattSession(connectionId, view),
        );
      },
      beginReadRssi(): BlengOperation<number> {
        return submitSimple<number>("begin_read_rssi", {}, (rssi) => rssi);
      },
      beginRequestMtu(mtu: number): BlengOperation<BlengMtuInfo> {
        validateMtu(mtu, BlengError);
        return submitSimple<MtuInfo, BlengMtuInfo>("begin_request_mtu", { mtu }, toBlengMtuInfo);
      },
      beginQueryMtu(): BlengOperation<BlengMtuInfo> {
        return submitSimple<MtuInfo, BlengMtuInfo>("begin_query_mtu", {}, toBlengMtuInfo);
      },
      beginQueryPhy(): BlengOperation<BlengPhyInfo> {
        return submitSimple<BlengPhyInfo>("begin_query_phy", {}, (phy) => phy);
      },
      beginRequestPhy(preference: BlengPhyPreference): BlengOperation<BlengPhyInfo> {
        validatePhyPreference(preference, BlengError);
        return submitSimple<BlengPhyInfo>("begin_request_phy", { preference }, (phy) => phy);
      },
      beginSetConnectionPriority(priority: BlengConnectionPriority): BlengOperation<void> {
        if (priority !== "balanced" && priority !== "high" && priority !== "lowPower") {
          throw new BlengError({
            domain: "input",
            code: "invalid_value",
            message: `connection priority must be "balanced", "high", or "lowPower", got ${String(priority)}`,
          });
        }
        return submitSimple<unknown, void>(
          "begin_set_connection_priority",
          { priority },
          () => undefined,
        );
      },
      beginBond(pin?: string): BlengBond {
        return submitBondOp("begin_bond", pin);
      },
      beginRemoveBond(): BlengBond {
        return submitBondOp("begin_remove_bond");
      },
      beginGattCacheRefresh(): BlengOperation<void> {
        return submitSimple<unknown, void>("begin_gatt_cache_refresh", {}, () => undefined);
      },
      async awaitEnd(timeoutMs?: number): Promise<BlengEnd> {
        try {
          const end = await centralCall<ConnectionEndedView>("connection_end", {
            connection: connectionId,
            timeoutMs,
          });
          connected = false;
          return toBlengEnd(end);
        } catch (error) {
          const bridged = toBridgeError(error);
          if (isOwnerRetiredCode(bridged.code)) {
            connected = false;
            return { reason: "ownerClosed" };
          }
          throw bridged;
        }
      },
    };
    connectionIdentities.set(connection, { owner, id: connectionId });
    return connection;
  }

  private makeGattSession(connectionId: string, view: GattView): BlengGattSession {
    const owner = this;
    const sessionId = view.session;
    const services: BlengGattService[] = view.services.map((service) =>
      owner.makeGattService(connectionId, sessionId, service),
    );
    const session: BlengGattSession = {
      services,
      sameSession(other: BlengGattSession): boolean {
        const id = sessionIdentities.get(other);
        return (
          id !== undefined &&
          id.owner === owner &&
          id.connectionId === connectionId &&
          id.sessionId === sessionId
        );
      },
      async awaitInvalidated(timeoutMs?: number): Promise<void> {
        await centralCall<void>("gatt_invalidated", {
          connection: connectionId,
          session: sessionId,
          timeoutMs,
        });
      },
    };
    sessionIdentities.set(session, { owner, connectionId, sessionId });
    return session;
  }

  private makeGattService(
    connectionId: string,
    sessionId: string,
    service: GattService,
  ): BlengGattService {
    return {
      uuid: service.uuid,
      kind: service.primary ? "primary" : "secondary",
      characteristics: service.characteristics.map((ch) =>
        this.makeGattCharacteristic(connectionId, sessionId, ch),
      ),
    };
  }

  private makeGattCharacteristic(
    connectionId: string,
    sessionId: string,
    characteristic: GattCharacteristic,
  ): BlengGattCharacteristic {
    const owner = this;
    const where = {
      connection: connectionId,
      session: sessionId,
      characteristic: characteristic.id,
    };
    const descriptors: BlengGattDescriptor[] = characteristic.descriptors.map((desc) =>
      owner.makeGattDescriptor(where, desc),
    );
    return {
      uuid: characteristic.uuid,
      properties: { ...characteristic.properties },
      descriptors,
      beginRead(): BlengOperation<Uint8Array> {
        owner.assertRunning();
        const submit = call<Operation>("begin_read_characteristic", where).then((op) =>
          capability(op.operation, bytesView),
        );
        return deferredOperation(submit, (bytes) => bytes);
      },
      beginWrite(value: Uint8Array, writeType: BlengWriteType): BlengOperation<void> {
        owner.assertRunning();
        assertUint8Array(value, "write value must be a Uint8Array");
        if (writeType !== "withResponse" && writeType !== "withoutResponse") {
          throw new BlengError({
            domain: "input",
            code: "invalid_value",
            message: `writeType must be "withResponse" or "withoutResponse", got ${String(writeType)}`,
          });
        }
        const submit = centralCall<Operation>("begin_write_characteristic", {
          ...where,
          value: encodeBase64(value),
          writeType,
        }).then((op) => capability<void>(op.operation, () => undefined));
        return deferredOperation(submit, () => undefined);
      },
      beginSubscription(mode?: BlengNotificationModeRequest): BlengSubscription {
        owner.assertRunning();
        const wireMode = toWireNotificationMode(mode);
        const lanePromise: Promise<SubscriptionLane> = tauriBeginSubscription(where, wireMode);
        lanePromise.catch(() => undefined);

        let enabled = false;
        let detached = false;
        let pendingToken: symbol | undefined;
        const queued: BlengSubscriptionEvent[] = [];

        const projectNotification = (
          event: Awaited<ReturnType<SubscriptionLane["nextEvent"]>>,
        ): BlengSubscriptionEvent => {
          if (event.kind === "value") {
            return { kind: "value", value: event.value };
          }
          return {
            kind: "ended",
            ended: {
              reason: event.reason === "disabled" ? "requested" : event.reason,
            },
          };
        };

        const pullNext = async (
          timeoutMs?: number,
          token?: symbol,
        ): Promise<BlengSubscriptionEvent> => {
          validateOptionalDuration(timeoutMs, "timeoutMs", BlengError);
          if (detached) {
            return { kind: "ended", ended: { reason: "detached" } };
          }
          if (owner.state === "closed" || owner.state === "closing" || owner.closeRequested) {
            queued.length = 0;
            return { kind: "ended", ended: { reason: "ownerClosed" } };
          }
          if (queued.length > 0) {
            return queued.shift()!;
          }
          if (pendingToken !== undefined) {
            throw new BlengError({
              domain: "delivery",
              code: "delivery.pull_busy",
              message: "another notification pull is pending",
            });
          }
          const activeToken = token ?? Symbol();
          pendingToken = activeToken;
          try {
            const lane = await lanePromise;
            if (detached) {
              return { kind: "ended", ended: { reason: "detached" } };
            }
            const batch = await lane.nextEvents(CENTRAL_BATCH_SIZE, timeoutMs);
            if (detached) {
              return { kind: "ended", ended: { reason: "detached" } };
            }
            for (const item of batch) {
              queued.push(projectNotification(item));
            }
            return queued.shift()!;
          } catch (error) {
            if (detached) {
              return { kind: "ended", ended: { reason: "detached" } };
            }
            const bridged = toBridgeError(error);
            if (bridged.code === "delivery.detached") {
              return { kind: "ended", ended: { reason: "detached" } };
            }
            if (isOwnerRetiredCode(bridged.code)) {
              return { kind: "ended", ended: { reason: "ownerClosed" } };
            }
            if (isOverflowCode(bridged.code)) {
              return { kind: "ended", ended: { reason: "overflowed" } };
            }
            throw bridged;
          } finally {
            if (pendingToken === activeToken) {
              pendingToken = undefined;
            }
          }
        };

        const subscription: BlengSubscription = {
          async waitUntilEnabled(timeoutMs?: number): Promise<BlengNotificationMode | undefined> {
            try {
              const lane = await lanePromise;
              const confirmed = await lane.waitUntilEnabled(timeoutMs);
              enabled = true;
              if (detached) {
                void lane.detach().catch(() => undefined);
              }
              return confirmed.actualMode ?? undefined;
            } catch (error) {
              throw toBridgeError(error);
            }
          },
          async cancelEnable(): Promise<BlengCancelOutcome> {
            try {
              const lane = await lanePromise;
              return await lane.cancelEnable();
            } catch (error) {
              throw toBridgeError(error);
            }
          },
          nextEvent(timeoutMs?: number): Promise<BlengSubscriptionEvent> {
            return pullNext(timeoutMs);
          },
          events(options?: BlengEventsOptions): AsyncIterable<BlengSubscriptionEvent> {
            return createEventsIterable(
              (timeoutMs, token) => pullNext(timeoutMs, token),
              (event) => event.kind === "ended",
              () => subscription.detach(),
              (token) => pendingToken === token,
              options,
            );
          },
          beginDisable(): BlengOperation<void> {
            return deferredOperation(
              lanePromise.then((lane) => lane.beginDisable()),
              () => undefined,
            );
          },
          detach(): void {
            detached = true;
            queued.length = 0;
            if (enabled) {
              void lanePromise.then((lane) => lane.detach()).catch(() => undefined);
            }
          },
        } as BlengSubscription;
        return attachSymbolDispose(subscription, "sync", "detach");
      },
    };
  }

  private makeGattDescriptor(
    where: { connection: string; session: string; characteristic: string },
    descriptor: GattDescriptor,
  ): BlengGattDescriptor {
    const owner = this;
    const descWhere = { ...where, descriptor: descriptor.id };
    return {
      uuid: descriptor.uuid,
      beginRead(): BlengOperation<Uint8Array> {
        owner.assertRunning();
        const submit = call<Operation>("begin_read_descriptor", descWhere).then((op) =>
          capability(op.operation, bytesView),
        );
        return deferredOperation(submit, (bytes) => bytes);
      },
      beginWrite(value: Uint8Array): BlengOperation<void> {
        owner.assertRunning();
        assertUint8Array(value, "descriptor write value must be a Uint8Array");
        const submit = call<Operation>("begin_write_descriptor", {
          ...descWhere,
          value: encodeBase64(value),
        }).then((op) => capability<void>(op.operation, () => undefined));
        return deferredOperation(submit, () => undefined);
      },
    };
  }
}

interface TauriCentralOwner {
  [Symbol.asyncDispose](): Promise<void>;
}
attachSymbolDispose(TauriCentralOwner.prototype, "async", "close");

/**
 * Constructs one cross-platform {@link BlengCentral} backed by `tauri-plugin-bleng`.
 *
 * Matches `@blengine/react-native`'s `createBlengCentral()` contract so shared TypeScript code
 * (scanning, connecting, GATT, notifications, bonding, `run`, `shareLane`, `watchAdapter`,
 * `watchEnd`) runs identically across Tauri desktop and React Native mobile.
 */
export function createBlengCentral(): BlengCentral {
  return new TauriCentralOwner();
}

type BlengRuntime = typeof globalThis & {
  __blengCentral?: BlengCentral;
};

/** Returns the runtime-scoped {@link BlengCentral}, creating it on first access. */
export function getBlengCentral(): BlengCentral {
  const runtime = globalThis as BlengRuntime;
  const existing = runtime.__blengCentral;
  if (existing !== undefined) {
    return existing;
  }
  const central = createBlengCentral();
  runtime.__blengCentral = central;
  return central;
}

/** Explicitly closes the runtime-scoped {@link BlengCentral} and clears the slot once closed. */
export async function closeBlengCentral(): Promise<void> {
  const runtime = globalThis as BlengRuntime;
  const central = runtime.__blengCentral;
  if (central === undefined) {
    return;
  }
  try {
    await central.close();
  } finally {
    if (central.isClosed && runtime.__blengCentral === central) {
      delete runtime.__blengCentral;
    }
  }
}
