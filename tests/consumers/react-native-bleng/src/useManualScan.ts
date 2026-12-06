import { useRef, useState } from 'react'
import type { RefObject } from 'react'
import {
  pendingOperation, BlengOperationError,
} from '@blengine/react-native-bleng'
import type { PendingOperation } from '@blengine/react-native-bleng'
import type {
  BlengBondOutcome,
  BlengReceipt, BlengConnectOutcome, BlengConnection, BlengEndReason,
  BlengConnectionNext,
  BlengMtuInfo,
  BlengReadOutcome,
  BlengDisconnect, BlengGattDiscovery, BlengGattSessionOutcome, BlengNotificationMode,
  BlengNotificationModeRequest, BlengSubscription, BlengPeripheral, BlengRead, BlengScan,
  BlengScanAdvertisement, BlengFailureInfo, BlengScanStop, BlengCentral, BlengWriteType,
  BlengDeviceQueryOutcome,
  BlengPlatformAdoptOutcome,
} from '@blengine/react-native-bleng'
import {
  projectGatt, gattCharacteristicText, gattPropertyFlags, resolveGattTarget,
} from './gattProjection'
import type { GattProjection } from './gattProjection'
import { CCCD_UUID, parseScanFilter } from '@blengine/scene-contract'
import type { ScanAction } from '@blengine/scene-contract'
export { parseScanFilter }
export type { ScanAction }

type Phase = 'idle' | 'accepted' | 'starting' | 'running' | 'stopPending' | 'stopped'
  | 'failed' | 'ended' | 'ownerClosed'
type Link = 'none' | 'connecting' | 'connected' | 'disconnecting' | 'disconnected'
/**
 * What ended the link, once something did.
 *
 * `none` means no end has been observed. `requested` is a disconnect this App submitted (the
 * package's own word for "the caller asked"), `unrequested` is an end nobody here asked for, and
 * `ownerClosed` is the engine being retired, which ends the observation rather than proving the
 * link is down. The workbench adds no attribution vocabulary of its own.
 */
type LinkEnd = 'none' | BlengEndReason
type GattPhase = 'none' | 'discovering' | 'ready' | 'failed'
/**
 * The read lane's own phase, because a read can be cancelled by the operator.
 *
 * `cancelled` is a terminal the operator asked for, not a peer fault, so it must be
 * distinguishable from `failed` — a scene asserts the difference.
 */
type GattRead = 'none' | 'waiting' | 'cancelled' | 'done' | 'failed'
/**
 * The subscription's own phase.
 *
 * `unverified` is a refused *disable*: the command failed, so whether values still arrive
 * is not something the App may claim either way. A platform may keep delivering (the peer
 * is still enabled) or stop locally when it refuses the write; claiming `subscribed` here
 * would be a silent divergence from what the operator sees. A later value returns the
 * phase to `subscribed`, and the stream's own terminal ends it.
 */
type NotifyPhase = 'none' | 'enabling' | 'subscribed' | 'unverified' | 'ended' | 'failed'
/**
 * The terminal one link-fact operation reached.
 *
 * `unsupported` is a *platform answer*, not a failure: CoreBluetooth cannot request an MTU,
 * set a connection priority or invalidate its attribute cache, and Android has no bonded
 * inventory on iOS. Keeping it apart from `failed` is what lets a scene assert "the App
 * reported the platform's own refusal" instead of either hoping for success or accepting a
 * timeout as an outcome.
 */
type LinkFact = 'none' | 'pending' | 'done' | 'unsupported' | 'failed'
/**
 * The terminal of the one descriptor this workbench addresses: the CCCD.
 *
 * `absent` is a fact, not a failure: a characteristic without a CCCD cannot carry a
 * subscription, and the App says so instead of reporting a read that never happened.
 */
type DescriptorPhase = 'none' | 'done' | 'absent' | 'failed'
/** The system inventories the platform can answer for; `connected` is the main line's. */
type DeviceKind = 'connected' | 'bonded' | 'companion'
interface ScanView {
  phase: Phase
  link: Link
  linkEnd: LinkEnd
  gattPhase: GattPhase
  gatt?: GattProjection
  gattError?: string
  gattResult?: string
  gattRead: GattRead
  gattCancel?: string
  rssi?: number
  rssiError?: string
  notifyPhase: NotifyPhase
  notifyMode?: BlengNotificationMode
  notifyError?: string
  notifyTotal: number
  notifySamples: string[]
  /** Link facts the platform may legitimately not support; each states its own terminal. */
  mtuPhase: LinkFact
  /** `<withResponse>/<withoutResponse>` from a completed MTU query, if the platform reported any. */
  mtuValue?: string
  mtuRequestPhase: LinkFact
  priorityPhase: LinkFact
  refreshPhase: LinkFact
  /** The resolved target characteristic's CCCD, as the peer reports it. */
  descriptorPhase: DescriptorPhase
  /** The CCCD's current bytes, lowercase hex without separators, when it was read. */
  descriptorValue?: string
  /**
   * The one descriptor write this workbench makes: it sends back exactly the bytes the
   * preceding read reported.
   *
   * `unsupported` is a platform answer, not a failure: CoreBluetooth refuses a direct write to
   * a Client Characteristic Configuration descriptor (it demands `setNotifyValue(_:for:)`),
   * so the App reports that refusal as itself rather than as a failed write.
   */
  descriptorWritePhase: 'none' | 'done' | 'unsupported' | 'failed'
  /**
   * The system inventory query across a live link: `none` before it, `pending` while its
   * wait is outstanding, then `done`, `unsupported` (a platform that has no such inventory)
   * or `failed`. The count and the peer match are separate facts because "a list came back"
   * and "the list contains the link I am holding" are different claims.
   */
  deviceQueryPhase: LinkFact
  /** Entries the completed `connected` inventory reported, or absent before one. */
  deviceCount?: number
  /** Whether that inventory contained the peer this run is linked to. */
  devicePeer?: boolean
  /** Which inventory the completed query asked for: `connected`, `bonded` or `companion`. */
  deviceKind?: DeviceKind
  /**
   * Owner-scoped keys the last completed inventory reported.
   *
   * Kept so the adopt control can re-address one of them: a capability cannot be built from a
   * record the App no longer holds. Never rendered — a key is opaque, and only
   * `peripheral.key()` is documented as comparable with it.
   */
  deviceKeys?: string[]
  /**
   * Owner-scoped key to platform identity, from the last completed inventory.
   *
   * The platform identity is what `adoptPlatform` resolves without scanning; it is opaque and
   * is never rendered, exactly like a key. Kept per run so a platform adopt names the peer the
   * inventory just described rather than an identity the App invented.
   */
  devicePlatforms?: Record<string, string>
  /**
   * The platform-identity adopt lane: `none` before one, `pending` while its wait is
   * outstanding, then the answer. Unlike `adoptPhase` this is a backend operation, so a
   * refusal is `not_found`/`not_supported` and a timeout is not an answer.
   */
  platformAdoptPhase: LinkFact
  /**
   * Whether the resolved capability names the same key as the live link.
   *
   * `undone` until the adopt settles; `yes` is the strongest fact available without connecting
   * the new capability: the platform identity and the link describe the same peer.
   */
  platformAdoptMatches?: boolean
  /**
   * The adopt lane's terminal: `none` before one, then the answer the platform gave.
   *
   * Adopting is a submission, not an operation: there is no wait to poll, so the App records
   * one action and publishes what came back. `unsupported`/`failed` are answers to report as
   * themselves, never a timeout standing in for one.
   */
  adoptPhase: LinkFact
  /**
   * The standing "connect when the peer appears" lane.
   *
   * `unsupported` is the platform saying it has no such capability (CoreBluetooth), not a
   * failure; `done` means the link exists and `link` carries it.
   */
  autoPhase: LinkFact
  bondPhase: 'none' | 'creating' | 'bonded' | 'removing' | 'removed' | 'unsupported' | 'failed'
  accepted: boolean
  retained: boolean
  total: number
  samples: string[]
  error?: string
  ended?: string

}
interface ScanRun {
  central: BlengCentral
  scan: BlengScan
  stop?: BlengScanStop
  // Latest opaque observation capability; never a device ID and never a retained payload.
  peripheral?: BlengPeripheral
  connection?: BlengConnection
  gatt?: GattProjection
  /**
   * Reads whose wait is still outstanding, oldest first.
   *
   * The native lane is a bounded FIFO, so a second read submitted while the first is
   * waiting is *queued*, not rejected. Keeping each wait's own capability and intent is
   * what lets the operator cancel the queued one while the active one still completes.
   */
  reads: OutstandingRead[]
  /**
   * How many read waits this run has settled, any terminal.
   *
   * `reads` is the live queue (0 -> 1 -> 0), so it says "something is outstanding" but cannot
   * tell two sequential reads apart. A scene that submits a second read needs the monotonic
   * count: the App keeps showing the previous read's value, so only a settled-operation
   * count distinguishes "the read I just asked for finished" from "the last one did".
   */
  readTotal: number
  /**
   * How many MTU queries this run has settled, any terminal.
   *
   * Same reason as `readTotal`: a scene that re-queries MTU after `mtu-request` needs a
   * monotonic counter so `wait(mtu=done)` never matches the pre-request query's stale status.
   */
  mtuQueryTotal: number
  /**
   * How many descriptor reads this run has settled, any terminal.
   *
   * Same reason as `readTotal`: the App keeps the previous CCCD value on screen, so a scene
   * whose expected bytes equal that value cannot tell a fresh read from a carried-over one
   * without a monotonic count. A plan advances this field to force a read it cannot infer.
   */
  descriptorReadTotal: number
  cancelReadPending: boolean
  notifications?: BlengSubscription
  notifyPending: boolean
  notifyTerminal: boolean
  /** A refused disable: the phase says `unverified` until a value proves otherwise. */
  unverifiedNotification: boolean
  connectPending: boolean
  connectHandle?: PendingOperation<BlengConnectOutcome>
  cancelConnectPending: boolean
  disconnectPending: boolean
  gattPending: boolean
  /** One link-fact operation at a time: the backend serializes link I/O anyway. */
  linkFactPending: boolean
  descriptorPending: boolean
  /** One inventory query at a time; it is an owner command, not a link command. */
  deviceQueryPending: boolean
  /** One standing auto-connect request at a time. */
  autoPending: boolean
  /** One bonding operation at a time. */
  bondPending: boolean
  /** One platform-identity adopt at a time (it is an owner operation, not a link command). */
  platformAdoptPending: boolean
  /**
   * Set by the first observed end of this link, and never cleared while the run exists.
   *
   * Two facts can report one end — the operator's own disconnect receipt and the connection's
   * retained end — and whichever arrives second must not resurrect the link.
   */
  linkEnded: boolean
  // Local observation identity only; never a native generation or device ID.
  observation: object
  phase: Phase
  terminal: boolean
  startPending: boolean
  pullPending: boolean
  stopPending: boolean
  stopWaitConsumed: boolean
  cancelStartPending: boolean
  cancelStopPending: boolean
}
interface OutstandingRead {
  /** The one pending wait, kept because cancelling is a separate, explicit control. */
  pending: PendingOperation<BlengReadOutcome>
  /** Set by this run's own cancel control, never inferred from a native code alone. */
  cancelRequested: boolean
}
interface Inputs {
  centralRef: RefObject<BlengCentral | undefined>
  centralReady: boolean
  controlsEnabled: boolean
  record: (action: ScanAction) => number
  settle: (sequence: number, result: 'succeeded' | 'failed', detail?: string) => void
}
const emptyView = (): ScanView => ({
  phase: 'idle', link: 'none', linkEnd: 'none', gattPhase: 'none', notifyPhase: 'none',
  accepted: false, retained: false, total: 0, samples: [], notifyTotal: 0, notifySamples: [],
  gattRead: 'none',
  mtuPhase: 'none', mtuRequestPhase: 'none', priorityPhase: 'none', refreshPhase: 'none',
  descriptorPhase: 'none', descriptorWritePhase: 'none',
  deviceQueryPhase: 'none',
  adoptPhase: 'none',
  platformAdoptPhase: 'none',
  autoPhase: 'none',
  bondPhase: 'none',
})
const message = (cause: unknown): string => cause instanceof Error ? cause.message : String(cause)
/**
 * One failure's ledger text, whether it arrived as a native record or through the await layer.
 *
 * `pendingOperation` raises the same `BlengFailureInfo` a submission would have returned, so the
 * two paths cannot drift into different wording in the App's own record.
 */
