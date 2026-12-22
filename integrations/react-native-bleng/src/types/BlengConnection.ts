import type { BlengEnd } from './BlengEnd'
import type {
  BlengGattSession,
  BlengMtuInfo,
  BlengPhyInfo,
  BlengPhyPreference,
} from './BlengGatt'
import type { BlengOperation } from './BlengOperation'

/**
 * Owner-scoped connection capability created by Rust.
 *
 * It carries no address, handle or owner identity. Native code can only address a connection
 * through the object Rust returned for the engine that produced it.
 */
export interface BlengConnection {
  /**
   * Whether this connection's own lane currently sees the link as up.
   *
   * A connect still awaiting platform confirmation reports `false`, and so does an ended lane. It
   * is the engine's observation, not a fresh platform probe of the peer.
   */
  readonly isConnected: boolean
  /**
   * The peer's self-reported advertisement name, when the peripheral capability carried one.
   *
   * This is the name observed in the advertisement that produced the peripheral, not a fresh
   * platform read and not a claim about the live link. It is `undefined` when the peer advertised
   * no name and for a capability adopted from an inventory key.
   */
  readonly localName: string | undefined
  /** Whether `other` refers to the same native owner-scoped connection generation. */
  sameConnection(other: BlengConnection): boolean
  beginDisconnect(): BlengOperation<void>
  /** One discovery per call; a later discovery yields a new session identity. */
  beginDiscoverGatt(): BlengOperation<BlengGattSession>
  /** Connected RSSI is a bounded request/response, not a subscription. */
  beginReadRssi(): BlengOperation<number>
  /** Requests an MTU where supported; the result reports what the platform actually did. */
  beginRequestMtu(mtu: number): BlengOperation<BlengMtuInfo>
  /** Queries current MTU/payload limits without requesting native negotiation. */
  beginQueryMtu(): BlengOperation<BlengMtuInfo>
  /** Queries the active TX/RX PHY without requesting native negotiation. */
  beginQueryPhy(): BlengOperation<BlengPhyInfo>
  /** Requests a preferred TX/RX PHY where supported; the result is the active platform PHY. */
  beginRequestPhy(preference: BlengPhyPreference): BlengOperation<BlengPhyInfo>
  /**
   * Requests a link scheduling preference where the platform supports it.
   *
   * Settlement only records that the platform accepted the request: no platform reports the
   * effective scheduling back, so this is not a measurement of the link mode.
   */
  beginSetConnectionPriority(priority: BlengConnectionPriority): BlengOperation<void>
  /**
   * Requests bonding (pairing) where the platform supports it.
   *
   * Success means the platform reported `bonded`; it is not a promise that the link is encrypted or
   * that a later reconnect happens without user interaction. Apple has no programmatic bonding API,
   * so it refuses with `bleng.dispatch_rejected.not_supported` instead of pretending.
   *
   * `pin` is only the platform's numeric PIN pairing input (Android); omit it to leave the system
   * pairing UI in charge. A passkey/consent prompt is never auto-answered, and the PIN is dropped as
   * soon as the platform consumes it.
   */
  beginBond(pin?: string): BlengBond
  /**
   * Requests bond removal where the platform supports it.
   *
   * Success means the platform reported `none`. Apple has no public API to remove a bond, so it
   * refuses with `bleng.dispatch_rejected.not_supported`.
   */
  beginRemoveBond(): BlengBond
  /**
   * Requests invalidation of the platform's cached GATT topology.
   *
   * Android refreshes through the platform cache control; on success this connection's earlier
   * GATT sessions are stale and must be rediscovered. Apple refuses with
   * `bleng.dispatch_rejected.not_supported`.
   */
  beginGattCacheRefresh(): BlengOperation<void>
  /**
   * Waits up to `timeoutMs` (default 10 000 ms) for the link's retained end (`requested`,
   * `unrequested`, or `ownerClosed`), or rejects with `BlengOperationError` on timeout/fault.
   *
   * At most one pull is pending. A timeout (`bleng.timeout`) is the caller's own bound, not a
   * statement about the link; the end stays readable afterwards and can be read more than once.
   */
  awaitEnd(timeoutMs?: number): Promise<BlengEnd>
}

/** What the caller asks the link to optimise for. The platform decides whether it applies it. */
export type BlengConnectionPriority = 'balanced' | 'high' | 'lowPower'

/** The platform-reported bond state. `bonding` is progress, not a terminal. */
export type BlengBondState = 'none' | 'bonding' | 'bonded'

/** One platform-reported bond state transition (`ended: true` on the terminal transition). */
export interface BlengBondStateProgress {
  kind: 'state'
  state: BlengBondState
  ended: boolean
}

/** Retained end of the bond progress lane after the operation has settled. */
export interface BlengBondEndedProgress {
  kind: 'ended'
}

/**
 * One step yielded by {@link BlengBond.nextState}.
 *
 * Branch on `kind`: `'state'` carries a platform-reported `BlengBondState` (with `ended: true` on
 * the final state transition); `'ended'` marks the retained end of the progress lane. Stop pulling
 * once `kind === 'ended'` or `ended === true`; the authoritative terminal state still comes from
 * `wait()`.
 */
export type BlengBondProgress = BlengBondStateProgress | BlengBondEndedProgress

/** One bounded bond (pairing) operation; `wait()` resolves with the terminal `BlengBondState`. */
export interface BlengBond extends BlengOperation<BlengBondState> {
  /**
   * Pulls the next platform-reported state (usually `bonding`), or rejects with
   * `BlengOperationError` on timeout/fault. This is observation only: the terminal state stays on
   * `wait()`, and a timeout is the caller's deadline, not a cancellation.
   */
  nextState(timeoutMs?: number): Promise<BlengBondProgress>
}
