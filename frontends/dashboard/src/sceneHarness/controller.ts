import {
  isFailure,
  type AdapterView,
  type BondCapability,
  type Capability,
  type ConnectionEndReason,
  type DeviceQueryKind,
  type Failure,
  type NotificationModeRequest,
  type ScanLane,
  type SubscriptionLane,
  type WriteType,
} from "@blengine/tauri/commands";
import {
  CANCELLED_CODE,
  CCCD_UUID,
  DEFAULT_OBSERVATION_TIMEOUT_TEXT,
  DEFAULT_WRITE_TEXT,
  EMPTY_DESCRIPTOR_FACTS,
  EXPECTED_MTU,
  encodeActionLedger,
  advertisementView,
  connectedLinkPatch,
  descriptorWriteBytes,
  emptyScanView,
  formatAdvertisementSummary,
  formatBinaryBytes,
  formatFailureText,
  formatPlainHex,
  hasLiveLink,
  initialGattTargets,
  initialLinkActivity,
  initialScanActivity,
  inventoryPendingPatch,
  inventoryResultPatch,
  isCccdDescriptorTarget,
  isNotSupportedCode,
  matchesDescriptorUuid,
  parseScanFilter,
  LINK_FACT_FIELDS,
  linkEndedView,
  linkFactFailure,
  mtuResultPatch,
  notificationView,
  observationTimeout,
  ownerClosedView,
  phyResultPatch,
  projectScanControls,
  recordAction,
  scanDisplayFacts,
  scanEndPatch,
  scanPullFailure,
  settleAction,
  withdrawnGattPatch,
  workbenchRunStatus,
  type LinkActivity,
  type LinkFactAction,
  type Phase,
  type ScanActivity,
  type ScanControls,
  type SceneEvidence,
  type SceneScanView,
  type ActionResult,
  type LedgerAction,
  type ScanAction,
  type SessionState,
  type WorkbenchPage,
} from "@blengine/scene-contract";
import { observeRetained } from "@/observeRetained";
import { liveTauriBlengClient, type TauriBlengClient } from "./client";
import {
  gattCharacteristicText,
  projectTauriGatt,
  resolveTauriGattTarget,
  type GattTargetStatus,
  type TauriGattProjection,
} from "./gattProjection";

export type {
  Phase, Link, GattPhase, GattRead, NotifyPhase, LinkFact, DescriptorPhase,
  DescriptorWritePhase, BondPhase,
} from "@blengine/scene-contract";
export type LinkEnd = "none" | ConnectionEndReason;
export type ScanView = SceneScanView<TauriGattProjection, ConnectionEndReason>;
export type RunEvidence = SceneEvidence<AdapterView>;

interface OutstandingRead {
  capability: Capability<Uint8Array>;
  cancelRequested: boolean;
}

interface LiveLink extends LinkActivity {
  id: string;
  observation: object;
  discovery?: object | undefined;
  // A failed watch withdraws addresses but does not prove a subscription ended.
  session?: string | undefined;
  reads: OutstandingRead[];
  notifications?: SubscriptionLane | undefined;
  enablePending: boolean;
}

interface ScanRun extends ScanActivity {
  owner: object;
  scan?: ScanLane | undefined;
  stop?: Capability<void> | undefined;
  peripheral?: string | undefined;
  connection?: LiveLink | undefined;
  gatt?: TauriGattProjection | undefined;
  connectHandle?: Capability<{ connection: string }> | undefined;
  observation: object;
  phase: Phase;
}

interface OwnerRequest {
  owner: object;
  pending: boolean;
}

export interface SceneHarnessSnapshot extends ScanControls {
  page: WorkbenchPage;
  state: SessionState;
  snapshot?: AdapterView | undefined;
  error?: string | undefined;
  evidence?: RunEvidence | undefined;
  view: ScanView;
  timeoutText: string;
  filterText: string;
  filterError?: string | undefined;
  filterSummary: string;
  gattTarget: string;
  gattTargetStatus: GattTargetStatus;
  gattTargetMatches: number;
  gattTargetProperties: string;
  descriptorTarget: string;
  writeText: string;
  runStatus: string;
  actionLedger: string;
  busy: boolean;
  ownerRetired: boolean;
  canStartSession: boolean;
  canCloseSession: boolean;
  canStartScan: boolean;
  gattCharacteristicText: typeof gattCharacteristicText;
}

function errorMessage(cause: unknown): string {
  if (isFailure(cause)) {
    return formatFailureText(cause);
  }
  return cause instanceof Error ? cause.message : String(cause);
}

function extractFailure(cause: unknown): Failure | undefined {
  return isFailure(cause) ? cause : undefined;
}

/**
 * Pure controller owning the Tauri RF scene harness state machine.
 *
 * Mirrors `tests/consumers/react-native-bleng/src/App.tsx` + `useManualScan.ts` so every
 * one of the 18 managed RF scenes drives the exact same controls, `run-status` scalars,
 * and `action-ledger` sequences on Tauri Android and Tauri iOS.
 */
export class SceneHarnessController {
  private readonly client: TauriBlengClient;
  private readonly listeners = new Set<() => void>();

  private ownerToken: object | undefined;
  // Only the Rust batch host can reopen a retired owner, before mounting a fresh controller.
  private ownerRetired = false;
  private disposed = false;
  private actionPending = false;
  private runCounter = 0;
  private actionCounter = 0;
  private inventoryEpoch = 0;

  private page: WorkbenchPage = "Tests";
  private state: SessionState = "idle";
  private adapterSnapshot: AdapterView | undefined;
  private sessionError: string | undefined;
  private evidence: RunEvidence | undefined;

  private view: ScanView = emptyScanView();
  private timeoutText = DEFAULT_OBSERVATION_TIMEOUT_TEXT;
  private filterText = "";
  private targets = initialGattTargets();
  private writeText = DEFAULT_WRITE_TEXT;

  private runRef: ScanRun | undefined;
  private scanSubmitToken: object | undefined;
  private inventoryRef: OwnerRequest | undefined;
  private adoptRef: OwnerRequest | undefined;

  private cachedSnapshot: SceneHarnessSnapshot | undefined;

