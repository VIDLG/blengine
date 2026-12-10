/**
 * One failure projection for every BLEngine operation view.
 *
 * The domain is fixed by Rust and describes where in the operation path the failure was observed;
 * it is not a second BLE taxonomy. `code` is stable and is the only field safe for control flow.
 */
export type BlengFailureDomain =
  | 'input'
  | 'submission'
  | 'operation'
  | 'observation'
  | 'delivery'
  | 'lifecycle'

/** Diagnostic platform identifier reported inside {@link BlengPlatformDetails}. */
export type BlengPlatform =
  | 'apple'
  | 'android'
  | 'windows'
  | 'linux'
  | 'test'
  | 'unknown'
  | (string & {})

export interface BlengPlatformDetails {
  platform: BlengPlatform
  code?: string
  name?: string
  message?: string
  /** Numeric platform status when the platform reports one. */
  status?: number
  /** Bluetooth ATT error code when the failure came from an ATT response. */
  attCode?: number
}

/** Classified in Rust; `message` is for display and must never drive control flow. */
export interface BlengFailureInfo {
  domain: BlengFailureDomain
  code: string
  message: string
  platform?: BlengPlatformDetails
}

/**
 * The typed answer to one cancellation request.
 *
 * `requested` is the only value where a controller accepted the request (and the operation's own
 * terminal still follows). The other arms are answers, not failures: the operation was already
 * terminal, nothing of that kind was in flight, the capability cannot be cancelled, or the owner is
 * closing. A real fault rejects with `BlengOperationError` instead.
 */
export type BlengCancelOutcome =
  | 'requested'
  | 'alreadyTerminal'
  | 'notInFlight'
  | 'notCancellable'
  | 'ownerUnavailable'
