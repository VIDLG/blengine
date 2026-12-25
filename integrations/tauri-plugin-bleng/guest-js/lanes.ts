import { decodeNotificationEvent, decodeScanEvent } from "./codec";
import { BlengError, isFailure } from "./errors";
import { pullEvents, validateOptionalDuration } from "./shared-js";
import {
  WATCH_TIMEOUT_MS,
  call,
  cancelOperation,
  capability,
  invokeCommand,
  validateArgs,
  validateScanFilters,
  type Command,
} from "./transport";
import type {
  Capability,
  CompanionPresence,
  CompanionPresenceLane,
  EventsOptions,
  NotificationModeRequest,
  Operation,
  ScanEvent,
  ScanFiltersInput,
  ScanLane,
  ScanStartedView,
  SubscriptionLane,
  SubscriptionView,
} from "./types";

// The host can release its pull guard before the webview receives the reply.
function createLaneCursor<Raw, Event>(
  kind: "scan" | "notification" | "companion presence",
  decode: (raw: Raw) => Event,
) {
  let pending: { detached: boolean; token: symbol } | undefined;

  async function pull<T, U>(
    command: Command,
    args: Record<string, unknown>,
    project: (raw: T) => U,
    token?: symbol,
  ): Promise<U> {
    validateArgs(args);
    if (pending) {
      throw new BlengError({
        domain: "delivery",
        code: "delivery.pull_busy",
        message: `another ${kind} pull is pending`,
      });
    }
    const current = { detached: false, token: token ?? Symbol() };
    pending = current;
    try {
      const raw = await invokeCommand<T>(command, args);
      if (current.detached) {
        throw new BlengError({
          domain: "delivery",
          code: "delivery.detached",
          message: `${kind} observation was detached`,
        });
      }
      return project(raw);
    } finally {
      if (pending === current) {
        pending = undefined;
      }
    }
  }

  return {
    single: (command: Command, args: Record<string, unknown>, token?: symbol) =>
      pull(command, args, decode, token),
    batch: (command: Command, args: Record<string, unknown>) =>
      pull(command, args, (items: Raw[]) => {
        if (items.length === 0) {
          throw new BlengError({
            domain: "delivery",
            code: "bridge_failure",
            message: `The plugin returned an empty ${kind} batch`,
          });
        }
        return items.map(decode);
      }),
    ownsPull: (token: symbol) => pending?.token === token,
    detached() {
      if (pending) pending.detached = true;
    },
  };
}

function pullLaneEvents<TEvent>(
  nextEvent: (timeoutMs: number, token: symbol) => Promise<TEvent>,
  isTerminal: (event: TEvent) => boolean,
  detach: () => Promise<void>,
  ownsPull: (token: symbol) => boolean,
  options: EventsOptions = {},
): AsyncIterable<TEvent> {
  const pollTimeoutMs =
    validateOptionalDuration(options.timeoutMs, "timeoutMs", BlengError) ?? WATCH_TIMEOUT_MS;
  return {
    [Symbol.asyncIterator](): AsyncIterator<TEvent> {
      const pullToken = Symbol();
      return pullEvents(
        () => nextEvent(pollTimeoutMs, pullToken),
        isTerminal,
        () => detach().catch(() => undefined),
        isFailure,
        () => ownsPull(pullToken),
      )[Symbol.asyncIterator]();
    },
  };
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
  const pullScanEvent = async (timeoutMs?: number, token?: symbol): Promise<ScanEvent> => {
    const activeSession = requireSession();
    try {
      const item = await cursor.single("scan_next", { session: activeSession, timeoutMs }, token);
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
  };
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
    nextEvent: (timeoutMs?: number) => pullScanEvent(timeoutMs),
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
        (timeoutMs, token) => pullScanEvent(timeoutMs, token),
        (item) => item.kind === "ended",
        () => lane.detach(),
        (token) => cursor.ownsPull(token),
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
  const pullPresence = async (timeoutMs?: number, token?: symbol): Promise<CompanionPresence> => {
    if (cursor !== presenceCursor) {
      throw new BlengError({
        domain: "delivery",
        code: "delivery.detached",
        message: "companion presence was replaced",
      });
    }
    return cursor.single("companion_presence_next", { lane: id, timeoutMs }, token);
  };
  const lane: CompanionPresenceLane = {
    nextEvent: (timeoutMs?: number) => pullPresence(timeoutMs),
    events: (options?: EventsOptions) =>
      pullLaneEvents(
        (timeoutMs, token) => pullPresence(timeoutMs, token),
        () => false,
        () => lane.detach(),
        (token) => cursor.ownsPull(token),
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
      return cursor.batch("subscription_next_batch", {
        subscription: requireId(),
        maxValues,
        timeoutMs,
      });
    },
    events(options?: EventsOptions) {
      return pullLaneEvents(
        (timeoutMs, token) =>
          cursor.single("subscription_next", { subscription: requireId(), timeoutMs }, token),
        (item) => item.kind === "ended",
        () => lane.detach(),
        (token) => cursor.ownsPull(token),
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