  constructor(client: TauriBlengClient = liveTauriBlengClient) {
    this.client = client;
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  private emit(): void {
    this.cachedSnapshot = undefined;
    for (const listener of this.listeners) {
      listener();
    }
  }

  private parsedTimeout(): number {
    return observationTimeout(this.timeoutText);
  }

  private validTimeout(): boolean {
    return !Number.isNaN(this.parsedTimeout());
  }

  private busy(): boolean {
    return this.state === "starting" || this.state === "closing";
  }

  private canStartSession(): boolean {
    return !this.actionPending && !this.ownerRetired && this.adapterSnapshot === undefined;
  }

  private controlsEnabled(): boolean {
    return this.state === "started" && this.adapterSnapshot !== undefined;
  }

  private hasLiveLink(): boolean {
    return hasLiveLink(this.view.link, this.runRef, this.runRef?.connection);
  }

  private canStartScan(validFilter: boolean): boolean {
    return (
      this.controlsEnabled() &&
      this.scanSubmitToken === undefined &&
      this.validTimeout() &&
      validFilter &&
      !this.hasLiveLink() &&
      (this.runRef === undefined || this.runRef.terminal)
    );
  }

  private current(run: ScanRun, observation: object = run.observation): boolean {
    return (
      this.runRef === run &&
      this.ownerToken === run.owner &&
      run.observation === observation
    );
  }

  private publish(run: ScanRun, patch: Partial<ScanView> = {}): void {
    if (!this.current(run)) return;
    const next = { ...patch };
    if (run.linkEnded && next.link !== undefined && next.link !== "disconnected") {
      delete next.link;
    }
    if (next.phase !== undefined) {
      run.phase = next.phase;
    }
    this.view = { ...this.view, ...next };
    this.emit();
  }

  private usable(): ScanRun | undefined {
    const run = this.runRef;
    return this.controlsEnabled() && run !== undefined && this.current(run) && !run.terminal
      ? run
      : undefined;
  }

  private linkable(): ScanRun | undefined {
    const run = this.runRef;
    if (
      !this.controlsEnabled() ||
      run === undefined ||
      !this.current(run) ||
      run.peripheral === undefined
    ) {
      return undefined;
    }
    return run;
  }

  private linked(): boolean {
    return this.view.link === "connected" && this.discoverable() !== undefined;
  }

  private discoverable(): ScanRun | undefined {
    const run = this.runRef;
    if (
      !this.controlsEnabled() ||
      run === undefined ||
      !this.current(run) ||
      run.connection === undefined
    ) {
      return undefined;
    }
    return run;
  }

  private subscribable(): ScanRun | undefined {
    const run = this.runRef;
    if (
      !this.controlsEnabled() ||
      run === undefined ||
      !this.current(run) ||
      run.gatt === undefined
    ) {
      return undefined;
    }
    return run;
  }

  private pendingFor(ref: OwnerRequest | undefined): boolean {
    return (
      this.ownerToken !== undefined &&
      ref !== undefined &&
      ref.owner === this.ownerToken &&
      ref.pending
    );
  }

  private record(action: LedgerAction, newRun = false): number {
    const sequence = ++this.actionCounter;
    if (newRun) this.runCounter += 1;
    this.evidence = recordAction(this.evidence, this.runCounter, sequence, action);
    this.emit();
    return sequence;
  }

  private settle(sequence: number, result: ActionResult, detail?: string): void {
    if (this.evidence === undefined) return;
    this.evidence = settleAction(this.evidence, sequence, result, detail);
    this.emit();
  }

  private resetRun(): void {
    this.runRef = undefined;
    this.scanSubmitToken = undefined;
    this.inventoryRef = undefined;
    this.adoptRef = undefined;
    this.view = emptyScanView();
    this.timeoutText = DEFAULT_OBSERVATION_TIMEOUT_TEXT;
    this.filterText = "";
    this.targets = initialGattTargets();
    this.writeText = DEFAULT_WRITE_TEXT;
  }

  private currentLink(run: ScanRun, link: LiveLink): boolean {
    return this.current(run, link.observation) && run.connection === link;
  }

  private settleEnd(
    run: ScanRun,
    link: LiveLink,
    by: ConnectionEndReason,
    message?: string,
  ): void {
    if (!this.currentLink(run, link) || run.linkEnded) return;
    run.linkEnded = true;
    const carriedSubscription =
      link.enablePending || (link.notifications !== undefined && !link.notifyTerminal);
    void link.notifications?.detach().catch(() => {});
    link.notifications = undefined;
    link.enablePending = false;
    link.unverifiedNotification = false;
    link.reads = [];
    if (carriedSubscription) {
      link.notifyTerminal = true;
    }
    run.connection = undefined;
    run.gatt = undefined;
    if (!this.current(run)) return;
    this.view = linkEndedView(this.view, by, carriedSubscription, message);
    this.emit();
  }

  private ownerClosing(): void {
    const run = this.runRef;
    this.scanSubmitToken = undefined;
    if (run !== undefined) {
      run.observation = {};
      run.peripheral = undefined;
      if (run.connection !== undefined) {
        void run.connection.notifications?.detach().catch(() => {});
        run.connection.notifications = undefined;
        run.connection.reads = [];
      }
      run.connection = undefined;
      run.gatt = undefined;
    }
    this.inventoryRef = undefined;
    this.adoptRef = undefined;
  }

  private ownerClosed(): void {
    this.view = ownerClosedView(this.view, this.runRef !== undefined);
    this.runRef = undefined;
  }

  mount = (): void => {
    this.disposed = false;
  };

  dispose = (): void => {
    this.disposed = true;
    const run = this.runRef;
    if (run !== undefined) {
      if (run.scan !== undefined) {
        void run.scan.detach().catch(() => {});
      }
      if (run.connection?.notifications !== undefined) {
        void run.connection.notifications.detach().catch(() => {});
      }
    }
    this.ownerClosing();
    this.ownerClosed();
    this.ownerToken = undefined;
    this.cachedSnapshot = undefined;
  };

  setPage = (next: WorkbenchPage): void => {
    this.page = next;
    this.emit();
  };

  setTimeoutText = (value: string): void => {
    this.timeoutText = value;
    this.emit();
  };

  setFilterText = (value: string): void => {
    this.filterText = value;
    this.emit();
  };

  private setTarget(field: keyof typeof this.targets, value: string): void {
    if (this.targets[field] === value) return;
    this.targets = { ...this.targets, [field]: value };
    this.view = { ...this.view, ...EMPTY_DESCRIPTOR_FACTS };
    this.emit();
  }

  setGattTarget = (value: string): void => this.setTarget("gattTarget", value);
  setDescriptorTarget = (value: string): void => this.setTarget("descriptorTarget", value);

  setWriteText = (value: string): void => {
    this.writeText = value;
    this.emit();
  };

  startSession = async (): Promise<void> => {
    if (this.disposed || !this.canStartSession()) return;
    this.actionPending = true;
    const isNewOwner = this.ownerToken === undefined;
    const sequence = this.record("start", isNewOwner);
    if (isNewOwner) this.resetRun();
    this.page = "Current run";
    this.state = "starting";
    this.sessionError = undefined;
    this.emit();
    try {
      const token = this.ownerToken ?? {};
      this.ownerToken = token;
      const started = await this.client.initialize();
      if (this.disposed || this.ownerToken !== token) {
        void this.client.close().catch(() => {});
        return;
      }
      const adapter: AdapterView = { ...started.adapter };
      this.adapterSnapshot = adapter;
      if (this.evidence !== undefined) {
        this.evidence = { ...this.evidence, snapshot: adapter };
      }
      this.settle(sequence, "succeeded");
      this.state = "started";
      this.emit();
    } catch (cause) {
      if (this.disposed) return;
      if (this.adapterSnapshot === undefined) {
        this.ownerToken = undefined;
      }
      const detail = errorMessage(cause);
      this.settle(sequence, "failed", detail);
      this.sessionError = detail;
      this.state = "failed";
      this.emit();
    } finally {
      this.actionPending = false;
      if (!this.disposed) this.emit();
    }
  };

  closeSession = async (): Promise<void> => {
    if (this.disposed || this.actionPending) return;
    if (this.ownerToken === undefined) {
      if (this.state !== "closedWithError") {
        this.state = "closed";
        this.emit();
      }
      return;
    }
    this.actionPending = true;
    const sequence = this.record("close");
    this.ownerClosing();
    this.state = "closing";
    this.sessionError = undefined;
    this.emit();
    try {
      const counts = await this.client.close();
      if (this.disposed) return;
      const leaked = Object.entries(counts).filter(([, count]) => count !== 0);
      this.ownerRetired = true;
      this.ownerClosed();
      this.ownerToken = undefined;
      this.adapterSnapshot = undefined;
      if (leaked.length > 0) {
        const detail = `Non-zero resource counts after close: ${leaked
          .map(([k, v]) => `${k}=${v}`)
          .join(", ")}`;
        this.settle(sequence, "failed", detail);
        this.sessionError = detail;
        this.state = "closedWithError";
        this.emit();
        return;
      }
      this.settle(sequence, "succeeded");
      this.state = "closed";
      this.emit();
    } catch (cause) {
      if (this.disposed) return;
      const detail = errorMessage(cause);
      this.settle(sequence, "failed", detail);
      this.sessionError = detail;
      this.state = "failed";
      this.emit();
    } finally {
      this.actionPending = false;
      if (!this.disposed) this.emit();
    }
  };

  startScan = async (): Promise<void> => {
    const filter = parseScanFilter(this.filterText);
    if (this.ownerToken === undefined || !this.canStartScan(filter.error === undefined)) return;
    const owner = this.ownerToken;
    const submitToken = {};
    this.scanSubmitToken = submitToken;
    const timeout = this.parsedTimeout();
    const previousRun = this.runRef;
    if (previousRun !== undefined) {
      void previousRun.scan?.detach().catch(() => {});
      void previousRun.connection?.notifications?.detach().catch(() => {});
    }
    this.runRef = undefined;
    this.inventoryRef = undefined;
    this.adoptRef = undefined;
    const submission = this.record("begin-scan");
    let scan: ScanLane;
    let superseded = false;
    try {
      scan = await this.client.beginScan({
        filters: { serviceUuids: filter.uuids, allowDuplicates: false },
      });
      this.settle(submission, "succeeded");
    } catch (cause) {
      const detail = errorMessage(cause);
      this.settle(submission, "failed", detail);
      if (
        this.scanSubmitToken === submitToken &&
        this.ownerToken === owner &&
        this.controlsEnabled() &&
        !this.hasLiveLink() &&
        this.runRef === undefined
      ) {
        this.view = { ...emptyScanView(), phase: "failed", error: detail };
        this.emit();
      }
      return;
    } finally {
      superseded = this.scanSubmitToken !== submitToken;
      if (this.scanSubmitToken === submitToken) {
        this.scanSubmitToken = undefined;
        this.emit();
      }
    }
    if (
      superseded ||
      this.disposed ||
      this.ownerToken !== owner ||
      !this.controlsEnabled() ||
      this.hasLiveLink() ||
      this.runRef !== undefined
    ) {
      void scan.cancelStart().catch(() => {});
      void scan.detach().catch(() => {});
      this.emit();
      return;
    }
    const run: ScanRun = {
      owner,
      scan,
      observation: {},
      phase: "accepted",
      ...initialScanActivity("scan"),
    };
    this.runRef = run;
    this.view = { ...emptyScanView(), phase: "accepted", accepted: true, retained: true };
    const observation = run.observation;
    const sequence = this.record("scan-start-wait");
    this.publish(run, { phase: "starting" });
    try {
      await scan.waitUntilStarted(timeout);
      this.settle(sequence, "succeeded");
      if (!this.current(run, observation)) {
        void scan.detach().catch(() => {});
        return;
      }
      if (
        !run.terminal &&
        run.stop === undefined &&
        !run.stopPending &&
        run.phase === "starting"
      ) {
        this.publish(run, {
          phase: "running" as const,
          error: undefined,
        });
      }
    } catch (cause) {
      const detail = errorMessage(cause);
      this.settle(sequence, "failed", detail);
      if (!this.current(run, observation)) {
        void scan.detach().catch(() => {});
        return;
      }
      if (!run.terminal) {
        this.publish(run, {
          error: detail,
          ...(run.stop === undefined && !run.stopPending && run.phase !== "stopPending"
            ? { phase: "failed" as const }
            : {}),
        });
      }
    } finally {
      run.startPending = false;
      if (this.current(run, observation)) this.publish(run);
    }
  };

  pullScan = async (): Promise<void> => {
    const run = this.usable();
    if (run === undefined || run.scan === undefined || run.pullPending || !this.validTimeout()) return;
    const scan = run.scan;
    const timeout = this.parsedTimeout();
    run.pullPending = true;
    const observation = run.observation;
    const sequence = this.record("scan-pull");
    this.publish(run);
    try {
      const event = await scan.nextEvent(timeout);
      if (event.kind === "ended") {
        const patch = scanEndPatch(event.reason, event.failure);
        this.settle(
          sequence,
          patch.error === undefined ? "succeeded" : "failed",
          patch.error ?? `ended: ${event.reason}`,
        );
        if (!this.current(run, observation)) return;
        if (!run.terminal) {
          run.terminal = true;
          this.publish(run, patch);
        }
      } else {
        this.settle(sequence, "succeeded");
        if (!this.current(run, observation)) return;
        if (!run.terminal) {
          run.peripheral = event.peripheral;
          const sample = formatAdvertisementSummary({
            localName: event.name,
            rssi: event.rssi,
            connectable: event.connectable,
            services: event.services,
            manufacturerData: event.manufacturerData,
            serviceData: event.serviceData,
          });
          this.view = advertisementView(this.view, sample);
          this.emit();
        }
      }
    } catch (cause) {
      const detail = errorMessage(cause);
      this.settle(sequence, "failed", detail);
      if (!this.current(run, observation)) return;
      if (!run.terminal) {
        const timedOut = isFailure(cause) && cause.code === "bleng.timeout";
        this.publish(run, scanPullFailure(run.phase, run.stopPending, timedOut, detail));
      }
    } finally {
      run.pullPending = false;
      if (this.current(run, observation)) this.publish(run);
    }
  };

  stopScan = async (): Promise<void> => {
    const run = this.usable();
    if (run === undefined || run.scan === undefined || run.stopPending || !this.validTimeout()) return;
    const scan = run.scan;
    const timeout = this.parsedTimeout();
    const observation = run.observation;
    const sequence = this.record("scan-stop");
    run.stopPending = true;
    this.publish(run, { phase: "stopPending" });
    try {
      if (run.stop === undefined || run.stopWaitConsumed) {
        const pendingStop = await scan.beginStop();
        if (!this.current(run, observation)) {
          void pendingStop.cancel().catch(() => {});
          this.settle(sequence, "failed", "scan observation retired");
          return;
        }
        run.stop = pendingStop;
      }
      run.stopWaitConsumed = true;
      this.publish(run);
      await run.stop.wait(timeout);
      this.settle(sequence, "succeeded");
      if (!this.current(run, observation)) return;
      if (!run.terminal) {
        run.terminal = true;
        this.publish(run, { phase: "stopped", error: undefined, retained: false });
      }
    } catch (cause) {
      const failure = extractFailure(cause);
      if (failure?.domain === "input" && failure.code === "invalid_timeout") {
        run.stopWaitConsumed = false;
      }
      const detail = errorMessage(cause);
      this.settle(sequence, "failed", detail);
      if (!this.current(run, observation)) return;
      if (!run.terminal) {
        this.publish(run, { phase: "failed", error: detail, retained: true });
      }
    } finally {
      run.stopPending = false;
      if (this.current(run, observation)) this.publish(run);
    }
  };

  cancelScan = async (target: "start" | "stop"): Promise<void> => {
    const run = this.usable();
    const key = target === "start" ? "cancelStartPending" : "cancelStopPending";
    if (
      run === undefined ||
      run[key] ||
      (target === "start" && run.scan === undefined) ||
      (target === "stop" && run.stop === undefined)
    ) {
      return;
    }
    run[key] = true;
    const observation = run.observation;
    const stopHandle = target === "stop" ? run.stop : undefined;
    const wasStartPending = target === "start" && run.startPending;
    const sequence = this.record(
      target === "start" ? "scan-cancel-start" : "scan-cancel-stop",
    );
    this.publish(run);
    try {
      if (target === "start") {
        await run.scan!.cancelStart();
      } else {
        await stopHandle!.cancel();
      }
      this.settle(sequence, "succeeded");
    } catch (cause) {
      const detail = errorMessage(cause);
      this.settle(sequence, "failed", detail);
      if (!this.current(run, observation)) return;
      if (target === "stop" && run.stop !== stopHandle) return;
      if (target === "start" && wasStartPending && !run.startPending && run.phase === "running") {
        return;
      }
      if (!run.terminal) this.publish(run, { error: detail });
    } finally {
      run[key] = false;
      if (this.current(run, observation)) this.publish(run);
    }
  };

  private installLink(run: ScanRun, id: string, auto = false): void {
    void run.connection?.notifications?.detach().catch(() => {});
    const link: LiveLink = {
      id,
      observation: run.observation,
      reads: [],
      enablePending: false,
      ...initialLinkActivity(),
    };
    run.linkEnded = false;
    run.connection = link;
    run.gatt = undefined;
    this.publish(run, connectedLinkPatch(auto));
    void observeRetained(
      () => this.currentLink(run, link),
      (timeout) => this.client.connectionEnd(id, timeout),
      (ended) => {
        if (ended.connection !== id) return;
        const detail = ended.failure ? formatFailureText(ended.failure) : (ended.message ?? undefined);
        this.settleEnd(run, link, ended.reason, detail);
      },
      (cause) => this.publish(run, { error: `Link observation lost: ${errorMessage(cause)}` }),
      this.validTimeout() ? Math.min(this.parsedTimeout(), 86_400_000) : 5000,
    );
  }

  connect = async (): Promise<void> => {
    const run = this.linkable();
    const peripheral = run?.peripheral;
    if (run === undefined || peripheral === undefined || this.hasLiveLink() || !this.validTimeout()) return;
    const timeout = this.parsedTimeout();
    run.connectPending = true;
    run.linkEnded = false;
    const observation = run.observation;
    const submission = this.record("connect");
    this.publish(run, { link: "connecting", linkEnd: "none", error: undefined });
    try {
      let pending: Capability<{ connection: string }>;
      try {
        pending = await this.client.beginConnect(peripheral);
        this.settle(submission, "succeeded");
        if (!this.current(run, observation)) {
          void pending.cancel().catch(() => {});
          return;
        }
        run.connectHandle = pending;
        this.publish(run);
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(submission, "failed", detail);
        if (!this.current(run, observation)) return;
        this.publish(run, { link: "none", error: detail });
        return;
      }
      const sequence = this.record("connect-wait");
      try {
        const result = await pending.wait(timeout);
        if (this.current(run, observation)) {
          this.installLink(run, result.connection);
        } else {
          void this.client.beginDisconnect(result.connection).catch(() => {});
        }
        this.settle(sequence, "succeeded");
      } catch (cause) {
        const detail = errorMessage(cause);
        if (this.current(run, observation)) {
          this.publish(run, { link: "none", error: detail });
        }
        this.settle(sequence, "failed", detail);
      } finally {
        if (run.connectHandle === pending) run.connectHandle = undefined;
      }
    } finally {
      run.connectPending = false;
      if (this.current(run, observation)) this.publish(run);
    }
  };

  cancelConnect = async (): Promise<void> => {
    const run =
      this.controlsEnabled() && this.runRef !== undefined && this.current(this.runRef)
        ? this.runRef
        : undefined;
    const handle = run?.connectHandle;
    if (run === undefined || handle === undefined || run.cancelConnectPending) {
      return;
    }
    run.cancelConnectPending = true;
    const observation = run.observation;
    const sequence = this.record("cancel-connect");
    try {
      await handle.cancel();
      this.settle(sequence, "succeeded");
    } catch (cause) {
      const detail = errorMessage(cause);
      this.settle(sequence, "failed", detail);
      if (!this.current(run, observation) || run.connectHandle !== handle) return;
      this.publish(run, { error: detail });
    } finally {
      run.cancelConnectPending = false;
      if (this.current(run, observation)) this.publish(run);
    }
  };

  autoConnect = async (): Promise<void> => {
    const run = this.linkable();
    const peripheral = run?.peripheral;
    if (run === undefined || peripheral === undefined || this.hasLiveLink() || !this.validTimeout()) return;
    const timeout = this.parsedTimeout();
    run.autoPending = true;
    run.linkEnded = false;
    const observation = run.observation;
    const submission = this.record("auto-connect");
    const terminal = (detail: string, failure?: Failure): Partial<ScanView> => ({
      autoPhase: isNotSupportedCode(failure?.code) ? "unsupported" : "failed",
      link: "none",
      error: detail,
    });
    try {
      let pending: Capability<{ connection: string }>;
      try {
        pending = await this.client.beginAutoConnect(peripheral);
        this.settle(submission, "succeeded");
        if (!this.current(run, observation)) {
          void pending.cancel().catch(() => {});
          return;
        }
        run.connectHandle = pending;
        this.publish(run, {
          autoPhase: "pending",
          link: "connecting",
          linkEnd: "none",
          error: undefined,
        });
      } catch (cause) {
        const detail = errorMessage(cause);
        if (this.current(run, observation)) {
          this.publish(run, terminal(detail, extractFailure(cause)));
        }
        this.settle(submission, "failed", detail);
        return;
      }
      const sequence = this.record("auto-connect-wait");
      try {
        const result = await pending.wait(timeout);
        if (this.current(run, observation)) {
          this.installLink(run, result.connection, true);
        } else {
          void this.client.beginDisconnect(result.connection).catch(() => {});
        }
        this.settle(sequence, "succeeded");
      } catch (cause) {
        const detail = errorMessage(cause);
        if (this.current(run, observation)) {
          this.publish(run, terminal(detail, extractFailure(cause)));
        }
        this.settle(sequence, "failed", detail);
      } finally {
        if (run.connectHandle === pending) run.connectHandle = undefined;
      }
    } finally {
      run.autoPending = false;
      if (this.current(run, observation)) this.publish(run);
    }
  };

  disconnect = async (): Promise<void> => {
    const run = this.discoverable();
    const connection = run?.connection;
    if (
      run === undefined ||
      connection === undefined ||
      connection.disconnectPending ||
      !this.validTimeout()
    ) {
      return;
    }
    const timeout = this.parsedTimeout();
    connection.disconnectPending = true;
    const submission = this.record("disconnect");
    this.publish(run, { link: "disconnecting", error: undefined });
    try {
      let pending: Capability<void>;
      try {
        pending = await this.client.beginDisconnect(connection.id);
        this.settle(submission, "succeeded");
        if (!this.currentLink(run, connection)) return;
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(submission, "failed", detail);
        if (!this.currentLink(run, connection)) return;
        this.publish(run, { link: "connected", error: detail });
        return;
      }
      const sequence = this.record("disconnect-wait");
      try {
        await pending.wait(timeout);
        this.settle(sequence, "succeeded");
        this.settleEnd(run, connection, "requested");
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(sequence, "failed", detail);
        if (!this.currentLink(run, connection)) return;
        this.publish(run, { link: "connected", error: detail });
      }
    } finally {
      connection.disconnectPending = false;
      if (this.currentLink(run, connection)) this.publish(run);
    }
  };

  private gattGuard(run: ScanRun, link: LiveLink): () => boolean {
    const { gatt } = run;
    return () => this.currentLink(run, link) && run.gatt === gatt;
  }

  private withdrawGatt(run: ScanRun, lost?: string): Partial<ScanView> {
    run.gatt = undefined;
    const link = run.connection;
    const subscribed =
      (link?.enablePending ?? false) ||
      this.view.notifyPhase === "enabling" ||
      (link?.notifications !== undefined && !link.notifyTerminal);
    if (link !== undefined) {
      link.reads = [];
    }
    if (lost === undefined && link !== undefined) {
      link.session = undefined;
      void link.notifications?.detach().catch(() => {});
      link.notifications = undefined;
      link.enablePending = false;
      link.notifyTerminal = true;
      link.unverifiedNotification = false;
    }
    return withdrawnGattPatch(!!link?.discovery, subscribed, lost);
  }

  private observeGatt(run: ScanRun, link: LiveLink, gatt: TauriGattProjection): void {
    void observeRetained(
      () => this.currentLink(run, link) && run.gatt === gatt,
      (timeout) => this.client.awaitGattInvalidated(link.id, gatt.session, timeout),
      () => this.publish(run, this.withdrawGatt(run)),
      (cause) => this.publish(run, this.withdrawGatt(run, `GATT observation lost: ${errorMessage(cause)}`)),
    );
  }

  discoverGatt = async (): Promise<void> => {
    const run = this.discoverable();
    const connection = run?.connection;
    if (
      run === undefined ||
      connection === undefined ||
      connection.gattPending ||
      !this.validTimeout()
    ) {
      return;
    }
    const timeout = this.parsedTimeout();
    connection.gattPending = true;
    const discovery = {};
    connection.discovery = discovery;
    const current = () => this.currentLink(run, connection) && connection.discovery === discovery;
    const submission = this.record("gatt-discover");
    this.publish(run, {
      gattPhase: "discovering",
      gattError: undefined,
      gattResult: undefined,
    });
    try {
      let pending: Capability<{ session: string; services: import("@blengine/bleng-core").GattService[] }>;
      try {
        pending = await this.client.beginDiscoverGatt(connection.id);
        this.settle(submission, "succeeded");
        if (!current()) {
          void pending.cancel().catch(() => {});
          return;
        }
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(submission, "failed", detail);
        if (!current()) return;
        this.publish(run, { gattPhase: "failed", gattError: detail });
        return;
      }
      const sequence = this.record("gatt-discover-wait");
      try {
        const result = await pending.wait(timeout);
        this.settle(sequence, "succeeded");
        if (!current()) return;
        const gatt = projectTauriGatt(connection.id, result);
        const retired = this.withdrawGatt(run);
        connection.session = gatt.session;
        run.gatt = gatt;
        this.publish(run, {
          ...retired,
          gattPhase: "ready", gatt,
        });
        this.observeGatt(run, connection, gatt);
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(sequence, "failed", detail);
        if (!current()) return;
        this.publish(run, { gattPhase: "failed", gattError: detail });
      }
    } finally {
      if (current()) {
        connection.discovery = undefined;
        connection.gattPending = false;
        this.publish(run);
      }
    }
  };

  readGatt = async (target: string = this.targets.gattTarget): Promise<void> => {
    const run = this.discoverable();
    const link = run?.connection;
    const entry = resolveTauriGattTarget(run?.gatt, target).entry;
    if (
      run === undefined ||
      link === undefined ||
      entry === undefined ||
      link.gattPending ||
      !this.validTimeout()
    ) {
      return;
    }
    const timeout = this.parsedTimeout();
    link.gattPending = true;
    const current = this.gattGuard(run, link);
    const submission = this.record("gatt-read");
    this.publish(run, {
      gattError: undefined,
      gattResult: undefined,
      gattCancel: undefined,
      gattRead: "none",
    });
    let capability: Capability<Uint8Array>;
    try {
      capability = await this.client.beginReadCharacteristic({
        connection: entry.connection,
        session: entry.session,
        characteristic: entry.id,
      });
    } catch (cause) {
      const detail = errorMessage(cause);
      link.gattPending = false;
      this.settle(submission, "failed", detail);
      if (!current()) {
        if (this.currentLink(run, link)) this.emit();
        return;
      }
      this.publish(run, { gattError: detail, gattRead: "failed" });
      return;
    }
    link.gattPending = false;
    this.settle(submission, "succeeded");
    if (!current()) {
      void capability.cancel().catch(() => {});
      return;
    }
    const outstanding: OutstandingRead = { capability, cancelRequested: false };
    link.reads.push(outstanding);
    this.publish(run, { gattRead: "waiting" });
    const sequence = this.record("gatt-read-wait");
    try {
      const bytes = await capability.wait(timeout);
      this.settle(sequence, "succeeded");
      if (!current()) return;
      this.publish(run, {
        gattResult: `${entry.uuid}: ${formatBinaryBytes(bytes)}`,
        gattRead: "done",
        gattError: undefined,
      });
    } catch (cause) {
      const failure = extractFailure(cause);
      const detail = errorMessage(cause);
      const cancelled =
        failure?.domain === "operation" &&
        failure.code === CANCELLED_CODE &&
        outstanding.cancelRequested;
      this.settle(sequence, "failed", detail);
      if (!current()) return;
      if (cancelled) {
        this.publish(run, {
          gattRead: "cancelled",
          gattCancel: detail,
          gattError: undefined,
        });
      } else {
        this.publish(run, { gattError: detail, gattRead: "failed" });
      }
    } finally {
      link.reads = link.reads.filter((item) => item !== outstanding);
      if (current()) {
        run.readTotal += 1;
        this.publish(run);
      } else if (this.currentLink(run, link)) {
        this.publish(run);
      }
    }
  };

  cancelRead = async (): Promise<void> => {
    const run = this.discoverable();
    const link = run?.connection;
    const target = link?.reads[link.reads.length - 1];
    if (
      run === undefined ||
      link === undefined ||
      run.gatt === undefined ||
      target === undefined ||
      link.cancelReadPending
    ) {
      return;
    }
    const currentGatt = this.gattGuard(run, link);
    link.cancelReadPending = true;
    target.cancelRequested = true;
    const sequence = this.record("gatt-read-cancel");
    this.publish(run);
    try {
      await target.capability.cancel();
      this.settle(sequence, "succeeded");
    } catch (cause) {
      const detail = errorMessage(cause);
      this.settle(sequence, "failed", detail);
      if (!currentGatt() || !link.reads.includes(target)) return;
      this.publish(run, { gattError: detail });
    } finally {
      link.cancelReadPending = false;
      if (this.currentLink(run, link)) this.publish(run);
    }
  };

  private writeGattWithMode = async (
    target: string,
    text: string,
    explicitType?: WriteType,
  ): Promise<void> => {
    const run = this.discoverable();
    const link = run?.connection;
    const entry = resolveTauriGattTarget(run?.gatt, target).entry;
    if (
      run === undefined ||
      link === undefined ||
      entry === undefined ||
      link.gattPending ||
      !this.validTimeout()
    ) {
      return;
    }
    const writeType: WriteType =
      explicitType ??
      (entry.properties.writableWithResponse ? "withResponse" : "withoutResponse");
    if (writeType === "withoutResponse" && !entry.properties.writableWithoutResponse) {
      return;
    }
    const timeout = this.parsedTimeout();
    link.gattPending = true;
    const current = this.gattGuard(run, link);
    const submitAction: ScanAction =
      explicitType === "withoutResponse" ? "gatt-write-no-response" : "gatt-write";
    const waitAction: ScanAction =
      explicitType === "withoutResponse"
        ? "gatt-write-no-response-wait"
        : "gatt-write-wait";
    const submission = this.record(submitAction);
    this.publish(run, { gattError: undefined, gattResult: undefined });
    const payloadBytes = new TextEncoder().encode(text);
    try {
      let capability: Capability<void>;
      try {
        capability = await this.client.beginWriteCharacteristic(
          {
            connection: entry.connection,
            session: entry.session,
            characteristic: entry.id,
          },
          payloadBytes,
          writeType,
        );
        this.settle(submission, "succeeded");
        if (!current()) {
          void capability.cancel().catch(() => {});
          return;
        }
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(submission, "failed", detail);
        if (!current()) return;
        this.publish(run, { gattError: detail });
        return;
      }
      const sequence = this.record(waitAction);
      try {
        await capability.wait(timeout);
        this.settle(sequence, "succeeded");
        if (!current()) return;
        this.publish(run, {
          gattResult: `${entry.uuid}: wrote ${payloadBytes.byteLength} bytes (${writeType})`,
          gattError: undefined,
        });
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(sequence, "failed", detail);
        if (!current()) return;
        this.publish(run, { gattError: detail });
      }
    } finally {
      link.gattPending = false;
      if (this.currentLink(run, link)) this.publish(run);
    }
  };

  writeGatt = (
    target: string = this.targets.gattTarget,
    text: string = this.writeText,
  ): Promise<void> => this.writeGattWithMode(target, text);

  writeGattNoResponse = (
    target: string = this.targets.gattTarget,
    text: string = this.writeText,
  ): Promise<void> => this.writeGattWithMode(target, text, "withoutResponse");

  readRssi = async (): Promise<void> => {
    const run = this.discoverable();
    const link = run?.connection;
    if (
      run === undefined ||
      link === undefined ||
      link.gattPending ||
      !this.validTimeout()
    ) {
      return;
    }
    const timeout = this.parsedTimeout();
    link.gattPending = true;
    const submission = this.record("rssi");
    this.publish(run, { rssi: undefined, rssiError: undefined });
    try {
      let capability: Capability<number>;
      try {
        capability = await this.client.beginReadRssi(link.id);
        if (!this.currentLink(run, link)) {
          this.settle(submission, "succeeded");
          void capability.cancel().catch(() => {});
          return;
        }
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(submission, "failed", detail);
        if (!this.currentLink(run, link)) return;
        this.publish(run, { rssiError: detail });
        return;
      }
      try {
        const rssi = await capability.wait(timeout);
        this.settle(submission, "succeeded");
        if (!this.currentLink(run, link)) return;
        this.publish(run, { rssi, rssiError: undefined });
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(submission, "failed", detail);
        if (!this.currentLink(run, link)) return;
        this.publish(run, { rssiError: detail });
      }
    } finally {
      link.gattPending = false;
      if (this.currentLink(run, link)) this.publish(run);
    }
  };

  private linkFact = async <T>(
    action: LinkFactAction,
    submit: (connection: string) => Promise<Capability<T>>,
    applied: (receipt: T) => Partial<ScanView>,
  ): Promise<void> => {
    const run = this.discoverable();
    const connection = run?.connection;
    if (
      run === undefined ||
      connection === undefined ||
      connection.linkFactPending ||
      !this.validTimeout()
    ) {
      return;
    }
    const timeout = this.parsedTimeout();
    connection.linkFactPending = true;
    const target = connection.session;
    const discovery = connection.discovery;
    const field = LINK_FACT_FIELDS[action];
    const submission = this.record(action);
    this.publish(run, { [field]: "pending", error: undefined });
    const countQuery = (): void => {
      if (action === "mtu-query") run.mtuQueryTotal += 1;
      if (action === "phy-query") run.phyQueryTotal += 1;
    };
    try {
      let capability: Capability<T>;
      try {
        capability = await submit(connection.id);
        this.settle(submission, "succeeded");
        if (!this.currentLink(run, connection)) {
          void capability.cancel().catch(() => {});
          return;
        }
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(submission, "failed", detail);
        if (!this.currentLink(run, connection)) return;
        countQuery();
        this.publish(run, linkFactFailure(action, detail, extractFailure(cause)?.code));
        return;
      }
      const sequence = this.record(`${action}-wait`);
      try {
        const receipt = await capability.wait(timeout);
        this.settle(sequence, "succeeded");
        if (!this.currentLink(run, connection)) return;
        countQuery();
        // Refresh has no session in its receipt. Only retire work present at submission.
        if (action === "refresh" && discovery && connection.discovery === discovery) {
          connection.discovery = undefined;
          connection.gattPending = false;
        }
        this.publish(run, {
          ...(action === "refresh" && (connection.session === target || connection.session === undefined)
            ? this.withdrawGatt(run) : {}),
          ...applied(receipt),
          [field]: "done",
          error: undefined,
        });
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(sequence, "failed", detail);
        if (!this.currentLink(run, connection)) return;
        countQuery();
        this.publish(run, linkFactFailure(action, detail, extractFailure(cause)?.code));
      }
    } finally {
      connection.linkFactPending = false;
      if (this.currentLink(run, connection)) this.publish(run);
    }
  };

  queryMtu = (): Promise<void> =>
    this.linkFact(
      "mtu-query",
      (connection) => this.client.beginQueryMtu(connection),
      mtuResultPatch,
    );

  requestMtu = (): Promise<void> =>
    this.linkFact(
      "mtu-request",
      (connection) => this.client.beginRequestMtu(connection, EXPECTED_MTU),
      () => ({}),
    );

  queryPhy = (): Promise<void> =>
    this.linkFact(
      "phy-query",
      (connection) => this.client.beginQueryPhy(connection),
      phyResultPatch,
    );

  requestPhy = (): Promise<void> =>
    this.linkFact(
      "phy-request",
      (connection) =>
        this.client.beginRequestPhy(connection, {
          tx: { le1m: false, le2m: true, leCoded: false },
          rx: { le1m: false, le2m: true, leCoded: false },
          codedOption: "noPreferred",
        }),
      phyResultPatch,
    );

  requestHighPriority = (): Promise<void> =>
    this.linkFact(
      "priority",
      (connection) => this.client.beginSetConnectionPriority(connection, "high"),
      () => ({}),
    );

  refreshGattCache = (): Promise<void> =>
    this.linkFact(
      "refresh",
      (connection) => this.client.beginGattCacheRefresh(connection),
      () => ({}),
    );

  queryDevices = async (kind: DeviceQueryKind = "connected"): Promise<void> => {
    const run = this.runRef;
    const owner = this.ownerToken;
    const peripheral = run?.peripheral;
    if (
      owner === undefined ||
      this.scanSubmitToken !== undefined ||
      !this.validTimeout() ||
      !this.controlsEnabled()
    ) {
      return;
    }
    if (run?.deviceQueryPending || this.pendingFor(this.inventoryRef)) return;
    if (
      kind === "connected" &&
      (run === undefined || peripheral === undefined || this.view.link !== "connected")
    ) {
      return;
    }
    const timeout = this.parsedTimeout();
    const filter = parseScanFilter(this.filterText);
    const scope = run !== undefined && this.current(run) ? run : undefined;
    const scopeObservation = scope?.observation;
    const probe: OwnerRequest = { owner, pending: true };
    const release = (): void => {
      if (scope === undefined) probe.pending = false;
      else scope.deviceQueryPending = false;
    };
    const publishQuery = (patch: Partial<ScanView>): void => {
      if (scope !== undefined) {
        if (!this.current(scope, scopeObservation)) return;
        this.publish(scope, patch);
        return;
      }
      if (this.ownerToken !== owner || this.inventoryRef !== probe) return;
      this.view = { ...this.view, ...patch };
      this.emit();
    };
    if (scope === undefined) this.inventoryRef = probe;
    else scope.deviceQueryPending = true;
    this.inventoryEpoch += 1;
    this.adoptRef = undefined;
    const isCurrentQuery = (): boolean =>
      scope !== undefined
        ? this.current(scope, scopeObservation)
        : this.ownerToken === owner && this.inventoryRef === probe;
    const submission = this.record("devices-query");
    publishQuery(inventoryPendingPatch(kind));
    const terminal = (detail: string, failure?: Failure): Partial<ScanView> => ({
      deviceQueryPhase: isNotSupportedCode(failure?.code) ? "unsupported" : "failed",
      error: detail,
    });
    let capability: Capability<import("@blengine/bleng-core").DeviceRecord[]>;
    try {
      capability = await this.client.beginDeviceQuery(
        kind,
        filter.error === undefined ? filter.uuids : [],
      );
      if (!isCurrentQuery()) {
        release();
        this.settle(submission, "succeeded");
        if (this.runRef === scope || this.ownerToken === owner) this.emit();
        void capability.cancel().catch(() => {});
        return;
      }
      this.settle(submission, "succeeded");
    } catch (cause) {
      const detail = errorMessage(cause);
      release();
      this.settle(submission, "failed", detail);
      if (isCurrentQuery()) {
        publishQuery(terminal(detail, extractFailure(cause)));
      } else if (this.runRef === scope || this.ownerToken === owner) {
        this.emit();
      }
      return;
    }
    const sequence = this.record("devices-query-wait");
    try {
      const devices = await capability.wait(timeout);
      release();
      this.settle(sequence, "succeeded");
      if (isCurrentQuery()) {
        publishQuery(inventoryResultPatch(devices, peripheral));
      } else if (this.runRef === scope || this.ownerToken === owner) {
        this.emit();
      }
    } catch (cause) {
      const detail = errorMessage(cause);
      release();
      this.settle(sequence, "failed", detail);
      if (isCurrentQuery()) {
        publishQuery(terminal(detail, extractFailure(cause)));
      } else if (this.runRef === scope || this.ownerToken === owner) {
        this.emit();
      }
    }
  };

  adoptPeripheral = async (): Promise<void> => {
    const owner = this.ownerToken;
    if (
      owner === undefined ||
      this.scanSubmitToken !== undefined ||
      !this.validTimeout() ||
      !this.controlsEnabled()
    ) {
      return;
    }
    if (this.pendingFor(this.adoptRef)) return;
    const entries = this.view.deviceKeys ?? [];
    if (entries.length === 0) return;
    const peer = this.runRef?.peripheral;
    const key = peer !== undefined && entries.includes(peer) ? peer : entries[0]!;
    const request: OwnerRequest = { owner, pending: true };
    this.adoptRef = request;
    const publishAdopt = (patch: Partial<ScanView>): void => {
      if (this.ownerToken !== owner || this.adoptRef !== request) return;
      this.view = { ...this.view, ...patch };
      this.emit();
    };
    const submission = this.record("adopt");
    publishAdopt({ adoptPhase: "pending", error: undefined });
    try {
      const adopted = await this.client.adoptPeripheral(key);
      if (adopted.peripheral !== key) {
        const detail = `adoptPeripheral returned key ${adopted.peripheral} for requested ${key}`;
        request.pending = false;
        this.settle(submission, "failed", detail);
        publishAdopt({ adoptPhase: "failed", error: detail });
        return;
      }
      if (this.ownerToken === owner && this.adoptRef === request) {
        this.ensureRun(owner).peripheral = adopted.peripheral;
      }
      request.pending = false;
      this.settle(submission, "succeeded");
      publishAdopt({ adoptPhase: "done", error: undefined });
    } catch (cause) {
      const detail = errorMessage(cause);
      const failure = extractFailure(cause);
      request.pending = false;
      this.settle(submission, "failed", detail);
      publishAdopt({
        adoptPhase: isNotSupportedCode(failure?.code) ? "unsupported" : "failed",
        error: detail,
      });
    }
  };

  private ensureRun(owner: object): ScanRun {
    if (this.runRef === undefined) {
      this.runRef = {
        owner, observation: {}, phase: this.view.phase, ...initialScanActivity("adoption"),
      };
    }
    return this.runRef;
  }

  adoptPlatform = async (): Promise<void> => {
    const owner = this.ownerToken;
    if (
      owner === undefined ||
      this.scanSubmitToken !== undefined ||
      !this.validTimeout() ||
      !this.controlsEnabled()
    ) {
      return;
    }
    if (this.runRef?.platformAdoptPending) return;
    const platforms = this.view.devicePlatforms;
    if (platforms === undefined) return;
    const peerKey = this.runRef?.peripheral;
    const platformId =
      (peerKey !== undefined ? platforms[peerKey] : undefined) ??
      Object.values(platforms)[0];
    if (platformId === undefined) return;
    const run = this.ensureRun(owner);
    const timeout = this.parsedTimeout();
    const inventoryEpoch = this.inventoryEpoch;
    run.platformAdoptPending = true;
    this.adoptRef = undefined;
    const observation = run.observation;
    const isCurrentAdopt = (): boolean =>
      this.current(run, observation) && this.inventoryEpoch === inventoryEpoch;
    // Drop the previous scan handle before resolving so a subsequent reconnect can only use
    // the handle returned by `adoptPlatform`.
    run.peripheral = undefined;
    const submission = this.record("adopt-platform");
    this.publish(run, {
      platformAdoptPhase: "pending",
      platformAdoptMatches: undefined,
      error: undefined,
    });
    try {
      let capability: Capability<{ peripheral: string }>;
      try {
        capability = await this.client.beginAdoptPlatform(platformId);
        this.settle(submission, "succeeded");
        if (!isCurrentAdopt()) {
          void capability.cancel().catch(() => {});
          return;
        }
      } catch (cause) {
        const detail = errorMessage(cause);
        const failure = extractFailure(cause);
        this.settle(submission, "failed", detail);
        if (!isCurrentAdopt()) return;
        this.publish(run, {
          platformAdoptPhase: isNotSupportedCode(failure?.code) ? "unsupported" : "failed",
          error: detail,
        });
        return;
      }
      const sequence = this.record("adopt-platform-wait");
      try {
        const { peripheral } = await capability.wait(timeout);
        this.settle(sequence, "succeeded");
        if (!isCurrentAdopt()) return;
        run.peripheral = peripheral;
        this.publish(run, {
          platformAdoptPhase: "done",
          platformAdoptMatches: peerKey === undefined ? undefined : peripheral === peerKey,
          error: undefined,
        });
      } catch (cause) {
        const detail = errorMessage(cause);
        const failure = extractFailure(cause);
        this.settle(sequence, "failed", detail);
        if (!isCurrentAdopt()) return;
        this.publish(run, {
          platformAdoptPhase: isNotSupportedCode(failure?.code) ? "unsupported" : "failed",
          error: detail,
        });
      }
    } finally {
      run.platformAdoptPending = false;
      if (this.current(run, observation)) this.publish(run);
    }
  };

  private descriptorGuard(run: ScanRun, link: LiveLink) {
    const currentGatt = this.gattGuard(run, link);
    const targets = this.targets;
    // An edit revokes publication, not the accepted operation or its wait receipt.
    return { currentGatt, currentTarget: () => currentGatt() && this.targets === targets };
  }

  private resolveDescriptor() {
    const entry = resolveTauriGattTarget(this.runRef?.gatt, this.targets.gattTarget).entry;
    if (entry === undefined) return undefined;
    const descriptor = entry.descriptorEntries.find((item) =>
      matchesDescriptorUuid(item.uuid, this.targets.descriptorTarget, CCCD_UUID),
    );
    return descriptor === undefined ? undefined : { entry, descriptor };
  }

  private isCccdTarget(): boolean {
    return isCccdDescriptorTarget(this.targets.descriptorTarget, CCCD_UUID);
  }

  readDescriptor = async (): Promise<void> => {
    const run = this.discoverable();
    const link = run?.connection;
    if (run === undefined || link === undefined || !this.validTimeout() || link.descriptorPending) {
      return;
    }
    const timeout = this.parsedTimeout();
    const target = this.resolveDescriptor();
    link.descriptorPending = true;
    const { currentGatt, currentTarget } = this.descriptorGuard(run, link);
    if (target === undefined) {
      link.descriptorPending = false;
      this.publish(run, { descriptorPhase: "absent", descriptorValue: undefined, error: undefined });
      return;
    }
    const submission = this.record("descriptor-read");
    this.publish(run, { error: undefined });
    try {
      let capability: Capability<Uint8Array>;
      try {
        capability = await this.client.beginReadDescriptor({
          connection: target.entry.connection,
          session: target.entry.session,
          characteristic: target.entry.id,
          descriptor: target.descriptor.id,
        });
        this.settle(submission, "succeeded");
        if (!currentGatt()) {
          void capability.cancel().catch(() => {});
          return;
        }
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(submission, "failed", detail);
        if (!currentTarget()) return;
        this.publish(run, { descriptorPhase: "failed", error: detail });
        return;
      }
      const sequence = this.record("descriptor-read-wait");
      try {
        const bytes = await capability.wait(timeout);
        this.settle(sequence, "succeeded");
        if (!currentTarget()) return;
        run.descriptorReadTotal += 1;
        this.publish(run, {
          descriptorPhase: "done",
          descriptorValue: formatPlainHex(bytes),
          error: undefined,
        });
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(sequence, "failed", detail);
        if (!currentTarget()) return;
        run.descriptorReadTotal += 1;
        this.publish(run, { descriptorPhase: "failed", error: detail });
      }
    } finally {
      link.descriptorPending = false;
      if (this.currentLink(run, link)) this.publish(run);
    }
  };

  writeDescriptor = async (): Promise<void> => {
    const run = this.discoverable();
    const link = run?.connection;
    const target = this.resolveDescriptor();
    const bytes = descriptorWriteBytes(this.isCccdTarget(), this.view.descriptorValue, this.writeText);
    if (run === undefined || link === undefined || !this.validTimeout() || link.descriptorPending) {
      return;
    }
    if (target === undefined || bytes === undefined) return;
    const timeout = this.parsedTimeout();
    link.descriptorPending = true;
    const { currentGatt, currentTarget } = this.descriptorGuard(run, link);
    const submission = this.record("descriptor-write");
    const terminal = (detail: string, failure?: Failure): Partial<ScanView> => ({
      descriptorWritePhase: isNotSupportedCode(failure?.code) ? "unsupported" : "failed",
      error: detail,
    });
    this.publish(run, { error: undefined });
    try {
      let capability: Capability<void>;
      try {
        capability = await this.client.beginWriteDescriptor(
          {
            connection: target.entry.connection,
            session: target.entry.session,
            characteristic: target.entry.id,
            descriptor: target.descriptor.id,
          },
          bytes,
        );
        this.settle(submission, "succeeded");
        if (!currentGatt()) {
          void capability.cancel().catch(() => {});
          return;
        }
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(submission, "failed", detail);
        if (!currentTarget()) return;
        this.publish(run, terminal(detail, extractFailure(cause)));
        return;
      }
      const sequence = this.record("descriptor-write-wait");
      try {
        await capability.wait(timeout);
        this.settle(sequence, "succeeded");
        if (!currentTarget()) return;
        this.publish(run, { descriptorWritePhase: "done", error: undefined });
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(sequence, "failed", detail);
        if (!currentTarget()) return;
        this.publish(run, terminal(detail, extractFailure(cause)));
      }
    } finally {
      link.descriptorPending = false;
      if (this.currentLink(run, link)) this.publish(run);
    }
  };

  private changeBond = async (action: "create-bond" | "remove-bond"): Promise<void> => {
    const run = this.discoverable();
    const connection = run?.connection;
    if (
      run === undefined ||
      connection === undefined ||
      !this.linked() ||
      !this.validTimeout() ||
      connection.bondPending
    ) {
      return;
    }
    const timeout = this.parsedTimeout();
    connection.bondPending = true;
    const creating = action === "create-bond";
    const submission = this.record(action);
    const terminal = (detail: string, failure?: Failure): Partial<ScanView> => ({
      bondPhase: isNotSupportedCode(failure?.code) ? "unsupported" : "failed",
      error: detail,
    });
    this.publish(run, { bondPhase: creating ? "creating" : "removing", error: undefined });
    try {
      let capability: BondCapability;
      try {
        capability = creating
          ? await this.client.beginBond(connection.id)
          : await this.client.beginRemoveBond(connection.id);
        this.settle(submission, "succeeded");
        if (!this.currentLink(run, connection)) return;
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(submission, "failed", detail);
        if (!this.currentLink(run, connection)) return;
        this.publish(run, terminal(detail, extractFailure(cause)));
        return;
      }
      const sequence = this.record(creating ? "create-bond-wait" : "remove-bond-wait");
      try {
        await capability.wait(timeout);
        this.settle(sequence, "succeeded");
        if (!this.currentLink(run, connection)) return;
        this.publish(run, { bondPhase: creating ? "bonded" : "removed", error: undefined });
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(sequence, "failed", detail);
        if (!this.currentLink(run, connection)) return;
        this.publish(run, terminal(detail, extractFailure(cause)));
      }
    } finally {
      connection.bondPending = false;
      if (this.currentLink(run, connection)) this.publish(run);
    }
  };

  createBond = (): Promise<void> => this.changeBond("create-bond");
  removeBond = (): Promise<void> => this.changeBond("remove-bond");

  enableNotifications = async (target: string = this.targets.gattTarget): Promise<void> => {
    const run = this.subscribable();
    const link = run?.connection;
    const entry = resolveTauriGattTarget(run?.gatt, target).entry;
    if (
      run === undefined ||
      link === undefined ||
      entry === undefined ||
      link.notifyPending ||
      !this.validTimeout()
    ) {
      return;
    }
    if (!entry.properties.notifiable && !entry.properties.indicatable) return;
    const timeout = this.parsedTimeout();
    const mode: NotificationModeRequest = entry.properties.notifiable
      ? "notification"
      : "indication";
    link.notifyPending = true;
    link.enablePending = true;
    const current = () => this.currentLink(run, link) && link.session === entry.session;
    const submission = this.record("notify-enable");
    this.publish(run, { notifyPhase: "enabling", notifyError: undefined });
    try {
      let lane: SubscriptionLane;
      try {
        lane = await this.client.beginSubscription(
          {
            connection: entry.connection,
            session: entry.session,
            characteristic: entry.id,
          },
          mode,
        );
        if (current()) {
          void link.notifications?.detach().catch(() => {});
          link.notifications = lane;
          link.enablePending = false;
          link.notifyTerminal = false;
          link.unverifiedNotification = false;
        } else {
          link.enablePending = false;
          this.settle(submission, "succeeded");
          void lane.cancelEnable().catch(() => {});
          void lane.detach().catch(() => {});
          return;
        }
        this.settle(submission, "succeeded");
      } catch (cause) {
        link.enablePending = false;
        const detail = errorMessage(cause);
        this.settle(submission, "failed", detail);
        if (!current()) return;
        this.publish(run, { notifyPhase: "failed", notifyError: detail });
        return;
      }
      const sequence = this.record("notify-enable-wait");
      try {
        const confirmed = await lane.waitUntilEnabled(timeout);
        this.settle(sequence, "succeeded");
        if (!current() || link.notifications !== lane) {
          void lane.detach().catch(() => {});
          return;
        }
        this.publish(run, {
          notifyPhase: run.gatt ? "subscribed" : "unverified",
          notifyMode: confirmed.actualMode ?? undefined,
          notifyError: undefined,
        });
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(sequence, "failed", detail);
        void lane.cancelEnable().catch(() => {});
        void lane.detach().catch(() => {});
        if (!current() || link.notifications !== lane) return;
        link.notifications = undefined;
        this.publish(run, { notifyPhase: "failed", notifyError: detail });
      }
    } finally {
      link.notifyPending = false;
      if (this.currentLink(run, link)) this.publish(run);
    }
  };

  pullNotification = async (): Promise<void> => {
    const run = this.discoverable();
    const link = run?.connection;
    const notifications = link?.notifications;
    if (
      run === undefined ||
      link === undefined ||
      notifications === undefined ||
      link.notifyPending ||
      link.notifyTerminal ||
      !this.validTimeout()
    ) {
      return;
    }
    const timeout = this.parsedTimeout();
    link.notifyPending = true;
    const sequence = this.record("notify-pull");
    try {
      const event = await notifications.nextEvent(timeout);
      if (event.kind === "ended") {
        this.settle(sequence, "succeeded", `ended: ${event.reason}`);
        if (!this.currentLink(run, link) || link.notifications !== notifications) return;
        link.notifyTerminal = true;
        const invalidated =
          event.reason === "gattInvalidated" &&
          link.id === event.connection &&
          link.session === event.session;
        this.publish(run, {
          ...(invalidated ? this.withdrawGatt(run) : {}),
          notifyPhase: "ended",
          notifyError: undefined,
        });
      } else {
        this.settle(sequence, "succeeded");
        if (
          !this.currentLink(run, link) ||
          link.notifications !== notifications ||
          run.gatt?.session !== event.session ||
          link.id !== event.connection
        ) {
          return;
        }
        const sample = formatBinaryBytes(event.value);
        this.view = notificationView(this.view, sample, link.unverifiedNotification);
        link.unverifiedNotification = false;
        this.emit();
      }
    } catch (cause) {
      const detail = errorMessage(cause);
      this.settle(sequence, "failed", detail);
      if (!this.currentLink(run, link) || link.notifications !== notifications) return;
      this.publish(run, { notifyError: detail });
    } finally {
      link.notifyPending = false;
      if (this.currentLink(run, link)) this.publish(run);
    }
  };

  disableNotifications = async (): Promise<void> => {
    const run = this.discoverable();
    const link = run?.connection;
    const notifications = link?.notifications;
    if (
      run === undefined ||
      link === undefined ||
      notifications === undefined ||
      link.notifyPending ||
      link.notifyTerminal ||
      !this.validTimeout()
    ) {
      return;
    }
    const timeout = this.parsedTimeout();
    link.notifyPending = true;
    const submission = this.record("notify-disable");
    try {
      let capability: Capability<void>;
      try {
        capability = await notifications.beginDisable();
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(submission, "failed", detail);
        if (!this.currentLink(run, link) || link.notifications !== notifications) return;
        this.publish(run, { notifyError: detail });
        return;
      }
      this.settle(submission, "succeeded");
      if (!this.currentLink(run, link) || link.notifications !== notifications) return;
      const sequence = this.record("notify-disable-wait");
      try {
        await capability.wait(timeout);
        this.settle(sequence, "succeeded");
        if (!this.currentLink(run, link) || link.notifications !== notifications) return;
        link.notifyTerminal = true;
        link.unverifiedNotification = false;
        this.publish(run, { notifyPhase: "ended", notifyError: undefined });
      } catch (cause) {
        const detail = errorMessage(cause);
        this.settle(sequence, "failed", detail);
        if (!this.currentLink(run, link) || link.notifications !== notifications) return;
        link.unverifiedNotification = true;
        this.publish(run, { notifyPhase: "unverified", notifyError: detail });
      }
    } finally {
      link.notifyPending = false;
      if (this.currentLink(run, link)) this.publish(run);
    }
  };

  getSnapshot = (): SceneHarnessSnapshot => {
    if (this.cachedSnapshot !== undefined) return this.cachedSnapshot;
    const run = this.runRef;
    const connection = run?.connection;
    const filter = parseScanFilter(this.filterText);
    const resolution = resolveTauriGattTarget(run?.gatt, this.targets.gattTarget);
    const scan = {
      ...scanDisplayFacts(filter, resolution, run, connection?.reads.length ?? 0),
      view: this.view,
      timeoutText: this.timeoutText,
      filterText: this.filterText,
      gattTarget: this.targets.gattTarget,
    };
    const controls = projectScanControls({
      view: this.view, run, connection,
      controlsEnabled: this.controlsEnabled(),
      currentRun: run !== undefined && this.current(run),
      validTimeout: this.validTimeout(),
      scanSubmitting: this.scanSubmitToken !== undefined,
      hasStop: run?.stop !== undefined,
      hasPeripheral: run?.peripheral !== undefined,
      hasConnectHandle: run?.connectHandle !== undefined,
      hasGatt: run?.gatt !== undefined,
      hasSubscription: connection?.notifications !== undefined,
      gattReads: scan.gattReads,
      properties: resolution.entry?.properties,
      descriptorPayloadReady: this.isCccdTarget()
        ? this.view.descriptorValue !== undefined
        : this.writeText.length > 0,
      inventoryPending: this.pendingFor(this.inventoryRef),
      adoptPending: this.pendingFor(this.adoptRef),
    });
    this.cachedSnapshot = {
      ...scan,
      ...controls,
      page: this.page,
      state: this.state,
      snapshot: this.adapterSnapshot,
      error: this.sessionError,
      evidence: this.evidence,
      descriptorTarget: this.targets.descriptorTarget,
      writeText: this.writeText,
      runStatus: workbenchRunStatus(this.state, this.page, scan),
      actionLedger: encodeActionLedger(this.evidence?.entries ?? [], this.evidence?.omitted ?? 0),
      busy: this.busy(),
      ownerRetired: this.ownerRetired,
      canStartSession: this.canStartSession(),
      canCloseSession: !this.busy(),
      canStartScan: this.canStartScan(filter.error === undefined),
      gattCharacteristicText,
    };
    return this.cachedSnapshot;
  };
}