const operationFailureText = (cause: unknown): string =>
  cause instanceof BlengOperationError ? scanFailureText(cause.failure) : message(cause)
/**
 * BLeng's own cancellation code, as the FFI layer projects it.
 *
 * `crates/bleng/src/failure.rs` composes `bleng.<code>`, so the code for
 * `BlengError::Cancelled` is `bleng.cancelled` — not `cancelled`. Comparing the bare word
 * meant a cancellation this run had requested was reported as a peer fault.
 */
const CANCELLED_CODE = 'bleng.cancelled'
/**
 * The projection's identity for "your own deadline expired".
 *
 * A deadline is the caller's bound, not a fact about the link, so an end observer re-arms after
 * one instead of treating it as a result.
 */
/**
 * The one code a platform uses for "this capability does not exist on this OS".
 *
 * `crates/bleng/src/failure.rs` composes the code as `<path>.not_supported`:
 * `bleng.dispatch_rejected.not_supported` when the engine refuses a submission, and
 * `bleng.operation.not_supported` when the backend reports the refusal as the operation's own
 * terminal (Android's adapter power request takes that path). One answer, two shapes — so the
 * check is on the terminal segment. Matching one full string reported a correct platform
 * refusal as a failure (measured on `adapter-control`, 2026-11-26).
 */
const NOT_SUPPORTED_SUFFIX = '.not_supported'
/**
 * Whether a failure is the platform saying "this capability does not exist here".
 *
 * `unsupported` is an answer and `failed` is a fault; they must never be conflated, and neither
 * may depend on which boundary the refusal came from.
 */
const isNotSupported = (failure: BlengFailureInfo | undefined): boolean =>
  failure !== undefined
  && (failure.code === 'not_supported' || failure.code.endsWith(NOT_SUPPORTED_SUFFIX))
/**
 * The MTU this App asks for when the operator requests one.
 *
 * 247 leaves 244 bytes of ATT payload, the largest single write that fits the default
 * 4-byte L2CAP header without fragmentation on the platforms we test. It is a *request*:
 * the peer may negotiate less, and CoreBluetooth refuses the request entirely.
 */
const EXPECTED_MTU = 247
const OBSERVATION_TIMEOUT_CODE = 'bleng.timeout'
/**
 * The observation budget the App declares when a run starts without one.
 *
 * Scenes read this value back from the run-status projection, so it is stated once here
 * and restored by `reset()` rather than left to whatever a prior run typed in.
 */
const DEFAULT_OBSERVATION_TIMEOUT_TEXT = '5000'
export function scanFailureText(failure: BlengFailureInfo): string {
  const platform = failure.platform
  return `${failure.domain}/${failure.code}: ${failure.message}${platform
    ? ` [${platform.platform}${platform.code === undefined ? '' : `/${platform.code}`}${platform.name === undefined ? '' : ` ${platform.name}`}${platform.message === undefined ? '' : `: ${platform.message}`}]` : ''}`
}
function binary(payload: ArrayBuffer): string {
  const prefix = Array.from(new Uint8Array(payload, 0, Math.min(16, payload.byteLength)),
    byte => byte.toString(16).padStart(2, '0')).join(' ')
  return `${payload.byteLength} bytes [${prefix}${payload.byteLength > 16 ? ' …' : ''}]`
}
function limited(values: string[], limit: number): string {
  return `${values.slice(0, limit).map(value => value.slice(0, 160)).join(', ') || 'none'}${values.length > limit ? ` (+${values.length - limit} omitted)` : ''}`
}
function summary(value: BlengScanAdvertisement): string {
  // Do not retain the opaque peripheral, payload buffers, or unbounded native arrays in UI state.
  const manufacturers = value.manufacturerData.slice(0, 4).map(item => `company=${item.companyId}: ${binary(item.payload)}`)
  const services = value.serviceData.slice(0, 4).map(item => `service=${item.serviceUuid.slice(0, 160)}: ${binary(item.payload)}`)
  return `name=${value.localName === undefined ? 'not reported' : JSON.stringify(value.localName.slice(0, 160))}; rssi=${value.rssi ?? 'not reported'}; connectable=${value.connectable ?? 'not reported'}\nservices=${limited(value.advertisedServices, 8)}\nmanufacturer=${manufacturers.join(', ') || 'none'}${value.manufacturerData.length > 4 ? ' (more omitted)' : ''}\nservice data=${services.join(', ') || 'none'}${value.serviceData.length > 4 ? ' (more omitted)' : ''}`
}

export function useManualScan({ centralRef, centralReady, controlsEnabled, record, settle }: Inputs) {
  const runRef = useRef<ScanRun | undefined>(undefined)
  /**
   * The owner-scoped inventory probe.
   *
   * `bonded` and `companion` are facts about the adapter, not steps of a link, so the Probe page
   * must be able to answer them before any scan exists — a scene may ask them on a session that
   * never started one. They remain bounded to one owner: the request carries the `BlengCentral`
   * it was made through, and an answer is published only while that exact request is still the
   * live one. `connected` stays inside the run, because its whole claim is a comparison against
   * that run's link.
   */
  const inventoryRef = useRef<
    { central: BlengCentral; observation: object; pending: boolean } | undefined
  >(undefined)
  const inventoryPendingFor = (central: BlengCentral | undefined): boolean => {
    const probe = inventoryRef.current
    return central !== undefined && probe !== undefined && probe.central === central && probe.pending
  }
  /**
   * The owner-scoped adopt record.
   *
   * Adopting re-addresses a key the platform reported, so it is neither a link step nor a scan
   * step: it must stay answerable beside a live inventory and must be fenced on the owner alone
   * (see `workbench-page-architecture.md` R6), exactly like the inventory probe. The
   * answer is published only while this exact request is still the live one.
   */
  const adoptRef = useRef<
    { central: BlengCentral; observation: object; pending: boolean } | undefined
  >(undefined)
  const adoptPendingFor = (central: BlengCentral | undefined): boolean => {
    const held = adoptRef.current
    return central !== undefined && held !== undefined && held.central === central && held.pending
  }
  const [view, setView] = useState<ScanView>(emptyView)
  const [timeoutText, setTimeoutText] = useState(DEFAULT_OBSERVATION_TIMEOUT_TEXT)
  const timeout = /^\d+$/.test(timeoutText) ? Number(timeoutText) : NaN
  const timeoutRef = useRef(timeout)
  timeoutRef.current = timeout
  const validTimeout = Number.isSafeInteger(timeout) && timeout > 0
  const [filterText, setFilterText] = useState('')
  const filter = parseScanFilter(filterText)
  const validFilter = filter.error === undefined
  const current = (run: ScanRun, observation = run.observation): boolean =>
    runRef.current === run && centralRef.current === run.central && run.observation === observation
  const publish = (run: ScanRun, patch: Partial<ScanView> = {}): void => {
    if (!current(run)) return
    const next = { ...patch }
    // A link that ended stays ended. `publish` is the single writer of `link`, so the guard belongs
    // here rather than at each of the paths that can report an end.
    if (run.linkEnded && next.link !== undefined && next.link !== 'disconnected') delete next.link
    if (next.phase) run.phase = next.phase
    setView(previous => ({ ...previous, ...next }))
  }
  const usable = (): ScanRun | undefined => {
    const run = runRef.current
    return controlsEnabled && run && current(run) && !run.terminal ? run : undefined
  }
  const reset = (): void => {
    // A session is a new run, so the inputs that *declare* what it does start from their
    // defaults again. A batched sequence runs several scenes in one App process: carrying a
    // previous scene's service filter, characteristic target or observation budget into the
    // next would leave the two runs disagreeing about what was requested.
    runRef.current = undefined
    inventoryRef.current = undefined
    adoptRef.current = undefined
    setView(emptyView())
    setFilterText('')
    setTimeoutText(DEFAULT_OBSERVATION_TIMEOUT_TEXT)
    setGattTarget('')
    setDescriptorTarget(CCCD_UUID)
  }
  /**
   * Records the link's one end, whichever fact reported it first.
   *
   * Only a live link can offer the commands retired here; the topology stays on screen as history,
   * but it is no longer addressable. A reported platform failure for the end is kept as the run's
   * newest failure; an end without one never clears a failure that really happened.
   */
  const settleEnd = (run: ScanRun, observation: object, by: BlengEndReason,
    failure?: BlengFailureInfo): void => {
    if (!current(run, observation) || run.linkEnded) return
    run.linkEnded = true
    // A subscription cannot outlive the link that carries it. Retiring the phase here is what
    // keeps the App from claiming `subscribed` on a link it is reporting dead, and the lane's
    // terminal is what stops offering a pull that could only be answered over that link.
    const carriedSubscription = run.notifications !== undefined && !run.notifyTerminal
    run.connection = undefined
    run.gatt = undefined
    run.notifications = undefined
    if (carriedSubscription) run.notifyTerminal = true
    const detail = failure && scanFailureText(failure)
    publish(run, {
      link: 'disconnected', linkEnd: by,
      ...(carriedSubscription
        ? { notifyPhase: 'ended' as const, notifyError: undefined }
        : {}),
      ...(detail === undefined ? {} : { error: detail }),
    })
  }
  const ownerClosing = (): void => {
    const run = runRef.current
    // Keep all controls until close succeeds, but fence already-pending observations now.
    if (run) {
      run.observation = {}
      // A closing engine must not lend its observation or connection capabilities to new commands.
      run.peripheral = undefined
      run.connection = undefined
      run.notifications = undefined
    }
    // The inventory probe is the other capability this owner lent out; retiring the record is
    // what stops an in-flight answer from being published by a session that is already closing.
    inventoryRef.current = undefined
    adoptRef.current = undefined
  }
  const ownerClosed = (): void => {
    const run = runRef.current
    if (run) {
      publish(run, { phase: 'ownerClosed', retained: false })
      runRef.current = undefined
    }
  }
  const canStart = centralReady && validTimeout && validFilter
    && (!runRef.current || runRef.current.terminal)
  const start = async (): Promise<void> => {
    const central = centralRef.current
    if (!centralReady || !validTimeout || !validFilter || !central || (runRef.current && !runRef.current.terminal)) return
    runRef.current = undefined
    const submission = record('begin-scan')
    let scan: BlengScan
    try {
      // The filter is the scan request itself, so the run never silently scans wider.
      const result = central.beginScan({ serviceUuids: filter.uuids, allowDuplicates: false })
      if ('failure' in result) {
        const detail = scanFailureText(result.failure)
        settle(submission, 'failed', detail)
        setView({ ...emptyView(), phase: 'failed', error: detail })
        return
      }
      scan = result.scan
      settle(submission, 'succeeded')
    } catch (cause) {
      const detail = message(cause)
      settle(submission, 'failed', detail)
      setView({ ...emptyView(), phase: 'failed', error: detail })
      return
    }
    const run: ScanRun = { central, scan, observation: {}, phase: 'accepted', terminal: false,
      startPending: true, pullPending: false, stopPending: false, stopWaitConsumed: false,
      cancelStartPending: false, cancelStopPending: false, connectPending: false,
      cancelConnectPending: false,
      disconnectPending: false, linkEnded: false, gattPending: false, notifyPending: false,
      linkFactPending: false, descriptorPending: false,
      deviceQueryPending: false,
      autoPending: false,
      bondPending: false,
      platformAdoptPending: false,
      reads: [], readTotal: 0, mtuQueryTotal: 0, descriptorReadTotal: 0, cancelReadPending: false,
      notifyTerminal: false, unverifiedNotification: false }
    runRef.current = run
    setView({ ...emptyView(), phase: 'accepted', accepted: true, retained: true })
    const observation = run.observation
    const sequence = record('scan-start-wait')
    publish(run, { phase: 'starting' })
    try {
      const result = await scan.waitUntilStarted(timeout)
      const detail = result.failure && scanFailureText(result.failure)
      // Historical evidence settles even when this observation can no longer update the scan UI.
      settle(sequence, detail === undefined ? 'succeeded' : 'failed', detail)
      if (!current(run, observation)) return
      if (!run.terminal) publish(run, {
        ...(!run.stop && run.phase !== 'stopPending' ? { phase: detail === undefined ? 'running' : 'failed' } : {}),
        error: detail,
      })
    } catch (cause) {
      const detail = message(cause)
      settle(sequence, 'failed', detail)
      if (!current(run, observation)) return
      if (!run.terminal) publish(run, { error: detail, ...(!run.stop ? { phase: 'failed' } : {}) })
    } finally {
      run.startPending = false
      if (current(run, observation)) publish(run)
    }
  }
  const pull = async (): Promise<void> => {
    const run = usable()
    if (!run || run.pullPending || !validTimeout) return
    run.pullPending = true
    const observation = run.observation
    const sequence = record('scan-pull')
    publish(run)
    try {
      const result = await run.scan.nextEvent(timeout)
      if ('failure' in result) {
        const detail = scanFailureText(result.failure)
        settle(sequence, 'failed', detail)
        if (!current(run, observation)) return
        if (!run.terminal) publish(run, { error: detail, phase: run.stopPending ? 'stopPending' : 'failed' })
      } else if ('ended' in result) {
        const end = result.ended
        const detail = end.failure ? scanFailureText(end.failure) : end.reason === 'failed' ? 'Scan ended: failed (no failure details reported)' : undefined
        settle(sequence, detail === undefined ? 'succeeded' : 'failed', detail ?? `ended: ${end.reason}`)
        if (!current(run, observation)) return
        run.terminal = true
        publish(run, { phase: end.reason === 'ownerClosed' ? 'ownerClosed' : detail ? 'failed'
          : end.reason === 'requested' ? 'stopped' : 'ended', ended: end.reason, error: detail, retained: false })
      } else {
        settle(sequence, 'succeeded')
        if (!current(run, observation)) return
        if (!run.terminal) {
          // Keep only the newest capability; earlier observations are never re-addressed.
          run.peripheral = result.advertisement.peripheral
          const sample = summary(result.advertisement)
          setView(previous => ({ ...previous, total: previous.total + 1, samples: [...previous.samples, sample].slice(-8) }))
        }
      }
    } catch (cause) {
      const detail = message(cause)
      settle(sequence, 'failed', detail)
      if (!current(run, observation)) return
      if (!run.terminal) publish(run, { error: detail, phase: run.stopPending ? 'stopPending' : 'failed' })
    } finally {
      run.pullPending = false
      if (current(run, observation)) publish(run)
    }
  }
  const stop = async (): Promise<void> => {
    const run = usable()
    if (!run || run.stopPending || !validTimeout) return
    const observation = run.observation
    const sequence = record('scan-stop')
    run.stopPending = true
    publish(run, { phase: 'stopPending' })
    try {
      if (!run.stop || run.stopWaitConsumed) {
        const result = run.scan.beginStop()
        if ('failure' in result) {
          const detail = scanFailureText(result.failure)
          settle(sequence, 'failed', detail)
          publish(run, { phase: 'failed', error: detail })
          return
        }
        run.stop = result.stop
      }
      // A wait consumes its result even on timeout/failure; retain the handle for cancel.
      run.stopWaitConsumed = true
      const result = await run.stop.wait(timeout)
      if (result.failure?.domain === 'input' && result.failure.code === 'invalid_timeout') {
        run.stopWaitConsumed = false
      }
      const detail = result.failure && scanFailureText(result.failure)
      settle(sequence, detail === undefined ? 'succeeded' : 'failed', detail)
      if (!current(run, observation)) return
      if (!run.terminal) {
        if (detail === undefined) run.terminal = true
        publish(run, { phase: detail === undefined ? 'stopped' : 'failed', error: detail, retained: detail !== undefined })
      }
    } catch (cause) {
      const detail = message(cause)
      settle(sequence, 'failed', detail)
      if (!current(run, observation)) return
      if (!run.terminal) publish(run, { phase: 'failed', error: detail })
    } finally {
      run.stopPending = false
      if (current(run, observation)) publish(run)
    }
  }
  const cancel = async (target: 'start' | 'stop'): Promise<void> => {
    const run = usable()
    const key = target === 'start' ? 'cancelStartPending' : 'cancelStopPending'
    if (!run || run[key] || (target === 'stop' && !run.stop)) return
    run[key] = true
    const observation = run.observation
    const sequence = record(target === 'start' ? 'scan-cancel-start' : 'scan-cancel-stop')
    publish(run)
    try {
      const result = await (target === 'start' ? run.scan.cancelStart() : run.stop!.cancel())
      const detail = result.failure && scanFailureText(result.failure)
      settle(sequence, detail === undefined ? 'succeeded' : 'failed', detail)
      if (!current(run, observation)) return
      if (detail && !run.terminal) publish(run, { error: detail })
    } catch (cause) {
      const detail = message(cause)
      settle(sequence, 'failed', detail)
      if (!current(run, observation)) return
      if (!run.terminal) publish(run, { error: detail })
    } finally {
      run[key] = false
      if (current(run, observation)) publish(run)
    }
  }
  const active = !!usable()
  // A capability outlives the scan session that observed it, so link controls do not require a
  // non-terminal scan. They still require the same live owner and a non-retired observation.
  const linkable = (): ScanRun | undefined => {
    const run = runRef.current
    if (!controlsEnabled || !run || !current(run) || !run.peripheral) return undefined
    return run
  }
  /** A command that needs a live link, as the App itself reports the link. */
  const linked = (): boolean => view.link === 'connected' && !!linkable()
  /**
   * Watches the end of the link this run established, on that connection's own lane.
   *
   * This is the only way to learn about an end nobody here caused: the engine reports the terminal
   * on the capability that owns the link, so this sends no command, reads no device state and never
   * infers an end from another command's failure. A deadline is not a fact, so it re-arms; anything
   * else the lane reports is a failure of observation itself, and watching stops.
   */
  const observeLinkEnd = async (run: ScanRun, observation: object, connection: BlengConnection):
  Promise<void> => {
    for (;;) {
      let next: BlengConnectionNext
      try {
        const liveTimeout = Number.isSafeInteger(timeoutRef.current) && timeoutRef.current > 0
          ? timeoutRef.current
          : Number(DEFAULT_OBSERVATION_TIMEOUT_TEXT)
        next = await connection.awaitEnd(liveTimeout)
      } catch {
        return
      }
      if (!current(run, observation)) return
      if ('ended' in next) {
        settleEnd(run, observation, next.ended.reason, next.ended.failure)
        return
      }
      if (next.failure.code !== OBSERVATION_TIMEOUT_CODE) return
    }
  }
  const freshLinkReset = (): Partial<ScanView> => ({
    gattPhase: 'none',
    gatt: undefined,
    gattError: undefined,
    gattResult: undefined,
    gattRead: 'none',
    gattCancel: undefined,
    rssi: undefined,
    rssiError: undefined,
    notifyPhase: 'none',
    notifyMode: undefined,
    notifyError: undefined,
    notifySamples: [],
    notifyTotal: 0,
    mtuPhase: 'none',
    mtuValue: undefined,
    mtuRequestPhase: 'none',
    priorityPhase: 'none',
    refreshPhase: 'none',
    descriptorPhase: 'none',
    descriptorValue: undefined,
    descriptorWritePhase: 'none',
    bondPhase: 'none',
  })
  const connect = async (): Promise<void> => {
    const run = linkable()
    const peripheral = run?.peripheral
    if (!run || !peripheral || run.connectPending || !validTimeout) return
    run.connectPending = true
    run.linkEnded = false
    const observation = run.observation
    const submission = record('connect')
    publish(run, { link: 'connecting', linkEnd: 'none', error: undefined })
    // One accepted operation, awaited through the shared layer: a refused submission throws
    // here (before any wait is submitted) and a settled failure arrives through the same
    // handle, so the App cannot forget the second check.
    let pending: PendingOperation<BlengConnectOutcome> | undefined
    try {
      try {
        pending = pendingOperation(peripheral.beginConnect(), timeout)
        run.connectHandle = pending
        settle(submission, 'succeeded')
        if (current(run, observation)) publish(run)
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(submission, 'failed', detail)
        if (!current(run, observation)) return
        publish(run, { link: 'none', error: detail })
        return
      }
      const sequence = record('connect-wait')
      try {
        const result = await pending.result
        settle(sequence, 'succeeded')
        if (!current(run, observation)) return
        if (!result.connection) {
          // The type says a connection is always here. A native answer that is not one must not
          // become a claimed link merely because the layer typed it as accepted.
          publish(run, { link: 'none', error: 'native bridge returned no connection' })
          return
        }
        run.linkEnded = false
        run.connection = result.connection
        publish(run, { ...freshLinkReset(), link: 'connected', linkEnd: 'none', error: undefined })
        // The lane exists before this call returns; a link that already ended is still retained.
        void observeLinkEnd(run, observation, result.connection)
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(sequence, 'failed', detail)
        if (!current(run, observation)) return
        publish(run, { link: 'none', error: detail })
      }
    } finally {
      if (pending !== undefined && run.connectHandle === pending) run.connectHandle = undefined
      run.connectPending = false
      if (current(run, observation)) publish(run)
    }
  }
  const cancelConnect = async (): Promise<void> => {
    const run = linkable()
    const handle = run?.connectHandle
    if (!run || !handle || run.cancelConnectPending) return
    run.cancelConnectPending = true
    const observation = run.observation
    const sequence = record('cancel-connect')
    try {
      const receipt = await handle.cancel()
      const detail = receipt.failure && scanFailureText(receipt.failure)
      settle(sequence, detail === undefined ? 'succeeded' : 'failed', detail)
      if (!current(run, observation)) return
      if (detail !== undefined) publish(run, { error: detail })
    } catch (cause) {
      const detail = operationFailureText(cause)
      settle(sequence, 'failed', detail)
      if (!current(run, observation)) return
      publish(run, { error: detail })
    } finally {
      run.cancelConnectPending = false
      if (current(run, observation)) publish(run)
    }
  }
  /**
   * Ask the platform to link whenever the peer becomes available.
   *
   * This is not `connect` with a longer wait: the scene proves the difference by asking while
   * the peer is *absent*, so a link that only appears after the peer returns cannot be the
   * plain connect path. Stores `run.connectHandle` while pending so `cancel-connect` can cancel
   * an armed standing auto-connect just like a direct connect.
   */
  const autoConnect = async (): Promise<void> => {
    const run = linkable()
    const peripheral = run?.peripheral
    if (!run || !peripheral || run.autoPending || view.link === 'connected' || !validTimeout) return
    run.autoPending = true
    run.linkEnded = false
    const observation = run.observation
    const submission = record('auto-connect')
    const terminal = (detail: string, failure?: BlengFailureInfo): Partial<ScanView> => ({
      autoPhase: isNotSupported(failure) ? 'unsupported' : 'failed',
      link: 'none',
      error: detail,
    })
    let pending: PendingOperation<BlengConnectOutcome> | undefined
    try {
      try {
        pending = pendingOperation(peripheral.beginAutoConnect(), timeout)
        run.connectHandle = pending
        settle(submission, 'succeeded')
        if (current(run, observation)) {
          publish(run, { autoPhase: 'pending', link: 'connecting', linkEnd: 'none', error: undefined })
        }
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(submission, 'failed', detail)
        if (!current(run, observation)) return
        const failure = cause instanceof BlengOperationError ? cause.failure : undefined
        publish(run, terminal(detail, failure))
        return
      }
      const sequence = record('auto-connect-wait')
      try {
        const result = await pending.result
        settle(sequence, 'succeeded')
        if (!current(run, observation)) return
        if (!result.connection) {
          publish(run, { autoPhase: 'failed', link: 'none', error: 'native bridge returned no connection' })
          return
        }
        run.linkEnded = false
        run.connection = result.connection
        publish(run, { ...freshLinkReset(), autoPhase: 'done', link: 'connected', linkEnd: 'none', error: undefined })
        void observeLinkEnd(run, observation, result.connection)
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(sequence, 'failed', detail)
        if (!current(run, observation)) return
        const failure = cause instanceof BlengOperationError ? cause.failure : undefined
        publish(run, terminal(detail, failure))
      }
    } finally {
      if (pending !== undefined && run.connectHandle === pending) run.connectHandle = undefined
      run.autoPending = false
      if (current(run, observation)) publish(run)
    }
  }
  const disconnect = async (): Promise<void> => {
    const run = linkable()
    const connection = run?.connection
    if (!run || !connection || run.disconnectPending || !validTimeout) return
    run.disconnectPending = true
    const observation = run.observation
    const submission = record('disconnect')
    publish(run, { link: 'disconnecting', error: undefined })
    try {
      let pending: PendingOperation<unknown>
      try {
        pending = pendingOperation(connection.beginDisconnect(), timeout)
        settle(submission, 'succeeded')
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(submission, 'failed', detail)
        if (!current(run, observation)) return
        publish(run, { link: 'connected', error: detail })
        return
      }
      const sequence = record('disconnect-wait')
      try {
        await pending.result
        settle(sequence, 'succeeded')
        if (!current(run, observation)) return
        // A successful disconnect is the same fact the connection's own lane retains, so it goes
        // through the one writer of link ends rather than publishing a second, divergent view.
        settleEnd(run, observation, 'requested')
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(sequence, 'failed', detail)
        if (!current(run, observation)) return
        // A failed disconnect keeps the link: native state is unknown, not disconnected.
        publish(run, { link: 'connected', error: detail })
      }
    } finally {
      run.disconnectPending = false
      if (current(run, observation)) publish(run)
    }
  }
  /** Discovery needs a live connection capability, not merely a previous topology on screen. */
  const discoverable = (): ScanRun | undefined => {
    const run = runRef.current
    if (!controlsEnabled || !run || !current(run) || !run.connection) return undefined
    return run
  }
  const discover = async (): Promise<void> => {
    const run = discoverable()
    const connection = run?.connection
    if (!run || !connection || run.gattPending || !validTimeout) return
    run.gattPending = true
    const observation = run.observation
    const submission = record('gatt-discover')
    publish(run, { gattPhase: 'discovering', gattError: undefined, gattResult: undefined })
    try {
      let pending: PendingOperation<BlengGattSessionOutcome>
      try {
        pending = pendingOperation(connection.beginDiscoverGatt(), timeout)
        settle(submission, 'succeeded')
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(submission, 'failed', detail)
        if (!current(run, observation)) return
        publish(run, { gattPhase: 'failed', gattError: detail })
        return
      }
      const sequence = record('gatt-discover-wait')
      try {
        const result = await pending.result
        settle(sequence, 'succeeded')
        if (!current(run, observation)) return
        if (!result.session) {
          // Same rule as the connect lane: a typed success that is not actually a session must
          // not become a claimed topology.
          publish(run, { gattPhase: 'failed', gattError: 'native bridge returned no session' })
          return
        }
        // The session capability is consumed once here; the UI keeps only a bounded projection.
        run.gatt = projectGatt(result.session)
        publish(run, { gattPhase: 'ready', gatt: run.gatt, gattError: undefined })
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(sequence, 'failed', detail)
        if (!current(run, observation)) return
        publish(run, { gattPhase: 'failed', gattError: detail })
      }
    } finally {
      run.gattPending = false
      if (current(run, observation)) publish(run)
    }
  }
  const read = async (target: string): Promise<void> => {
    const run = linkable()
    const entry = resolveGattTarget(run?.gatt, target).entry
    if (!run || !entry || run.gattPending || !validTimeout) return
    run.gattPending = true
    const observation = run.observation
    const submission = record('gatt-read')
    publish(run, { gattError: undefined, gattResult: undefined, gattCancel: undefined, gattRead: 'none' })
    let outstanding: OutstandingRead | undefined
    let pending: PendingOperation<BlengReadOutcome>
    try {
      pending = pendingOperation(entry.capability.beginRead(), timeout)
    } catch (cause) {
      const detail = operationFailureText(cause)
      settle(submission, 'failed', detail)
      run.gattPending = false
      if (!current(run, observation)) return
      publish(run, { gattError: detail, gattRead: 'failed' })
      return
    }
    run.gattPending = false
    // The submission settles here: `beginRead` returned a capability, and the wait that
    // follows is a separate receipt. Leaving this pending would hide an accepted read.
    settle(submission, 'succeeded')
    // The wait keeps its own handle and intent, so cancelling is a separate channel and
    // never has to be inferred from a native code after the fact.
    outstanding = { pending, cancelRequested: false }
    run.reads.push(outstanding)
    publish(run, { gattRead: 'waiting' })
    const sequence = record('gatt-read-wait')
    try {
      const value = await pending.result
      settle(sequence, 'succeeded')
      if (!current(run, observation)) return
      if (value.value === undefined) {
        publish(run, { gattError: 'native bridge returned no value', gattRead: 'failed' })
        return
      }
      publish(run, { gattResult: `${entry.uuid}: ${binary(value.value)}`, gattRead: 'done' })
    } catch (cause) {
      const failure = cause instanceof BlengOperationError ? cause.failure : undefined
      const detail = failure ? scanFailureText(failure) : message(cause)
      const cancelled =
        failure?.domain === 'operation' && failure.code === CANCELLED_CODE
        && outstanding.cancelRequested
      settle(sequence, 'failed', detail)
      if (!current(run, observation)) return
      if (cancelled) {
        // A requested cancellation is a terminal the operator asked for, not a peer fault.
        publish(run, { gattRead: 'cancelled', gattCancel: detail, gattError: undefined })
      } else {
        publish(run, { gattError: detail, gattRead: 'failed' })
      }
    } finally {
      run.gattPending = false
      run.reads = run.reads.filter(item => item !== outstanding)
      // Count the wait, not the submission: a read that never produced a wait has no
      // terminal to report, and its failure is already `gattRead=failed`.
      if (outstanding !== undefined) run.readTotal += 1
      if (current(run, observation)) publish(run)
    }
  }
  /**
   * Cancel the newest outstanding read; the older ones keep waiting.
   *
   * BLeng's cancel is independent of the result and is not rollback. The cancelled wait
   * still settles its own receipt (it did not succeed), and this run publishes
   * `gattRead=cancelled` only for a cancellation it requested itself. A rejected cancel
   * leaves the wait outstanding and names the rejection, so a request is never read as a
   * result.
   */
  const cancelRead = async (): Promise<void> => {
    const run = linkable()
    const target = run?.reads[run.reads.length - 1]
    if (!run || !target || run.cancelReadPending) return
    run.cancelReadPending = true
    target.cancelRequested = true
    const observation = run.observation
    const sequence = record('gatt-read-cancel')
    publish(run)
    try {
      const result = await target.pending.cancel()
      const detail = result.failure && scanFailureText(result.failure)
      settle(sequence, detail === undefined ? 'succeeded' : 'failed', detail)
      if (!current(run, observation)) return
      if (detail !== undefined) publish(run, { gattError: detail })
    } catch (cause) {
      const detail = message(cause)
      settle(sequence, 'failed', detail)
      if (!current(run, observation)) return
      publish(run, { gattError: detail })
    } finally {
      run.cancelReadPending = false
      if (current(run, observation)) publish(run)
    }
  }
  const writeWithMode = async (
    target: string,
    text: string,
    explicitType?: BlengWriteType,
  ): Promise<void> => {
    const run = linkable()
    const entry = resolveGattTarget(run?.gatt, target).entry
    if (!run || !entry || run.gattPending || !validTimeout) return
    const writeType: BlengWriteType = explicitType
      ?? (entry.properties.writableWithResponse ? 'withResponse' : 'withoutResponse')
    if (writeType === 'withoutResponse' && !entry.properties.writableWithoutResponse) return
    run.gattPending = true
    const observation = run.observation
    const submitAction: ScanAction =
      explicitType === 'withoutResponse' ? 'gatt-write-no-response' : 'gatt-write'
    const waitAction: ScanAction =
      explicitType === 'withoutResponse' ? 'gatt-write-no-response-wait' : 'gatt-write-wait'
    const submission = record(submitAction)
    publish(run, { gattError: undefined, gattResult: undefined })
    const payload = new TextEncoder().encode(text)
    try {
      let pending: PendingOperation<unknown>
      try {
        pending = pendingOperation(
          entry.capability.beginWrite(payload.buffer, writeType), timeout,
        )
        // The submission settles here: `beginWrite` returned a capability, and the wait
        // that follows is a separate receipt. Leaving this pending would hide an accepted
        // write behind the same `pending` label a never-answered submission would show.
        settle(submission, 'succeeded')
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(submission, 'failed', detail)
        if (!current(run, observation)) return
        publish(run, { gattError: detail })
        return
      }
      const sequence = record(waitAction)
      try {
        await pending.result
        settle(sequence, 'succeeded')
        if (!current(run, observation)) return
        // A completion receipt is not a read-back; the UI never claims the peer stored the value.
        publish(run, {
          gattResult: `${entry.uuid}: wrote ${payload.byteLength} bytes (${writeType})`,
        })
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(sequence, 'failed', detail)
        if (!current(run, observation)) return
        publish(run, { gattError: detail })
      }
    } finally {
      run.gattPending = false
      if (current(run, observation)) publish(run)
    }
  }
  const write = (target: string, text: string): Promise<void> =>
    writeWithMode(target, text)
  const writeNoResponse = (target: string, text: string): Promise<void> =>
    writeWithMode(target, text, 'withoutResponse')
  const readRssi = async (): Promise<void> => {
    const run = discoverable()
    const connection = run?.connection
    if (!run || !connection || run.gattPending || !validTimeout) return
    run.gattPending = true
    const observation = run.observation
    const submission = record('rssi')
    publish(run, { rssi: undefined, rssiError: undefined })
    try {
      let pending: PendingOperation<{ rssi: number }>
      try {
        pending = pendingOperation(connection.beginReadRssi(), timeout)
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(submission, 'failed', detail)
        if (!current(run, observation)) return
        publish(run, { rssiError: detail })
        return
      }
      try {
        const reading = await pending.result
        settle(submission, 'succeeded')
        if (!current(run, observation)) return
        if (reading.rssi === undefined) {
          publish(run, { rssiError: 'native bridge returned no rssi' })
          return
        }
        publish(run, { rssi: reading.rssi, rssiError: undefined })
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(submission, 'failed', detail)
        if (!current(run, observation)) return
        publish(run, { rssiError: detail })
      }
    } finally {
      run.gattPending = false
      if (current(run, observation)) publish(run)
    }
  }
  /**
   * One link-fact operation (MTU query/request, connection priority, cache refresh).
   *
   * The four lanes share everything that must not drift: the submission is awaited through
   * the same layer, the ledger records submission and wait separately, and the terminal is
   * one of `done` / `unsupported` / `failed`. `unsupported` is read from the platform's own
   * refusal code, because "this OS cannot do it" is an answer a scene must be able to assert
   * without accepting a timeout or a failure in its place.
   */
  const linkFact = async (
    action: 'mtu-query' | 'mtu-request' | 'priority' | 'refresh',
    field: 'mtuPhase' | 'mtuRequestPhase' | 'priorityPhase' | 'refreshPhase',
    submit: (connection: BlengConnection) => object,
    applied: (receipt: object) => Partial<ScanView>,
  ): Promise<void> => {
    const run = linkable()
    const connection = run?.connection
    if (!run || !connection || run.linkFactPending || !validTimeout) return
    run.linkFactPending = true
    const observation = run.observation
    const submission = record(action)
    publish(run, { [field]: 'pending', error: undefined } as Partial<ScanView>)
    const terminal = (detail: string, failure?: BlengFailureInfo): Partial<ScanView> => ({
      [field]: isNotSupported(failure) ? 'unsupported' : 'failed',
      error: detail,
    } as Partial<ScanView>)
    try {
      let pending: PendingOperation<Record<string, unknown>>
      try {
        pending = pendingOperation(submit(connection), timeout)
        settle(submission, 'succeeded')
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(submission, 'failed', detail)
        if (!current(run, observation)) return
        const failure = cause instanceof BlengOperationError ? cause.failure : undefined
        publish(run, terminal(detail, failure))
        return
      }
      const sequence = record(`${action}-wait` as ScanAction)
      try {
        const receipt = await pending.result
        if (action === 'mtu-query') run.mtuQueryTotal += 1
        settle(sequence, 'succeeded')
        if (!current(run, observation)) return
        publish(run, { ...applied(receipt), [field]: 'done', error: undefined } as Partial<ScanView>)
      } catch (cause) {
        if (action === 'mtu-query') run.mtuQueryTotal += 1
        const detail = operationFailureText(cause)
        settle(sequence, 'failed', detail)
        if (!current(run, observation)) return
        const failure = cause instanceof BlengOperationError ? cause.failure : undefined
        publish(run, terminal(detail, failure))
      }
    } finally {
      run.linkFactPending = false
      if (current(run, observation)) publish(run)
    }
  }
  const queryMtu = (): Promise<void> => linkFact(
    'mtu-query',
    'mtuPhase',
    connection => connection.beginQueryMtu(),
    receipt => {
      const info = (receipt as { info?: BlengMtuInfo }).info
      const withResponse = info?.maximumWriteWithResponse
      const withoutResponse = info?.maximumWriteWithoutResponse
      // The negotiated MTU is absent on CoreBluetooth, so `mtuValue` carries what both
      // platforms do report: the two write limits. `none` is a platform that reports neither.
      if (withResponse === undefined && withoutResponse === undefined) return {}
      return {
        mtuValue: `${withResponse ?? 'none'}/${withoutResponse ?? 'none'}`,
      }
    },
  )
  const requestMtu = (): Promise<void> => linkFact(
    'mtu-request',
    'mtuRequestPhase',
    connection => connection.beginRequestMtu(EXPECTED_MTU),
    () => ({}),
  )
  const requestHighPriority = (): Promise<void> => linkFact(
    'priority',
    'priorityPhase',
    connection => connection.beginSetConnectionPriority('high'),
    () => ({}),
  )
  const refreshGattCache = (): Promise<void> => linkFact(
    'refresh',
    'refreshPhase',
    connection => connection.beginGattCacheRefresh(),
    () => ({}),
  )
  /**
   * Read the platform's own `connected` inventory and check it against the live link.
   *
   * Two separate facts are published: how many entries came back, and whether the peer this
   * run is actually linked to appears among them. A list that merely exists proves the command
   * was accepted; only the peer match proves the inventory describes the link the App holds.
   * The key is owner-scoped and documented as comparable with `peripheral.key()`, so the App
   * never compares addresses or names.
   */
  /**
   * Read one platform inventory and publish what it answered.
   *
   * `connected` is the observation main line's question: does the list contain the peer this
   * run holds. `bonded` and `companion` are capability probes — a platform may legitimately
   * have no such inventory, and that refusal is published as `unsupported`, never as a failure.
   * The never-compared facts are stated separately: how many entries came back, whether this
   * run's peer was among them, and which inventory was asked for.
   */
  const queryDevices = async (kind: DeviceKind = 'connected'): Promise<void> => {
    const run = runRef.current
    const central = centralRef.current
    // A `connected` inventory is only meaningful next to a link; the other kinds are facts
    // about the adapter, so they need the owner but not a connection.
    const peripheral = run?.peripheral
    if (!central || !validTimeout || !controlsEnabled) return
    if (run?.deviceQueryPending || inventoryPendingFor(central)) return
    if (kind === 'connected' && (!run || !peripheral || view.link !== 'connected')) return
    // The live run, when there is one, is this request's fence and its target: `publish` already
    // refuses to update a run whose observation retired. Without a run the fence is the owner
    // record itself, which is what a `bonded`/`companion` probe is a fact about.
    const scope = run !== undefined && current(run) ? run : undefined
    const scopeObservation = scope?.observation
    const probe = { central, observation: {}, pending: true }
    const release = (): void => {
      if (scope === undefined) probe.pending = false
      else scope.deviceQueryPending = false
    }
    const publishQuery = (patch: Partial<ScanView>): void => {
      if (scope !== undefined) {
        if (!current(scope, scopeObservation)) return
        publish(scope, patch)
        return
      }
      // Publishing without a run is legal only for the owner that was actually asked, and only
      // while its record is still the live one.
      if (centralRef.current !== central || inventoryRef.current !== probe) return
      setView(previous => ({ ...previous, ...patch }))
    }
    if (scope === undefined) inventoryRef.current = probe
    else scope.deviceQueryPending = true
    const submission = record('devices-query')
    publishQuery({
      deviceQueryPhase: 'pending',
      deviceKind: kind,
      deviceCount: undefined,
      devicePeer: undefined,
      // A new inventory retires the keys and the answer the previous one produced: an adopted
      // key belongs to that list, and keeping it on screen would let a stale claim outlive it.
      deviceKeys: undefined,
      devicePlatforms: undefined,
      adoptPhase: 'none',
      platformAdoptPhase: 'none',
      platformAdoptMatches: undefined,
      error: undefined,
    })
    const terminal = (detail: string, failure?: BlengFailureInfo): Partial<ScanView> => ({
      deviceQueryPhase: isNotSupported(failure) ? 'unsupported' : 'failed',
      error: detail,
    })
    let pending: PendingOperation<BlengDeviceQueryOutcome>
    try {
      // The declared service filter is the inventory request itself: Apple requires at least
      // one UUID, and Android reads its own system inventory. An unusable filter is still sent
      // as an empty list rather than a guess the operator never declared.
      pending = pendingOperation(
        central.beginDeviceQuery(kind, filter.error === undefined ? filter.uuids : []),
        timeout,
      )
      settle(submission, 'succeeded')
    } catch (cause) {
      const detail = operationFailureText(cause)
      settle(submission, 'failed', detail)
      const failure = cause instanceof BlengOperationError ? cause.failure : undefined
      release()
      publishQuery(terminal(detail, failure))
      return
    }
    const sequence = record('devices-query-wait')
    try {
      const receipt = await pending.result
      settle(sequence, 'succeeded')
      // Only the `connected` inventory has a peer to compare against; `bonded` and
      // `companion` are adapter facts and publish no peer match at all (`none`).
      const key = peripheral?.key()
      release()
      publishQuery({
        deviceQueryPhase: 'done',
        deviceCount: receipt.devices.length,
        deviceKeys: receipt.devices.map(device => device.key),
        // The platform identity is the no-scan re-address path; keep it beside the key so the
        // platform adopt names the same peer this list just described.
        devicePlatforms: receipt.devices.reduce<Record<string, string>>((byKey, device) => {
          if (device.platformId !== undefined) byKey[device.key] = device.platformId
          return byKey
        }, {}),
        devicePeer: key === undefined
          ? undefined
          : receipt.devices.some(device => device.key === key),
      })
    } catch (cause) {
      const detail = operationFailureText(cause)
      settle(sequence, 'failed', detail)
      const failure = cause instanceof BlengOperationError ? cause.failure : undefined
      release()
      publishQuery(terminal(detail, failure))
    }
  }
  /**
   * Adopt one key from the last completed inventory as a peripheral capability.
   *
   * Nothing is connected and no scan is touched: the adopted capability submits its own
   * `connect`, which is what makes this a different claim from "the inventory contains the
   * peer". The linked peer's own key is preferred when the inventory reported it, so the
   * capability and the live link describe the same device; otherwise the first entry is adopted.
   *
   * The bridge answers synchronously (`{ peripheral }` or `{ failure }`), so there is no wait to
   * poll: the App records the one action and publishes the answer it got, including a platform
   * refusal, which is reported as `unsupported` rather than as a failure.
   */
  const adoptPeripheral = (): void => {
    const central = centralRef.current
    if (!central || !validTimeout || !controlsEnabled) return
    if (adoptPendingFor(central)) return
    const entries = view.deviceKeys ?? []
    if (entries.length === 0) return
    const peer = runRef.current?.peripheral?.key()
    const key = peer !== undefined && entries.includes(peer) ? peer : entries[0]
    const request = { central, observation: {}, pending: true }
    adoptRef.current = request
    const publishAdopt = (patch: Partial<ScanView>): void => {
      // Publishing is legal only for the owner that was asked, and only while its record is
      // still the live one.
      if (centralRef.current !== central || adoptRef.current !== request) return
      setView(previous => ({ ...previous, ...patch }))
    }
    const submission = record('adopt')
    publishAdopt({ adoptPhase: 'pending', error: undefined })
    try {
      const result = central.adoptPeripheral(key)
      if ('failure' in result) {
        const detail = scanFailureText(result.failure)
        settle(submission, 'failed', detail)
        request.pending = false
        publishAdopt({
          adoptPhase: isNotSupported(result.failure) ? 'unsupported' : 'failed',
          error: detail,
        })
        return
      }
      if (result.peripheral.key() !== key) {
        const detail = `adoptPeripheral returned key ${result.peripheral.key()} for requested ${key}`
        settle(submission, 'failed', detail)
        request.pending = false
        publishAdopt({ adoptPhase: 'failed', error: detail })
        return
      }
      if (runRef.current && centralRef.current === central) {
        runRef.current.peripheral = result.peripheral
      }
      settle(submission, 'succeeded')
      request.pending = false
      publishAdopt({ adoptPhase: 'done', error: undefined })
    } catch (cause) {
      const detail = message(cause)
      settle(submission, 'failed', detail)
      request.pending = false
      publishAdopt({ adoptPhase: 'failed', error: detail })
    }
  }
  /**
   * Re-address the linked peer by its platform identity, without scanning.
   *
   * The identity comes from the `connected` inventory this run just read, so the resolved
   * capability describes the same peer the link already holds. This is a backend operation
   * (unlike `adoptPeripheral`): it asks the platform whether it knows the identity, so it has a
   * wait, and its answer is `done`, a typed failure, or `unsupported` for a backend that cannot
   * resolve identities at all. Nothing is connected, and the live link must survive it.
   */
  const adoptPlatform = async (): Promise<void> => {
    const run = runRef.current
    const central = centralRef.current
    if (!central || !validTimeout || !controlsEnabled) return
    if (!run || run.platformAdoptPending) return
    const platforms = view.devicePlatforms
    if (platforms === undefined) return
    const peerKey = run.peripheral?.key()
    const platformId = (peerKey !== undefined ? platforms[peerKey] : undefined)
      ?? Object.values(platforms)[0]
    if (platformId === undefined) return
    run.platformAdoptPending = true
    const observation = run.observation
    // Drop the previous scan handle before resolving so a subsequent reconnect can only use
    // the handle returned by `adoptPlatform` (never silently fall back to the scan handle).
    run.peripheral = undefined
    const submission = record('adopt-platform')
    publish(run, {
      platformAdoptPhase: 'pending',
      platformAdoptMatches: undefined,
      error: undefined,
    })
    try {
      let pending: PendingOperation<BlengPlatformAdoptOutcome>
      try {
        const accepted = central.adoptPlatform(platformId)
        if ('failure' in accepted) {
          const detail = scanFailureText(accepted.failure)
          settle(submission, 'failed', detail)
          if (!current(run, observation)) return
          publish(run, {
            platformAdoptPhase: isNotSupported(accepted.failure) ? 'unsupported' : 'failed',
            error: detail,
          })
          return
        }
        pending = pendingOperation(accepted, timeout)
        settle(submission, 'succeeded')
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(submission, 'failed', detail)
        if (!current(run, observation)) return
        publish(run, { platformAdoptPhase: 'failed', error: detail })
        return
      }
      const sequence = record('adopt-platform-wait')
      try {
        const { peripheral } = await pending.result
        settle(sequence, 'succeeded')
        if (!current(run, observation)) return
        run.peripheral = peripheral
        publish(run, {
          platformAdoptPhase: 'done',
          platformAdoptMatches: peerKey === undefined
            ? undefined
            : peripheral.key() === peerKey,
          error: undefined,
        })
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(sequence, 'failed', detail)
        if (!current(run, observation)) return
        const failure = cause instanceof BlengOperationError ? cause.failure : undefined
        publish(run, {
          platformAdoptPhase: failure !== undefined && isNotSupported(failure)
            ? 'unsupported'
            : 'failed',
          error: detail,
        })
      }
    } finally {
      run.platformAdoptPending = false
      if (current(run, observation)) publish(run)
    }
  }
  /**
   * The CCCD of the resolved characteristic, or undefined when it has none.
   *
   * The CCCD is addressed by its Bluetooth SIG UUID rather than by a caller-declared one:
   * it is the one descriptor whose value the App itself is responsible for, and the only one
   * a subscription claim can be checked against.
   */
  const [descriptorTarget, setDescriptorTarget] = useState(CCCD_UUID)
  const descriptorCapability = () => {
    const entry = resolveGattTarget(runRef.current?.gatt, gattTarget).entry
    const target = (descriptorTarget.trim() || CCCD_UUID).toLowerCase()
    return entry?.descriptorCapabilities.find(descriptor => {
      const candidate = descriptor.uuid().toLowerCase()
      return candidate === target || candidate.startsWith(target)
    })
  }
  const isCccdTarget = (): boolean => {
    const target = (descriptorTarget.trim() || CCCD_UUID).toLowerCase()
    return target === CCCD_UUID || target === '2902' || target.startsWith('00002902')
  }
  const descriptorWriteBytes = (writeText?: string): Uint8Array | undefined => {
    if (!isCccdTarget() && writeText !== undefined && writeText.length > 0) {
      return new TextEncoder().encode(writeText)
    }
    const value = view.descriptorValue
    if (value === undefined) return undefined
    return new Uint8Array(value.match(/.{2}/g)?.map(pair => Number.parseInt(pair, 16)) ?? [])
  }
  /**
   * Read the selected descriptor value (defaults to CCCD `0x2902`, or any target UUID such as
   * Characteristic User Description `0x2901`).
   */
  const readDescriptor = async (): Promise<void> => {
    const run = linkable()
    const descriptor = descriptorCapability()
    if (!run || !validTimeout || run.descriptorPending) return
    run.descriptorPending = true
    const observation = run.observation
    if (descriptor === undefined) {
      // A characteristic without the requested descriptor cannot be read; report absent honestly.
      run.descriptorPending = false
      publish(run, { descriptorPhase: 'absent', descriptorValue: undefined, error: undefined })
      return
    }
    const submission = record('descriptor-read')
    publish(run, { error: undefined })
    try {
      let pending: PendingOperation<{ value?: ArrayBuffer }>
      try {
        pending = pendingOperation(descriptor.beginRead(), timeout)
        settle(submission, 'succeeded')
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(submission, 'failed', detail)
        if (!current(run, observation)) return
        publish(run, { descriptorPhase: 'failed', error: detail })
        return
      }
      const sequence = record('descriptor-read-wait')
      try {
        const receipt = await pending.result
        run.descriptorReadTotal += 1
        settle(sequence, 'succeeded')
        if (!current(run, observation)) return
        const bytes = receipt.value
        if (bytes === undefined) {
          publish(run, { descriptorPhase: 'failed', error: 'native bridge returned no descriptor value' })
          return
        }
        publish(run, {
          descriptorPhase: 'done',
          descriptorValue: Array.from(new Uint8Array(bytes), byte => byte.toString(16).padStart(2, '0')).join(''),
          error: undefined,
        })
      } catch (cause) {
        run.descriptorReadTotal += 1
        const detail = operationFailureText(cause)
        settle(sequence, 'failed', detail)
        if (!current(run, observation)) return
        publish(run, { descriptorPhase: 'failed', error: detail })
      }
    } finally {
      run.descriptorPending = false
      if (current(run, observation)) publish(run)
    }
  }
  /**
   * Write the selected descriptor: echoes the last read bytes for CCCD (`0x2902`), or writes
   * the declared hex payload for non-CCCD descriptors such as `0x2901`.
   */
  const writeDescriptor = async (writeHex?: string): Promise<void> => {
    const run = linkable()
    const descriptor = descriptorCapability()
    const bytes = descriptorWriteBytes(writeHex)
    if (!run || !validTimeout || run.descriptorPending) return
    if (descriptor === undefined || bytes === undefined) return
    run.descriptorPending = true
    const observation = run.observation
    const submission = record('descriptor-write')
    // Same vocabulary as every other platform-refusable command: the platform's own
    // `not_supported` is an answer, and a bare failure stays a failure.
    const terminal = (detail: string, failure?: BlengFailureInfo): Partial<ScanView> => ({
      descriptorWritePhase: isNotSupported(failure) ? 'unsupported' : 'failed',
      error: detail,
    })
    publish(run, { error: undefined })
    try {
      let pending: PendingOperation<BlengReceipt>
      try {
        pending = pendingOperation(descriptor.beginWrite(bytes.buffer as ArrayBuffer), timeout)
        settle(submission, 'succeeded')
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(submission, 'failed', detail)
        if (!current(run, observation)) return
        const failure = cause instanceof BlengOperationError ? cause.failure : undefined
        publish(run, terminal(detail, failure))
        return
      }
      const sequence = record('descriptor-write-wait')
      try {
        await pending.result
        settle(sequence, 'succeeded')
        if (!current(run, observation)) return
        publish(run, { descriptorWritePhase: 'done', error: undefined })
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(sequence, 'failed', detail)
        if (!current(run, observation)) return
        const failure = cause instanceof BlengOperationError ? cause.failure : undefined
        publish(run, terminal(detail, failure))
      }
    } finally {
      run.descriptorPending = false
      if (current(run, observation)) publish(run)
    }
  }
  const createBond = async (): Promise<void> => {
    const run = linkable()
    const connection = run?.connection
    if (!run || !linked() || !connection || !validTimeout || run.bondPending) return
    run.bondPending = true
    const observation = run.observation
    const submission = record('create-bond')
    const terminal = (detail: string, failure?: BlengFailureInfo): Partial<ScanView> => ({
      bondPhase: isNotSupported(failure) ? 'unsupported' : 'failed',
      error: detail,
    })
    publish(run, { bondPhase: 'creating', error: undefined })
    try {
      let pending: PendingOperation<BlengBondOutcome>
      try {
        pending = pendingOperation(connection.beginBond(), timeout)
        settle(submission, 'succeeded')
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(submission, 'failed', detail)
        if (!current(run, observation)) return
        const failure = cause instanceof BlengOperationError ? cause.failure : undefined
        publish(run, terminal(detail, failure))
        return
      }
      const sequence = record('create-bond-wait')
      try {
        await pending.result
        settle(sequence, 'succeeded')
        if (!current(run, observation)) return
        publish(run, { bondPhase: 'bonded', error: undefined })
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(sequence, 'failed', detail)
        if (!current(run, observation)) return
        const failure = cause instanceof BlengOperationError ? cause.failure : undefined
        publish(run, terminal(detail, failure))
      }
    } finally {
      run.bondPending = false
      if (current(run, observation)) publish(run)
    }
  }
  const removeBond = async (): Promise<void> => {
    const run = linkable()
    const connection = run?.connection
    if (!run || !linked() || !connection || !validTimeout || run.bondPending) return
    run.bondPending = true
    const observation = run.observation
    const submission = record('remove-bond')
    const terminal = (detail: string, failure?: BlengFailureInfo): Partial<ScanView> => ({
      bondPhase: isNotSupported(failure) ? 'unsupported' : 'failed',
      error: detail,
    })
    publish(run, { bondPhase: 'removing', error: undefined })
    try {
      let pending: PendingOperation<BlengBondOutcome>
      try {
        pending = pendingOperation(connection.beginRemoveBond(), timeout)
        settle(submission, 'succeeded')
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(submission, 'failed', detail)
        if (!current(run, observation)) return
        const failure = cause instanceof BlengOperationError ? cause.failure : undefined
        publish(run, terminal(detail, failure))
        return
      }
      const sequence = record('remove-bond-wait')
      try {
        await pending.result
        settle(sequence, 'succeeded')
        if (!current(run, observation)) return
        publish(run, { bondPhase: 'removed', error: undefined })
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(sequence, 'failed', detail)
        if (!current(run, observation)) return
        const failure = cause instanceof BlengOperationError ? cause.failure : undefined
        publish(run, terminal(detail, failure))
      }
    } finally {
      run.bondPending = false
      if (current(run, observation)) publish(run)
    }
  }
  /** A subscription is a stream: it stays readable after the run's scan is stopped. */
  const subscribable = (): ScanRun | undefined => {
    const run = runRef.current
    if (!controlsEnabled || !run || !current(run) || !run.gatt) return undefined
    return run
  }
  const enableNotifications = async (target: string): Promise<void> => {
    const run = subscribable()
    const entry = resolveGattTarget(run?.gatt, target).entry
    if (!run || !entry || run.notifyPending || !validTimeout) return
    if (!entry.properties.notifiable && !entry.properties.indicatable) return
    // Ask for exactly what the characteristic advertises, so the platform never has to guess.
    const mode: BlengNotificationModeRequest = entry.properties.notifiable
      ? 'requireNotification'
      : 'requireIndication'
    run.notifyPending = true
    const observation = run.observation
    const submission = record('notify-enable')
    publish(run, { notifyPhase: 'enabling', notifyError: undefined })
    try {
      try {
        const result = entry.capability.beginSubscription(mode)
        if ('failure' in result) {
          const detail = scanFailureText(result.failure)
          settle(submission, 'failed', detail)
          if (!current(run, observation)) return
          publish(run, { notifyPhase: 'failed', notifyError: detail })
          return
        }
        run.notifications = result.notifications
        run.notifyTerminal = false
        run.unverifiedNotification = false
        settle(submission, 'succeeded')
      } catch (cause) {
        const detail = message(cause)
        settle(submission, 'failed', detail)
        if (!current(run, observation)) return
        publish(run, { notifyPhase: 'failed', notifyError: detail })
        return
      }
      const notifications = run.notifications
      // A lane was admitted but the subscription was never enabled. Observation ends here
      // explicitly instead of waiting for owner retirement: nothing was enabled, so there is
      // nothing to disable, and a retry must be judged by the peer's own answer rather than by
      // this attempt's leftover bookkeeping. `detach` ends observation only and claims no disable.
      // (The engine admits several subscription lanes side by side, so this is hygiene, not a
      // requirement for the retry to be accepted.)
      const abandonLane = (): void => {
        try {
          notifications.detach()
          run.notifications = undefined
        } catch {
          // A detach failure cannot turn a refused enable into a subscription, and it must
          // not overwrite the peer's refusal as this wait's detail: the lane then ends with
          // the owner, which is where an observation-only lane ends anyway.
        }
      }
      const sequence = record('notify-enable-wait')
      try {
        const receipt = await notifications.waitUntilEnabled(timeout)
        const failure = 'failure' in receipt ? receipt.failure : undefined
        const detail = failure && scanFailureText(failure)
        settle(sequence, detail === undefined ? 'succeeded' : 'failed', detail)
        if (!current(run, observation)) return
        if (detail !== undefined) {
          publish(run, { notifyPhase: 'failed', notifyError: detail })
          abandonLane()
        } else {
          publish(run, {
            notifyPhase: 'subscribed',
            // An unreported mode stays absent rather than being guessed from the request.
            notifyMode: 'mode' in receipt ? receipt.mode : undefined,
            notifyError: undefined,
          })
        }
      } catch (cause) {
        const detail = message(cause)
        settle(sequence, 'failed', detail)
        if (!current(run, observation)) return
        publish(run, { notifyPhase: 'failed', notifyError: detail })
        abandonLane()
      }
    } finally {
      run.notifyPending = false
      if (current(run, observation)) publish(run)
    }
  }
  const pullNotification = async (): Promise<void> => {
    const run = linkable()
    const notifications = run?.notifications
    if (!run || !notifications || run.notifyPending || run.notifyTerminal || !validTimeout) return
    run.notifyPending = true
    const observation = run.observation
    const sequence = record('notify-pull')
    try {
      const result = await notifications.nextEvent(timeout)
      if ('failure' in result) {
        const detail = scanFailureText(result.failure)
        settle(sequence, 'failed', detail)
        if (!current(run, observation)) return
        // An observation timeout is not a dead subscription, so it must not end the phase.
        publish(run, { notifyError: detail })
      } else if ('ended' in result) {
        settle(sequence, 'succeeded', `ended: ${result.ended.reason}`)
        if (!current(run, observation)) return
        run.notifyTerminal = true
        publish(run, { notifyPhase: 'ended', notifyError: undefined })
      } else {
        settle(sequence, 'succeeded')
        if (!current(run, observation)) return
        const sample = binary(result.value)
        setView(previous => ({
          ...previous,
          notifyTotal: previous.notifyTotal + 1,
          notifySamples: [...previous.notifySamples, sample].slice(-8),
        }))
        // A delivered value is proof that the subscription is live: it resolves the
        // uncertainty a refused disable left, and it retires that refusal's detail.
        if (run.unverifiedNotification) {
          run.unverifiedNotification = false
          publish(run, { notifyPhase: 'subscribed', notifyError: undefined })
        }
      }
    } catch (cause) {
      const detail = message(cause)
      settle(sequence, 'failed', detail)
      if (!current(run, observation)) return
      publish(run, { notifyError: detail })
    } finally {
      run.notifyPending = false
      if (current(run, observation)) publish(run)
    }
  }
  const disableNotifications = async (): Promise<void> => {
    const run = linkable()
    const notifications = run?.notifications
    if (!run || !notifications || run.notifyPending || !validTimeout) return
    run.notifyPending = true
    const observation = run.observation
    const submission = record('notify-disable')
    try {
      let pending: PendingOperation<unknown>
      try {
        pending = pendingOperation(notifications.beginDisable(), timeout)
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(submission, 'failed', detail)
        if (!current(run, observation)) return
        publish(run, { notifyError: detail })
        return
      }
      settle(submission, 'succeeded')
      const sequence = record('notify-disable-wait')
      try {
        await pending.result
        settle(sequence, 'succeeded')
        if (!current(run, observation)) return
        // Disable is a receipt *and* the stream's terminal: once the peer acknowledged the
        // CCCD write there is no further value to wait for, so this publishes `ended` here
        // instead of leaving the phase `subscribed` until some later pull happens to observe
        // it. A second pull is then never required — and never offered, because the lane is
        // closed on both sides.
        run.notifyTerminal = true
        run.unverifiedNotification = false
        publish(run, { notifyPhase: 'ended', notifyError: undefined })
      } catch (cause) {
        const detail = operationFailureText(cause)
        settle(sequence, 'failed', detail)
        if (!current(run, observation)) return
        run.unverifiedNotification = true
        publish(run, { notifyPhase: 'unverified', notifyError: detail })
      }
    } finally {
      run.notifyPending = false
      if (current(run, observation)) publish(run)
    }
  }
  // The characteristic the action strip acts on, declared by UUID. The App resolves it
  // against its own bounded projection; nothing outside the App needs to know a row key.
  const [gattTarget, setGattTarget] = useState('')
  const resolution = resolveGattTarget(runRef.current?.gatt, gattTarget)
  const resolved = resolution.entry
  return { view, timeoutText, setTimeoutText, validTimeout, canStart,
    filterText, setFilterText, filterError: filter.error,
    filterSummary: filter.uuids.length === 0
      ? 'Filter: none (unfiltered scan)'
      : `Filter: ${filter.uuids.join(', ')}`,
    gattTarget, setGattTarget,
    descriptorTarget, setDescriptorTarget,
    gattTargetStatus: resolution.status,
    gattTargetMatches: resolution.matches,
    gattTargetProperties: resolved === undefined ? 'none' : gattPropertyFlags(resolved),
    canPull: active && validTimeout && !runRef.current?.pullPending,
    canStop: active && validTimeout && !runRef.current?.stopPending,
    canCancelStart: active && !runRef.current?.cancelStartPending,
    canCancelStop: active && !!runRef.current?.stop && !runRef.current.cancelStopPending,
    canConnect: !!linkable() && validTimeout && !!runRef.current?.peripheral
      && !runRef.current.connectPending && view.link !== 'connected',
    canCancelConnect: !!linkable() && view.link === 'connecting'
      && !!runRef.current?.connectHandle && !runRef.current.cancelConnectPending,
    canDisconnect: !!linkable() && validTimeout && !!runRef.current?.connection
      && !runRef.current.disconnectPending && view.link === 'connected',
    // Everything that needs a live link is gated on the link the App itself reports. A
    // projection that says `disconnected` (or `connecting`) must not keep offering
    // commands that can only fail — including after a peer-initiated end, where the App
    // learns about it from the failing I/O and then from its own disconnect.
    canDiscoverGatt: linked() && validTimeout && !runRef.current?.gattPending,
    canReadGatt: linked() && validTimeout && !!resolved?.properties.readable
      && !runRef.current?.gattPending,
    // Read from the live queue, not a copy: the view is a render snapshot, and the
    // queue is the fact the cancel control and its projection both describe.
    gattReads: runRef.current?.reads.length ?? 0,
    gattReadTotal: runRef.current?.readTotal ?? 0,
    mtuQueryTotal: runRef.current?.mtuQueryTotal ?? 0,
    canCancelGattRead: !!linkable() && view.gattRead === 'waiting'
      && !runRef.current?.cancelReadPending,
    canWriteGatt: linked() && validTimeout
      && !!(resolved?.properties.writableWithResponse
        || resolved?.properties.writableWithoutResponse)
      && !runRef.current?.gattPending,
    canWriteNoResponse: linked() && validTimeout
      && !!resolved?.properties.writableWithoutResponse
      && !runRef.current?.gattPending,
    canReadRssi: linked() && validTimeout && !runRef.current?.gattPending,
    // One link fact at a time, and only over a live link: these four answer about the link
    // itself, so they share one gate rather than four near-identical ones.
    canLinkFact: linked() && validTimeout && !runRef.current?.linkFactPending,
    canReadDescriptor: linked() && validTimeout && !!resolved && !runRef.current?.descriptorPending,
    canWriteDescriptor: linked() && validTimeout && !!resolved && !runRef.current?.descriptorPending
      && (!isCccdTarget() || view.descriptorValue !== undefined),
    descriptorReadTotal: runRef.current?.descriptorReadTotal ?? 0,
    canQueryDevices: linked() && validTimeout && !runRef.current?.deviceQueryPending,
    // Adopting re-addresses a key an inventory already reported, so it needs the owner and a
    // completed list — not a link: the documented case is adopting before connecting.
    canAdopt: controlsEnabled && validTimeout && (view.deviceKeys?.length ?? 0) > 0
      && !adoptPendingFor(centralRef.current),
    // The platform-identity path needs a completed inventory that carried a platform id, and a
    // live run to publish into; it does not need a link (resolving an identity connects nothing).
    canAdoptPlatform: controlsEnabled && validTimeout
      && Object.keys(view.devicePlatforms ?? {}).length > 0
      && !runRef.current?.platformAdoptPending,
    // Inventory probes other than `connected` are adapter facts: they need the owner, not a link.
    canQueryInventory: controlsEnabled && validTimeout
      && !inventoryPendingFor(centralRef.current) && !runRef.current?.deviceQueryPending,
    // The standing request is offered only while there is no link: asking for "connect when
    // it appears" on a live link would make the scene unable to tell the two paths apart.
    canAutoConnect: !!linkable() && validTimeout && view.link !== 'connected'
      && !runRef.current?.autoPending,
    canCreateBond: linked() && validTimeout && !runRef.current?.bondPending,
    canRemoveBond: linked() && validTimeout && !runRef.current?.bondPending,
    canEnableNotifications: linked() && validTimeout
      && !!(resolved?.properties.notifiable || resolved?.properties.indicatable)
      && !runRef.current?.notifyPending,
    canPullNotification: linked() && validTimeout && !!runRef.current?.notifications
      && !runRef.current.notifyPending && !runRef.current.notifyTerminal,
    canDisableNotifications: !!subscribable() && validTimeout && !runRef.current?.notifyPending
      && !!runRef.current?.notifications,
    gattCharacteristicText,
    stopTitle: !runRef.current?.stop ? 'Stop scan'
      : runRef.current.stopWaitConsumed && !runRef.current.stopPending ? 'Submit another stop' : 'Observe original stop',
    start, pull, stop, cancel, connect, cancelConnect, disconnect, discover, read, write,
    writeNoResponse, readRssi,
    cancelRead,
    queryMtu, requestMtu, requestHighPriority, refreshGattCache,
    queryDevices, adoptPeripheral, adoptPlatform, autoConnect,
    createBond, removeBond,
    readDescriptor, writeDescriptor,
    enableNotifications, pullNotification, disableNotifications,
    reset, ownerClosing, ownerClosed }
}
