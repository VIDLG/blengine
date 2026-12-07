import type {
  BlengCentral,
  BlengCloseResult,
  BlengDeviceQueryKind,
  BlengDeviceQuerySubmission,
  BlengInitializeResult,
  BlengPeripheralAdoptSubmission,
  BlengPlatformAdoptSubmission,
} from '../specs/BlengCentral'
import type { BlengAdapterObservationSubmission } from '../specs/BlengAdapterObservation'
import type { BlengCompanionPresenceSubmission } from '../specs/BlengCompanionPresence'
import type { BlengScanOptions, BlengScanSubmission } from '../specs/BlengScan'
import type { BlengFailureInfo } from '../specs/BlengFailure'
import { BlengOperationError } from './pending'
import { createCentral as createUbrnCentral, StartupCleanupError, type FacadeCentral } from './facade/central'
import { initializeUbrnBindings } from './ubrn/bootstrap'

/**
 * The default owner: the ubrn facade over the Rust image.
 *
 * The ubrn owner assembles asynchronously, so [`createBlengCentral`] only builds the wrapper;
 * `initialize()` is the call that assembles the native session.
 */
export function createBlengCentral(): BlengCentral {
  return new UbrnCentral()
}

/**
 * Public central over the ubrn facade.
 *
 * Every submission before a successful `initialize()` answers the failure arm instead of throwing,
 * matching the native central's "not started" classification. After `close()`, admission stays
 * closed and submissions keep answering that same failure.
 */
class UbrnCentral implements BlengCentral {
  private owner: FacadeCentral | undefined
  private starting: Promise<FacadeCentral> | undefined
  private closed = false
  private closing: Promise<BlengCloseResult> | undefined
  private startupCleanup: (() => Promise<BlengCloseResult>) | undefined
  private failure: BlengFailureInfo | undefined

  readonly name = 'BlengCentral'

  toString(): string {
    return 'BlengCentral'
  }

  equals(other: unknown): boolean {
    return other === this
  }

  dispose(): void {
    // Synchronous release of the JS capability. Native retirement belongs to the engine's
    // teardown signal; this only lets the capability be dropped.
    void this.close()
  }

  initialize(): Promise<BlengInitializeResult> {
    if (this.closed) {
      return Promise.resolve({ failure: this.closedFailure() })
    }
    if (this.owner !== undefined) {
      return this.owner.initialize()
    }
    if (this.starting === undefined) {
      this.starting = this.assemble().then(
        (owner) => {
          this.owner = owner
          this.starting = undefined
          return owner
        },
        (error: unknown) => {
          this.starting = undefined
          if (error instanceof StartupCleanupError) {
            this.closed = true
            this.startupCleanup = error.close
          }
          const failure = failureFrom(error)
          this.failure = failure
          throw new BlengOperationError(failure)
        },
      )
    }
    return this.starting.then(
      (owner) => this.closed ? { failure: this.closedFailure() } : owner.initialize(),
      (error: unknown) => ({ failure: failureFrom(error) }),
    )
  }

  private async assemble(): Promise<FacadeCentral> {
    // The generated modules are JSI globals, not TurboModules: install them into this engine
    // before the first native call. Idempotent per engine.
    initializeUbrnBindings()
    return createUbrnCentral()
  }

  beginScan(options: BlengScanOptions = {}): BlengScanSubmission {
    const owner = this.requireOwner()
    if (owner === undefined) {
      return this.unavailable()
    }
    try {
      // The facade returns the started lane and throws on refusal; the public shape is a union.
      return { scan: owner.beginScan(options) }
    } catch (error) {
      return { failure: failureFrom(error) }
    }
  }

  beginAdapterObservation(): BlengAdapterObservationSubmission {
    const owner = this.requireOwner()
    if (owner === undefined) {
      return this.unavailable()
    }
    return owner.beginAdapterObservation()
  }

  beginCompanionPresence(): BlengCompanionPresenceSubmission {
    const owner = this.requireOwner()
    if (owner === undefined) {
      return this.unavailable()
    }
    return owner.beginCompanionPresence()
  }

  beginDeviceQuery(
    kind: BlengDeviceQueryKind,
    serviceUuids: string[],
  ): BlengDeviceQuerySubmission {
    const owner = this.requireOwner()
    if (owner === undefined) {
      return this.unavailable()
    }
    return owner.beginDeviceQuery(kind, serviceUuids)
  }

  adoptPeripheral(key: string): BlengPeripheralAdoptSubmission {
    const owner = this.requireOwner()
    if (owner === undefined) {
      return this.unavailable()
    }
    return owner.adoptPeripheral(key)
  }

  adoptPlatform(platformId: string): BlengPlatformAdoptSubmission {
    const owner = this.requireOwner()
    if (owner === undefined) {
      return this.unavailable()
    }
    return owner.adoptPlatform(platformId)
  }

  close(): Promise<BlengCloseResult> {
    this.closed = true
    if (this.closing === undefined) {
      this.closing = this.closeOwner().then((receipt) => {
        if (receipt.closed) {
          this.owner = undefined
          this.startupCleanup = undefined
        } else {
          this.closing = undefined
        }
        return receipt
      })
    }
    return this.closing
  }

  private async closeOwner(): Promise<BlengCloseResult> {
    if (this.starting !== undefined) {
      try {
        await this.starting
      } catch {
        // initialize() reports the start failure. close() answers for the allocated owner's cleanup.
      }
    }
    return this.owner?.close() ?? this.startupCleanup?.() ?? { closed: true }
  }

  private requireOwner(): FacadeCentral | undefined {
    if (this.closed) {
      return undefined
    }
    return this.owner
  }

  private unavailable(): { failure: BlengFailureInfo } {
    return this.closed ? { failure: this.closedFailure() } : { failure: this.startingFailure() }
  }

  private closedFailure(): BlengFailureInfo {
    return {
      domain: 'lifecycle',
      code: 'owner_closed',
      message: 'The BLEng owner is closed; assemble a new session to use the radio again.',
    }
  }

  private startingFailure(): BlengFailureInfo {
    return (
      this.failure ?? {
        domain: 'lifecycle',
        code: 'owner_uninitialized',
        message: 'The BLEng owner has not been started; await initialize() first.',
      }
    )
  }
}

function failureFrom(error: unknown): BlengFailureInfo {
  if (error instanceof BlengOperationError) {
    return error.failure
  }
  if (typeof error === 'object' && error !== null && 'failure' in error) {
    return (error as { failure: BlengFailureInfo }).failure
  }
  return {
    domain: 'lifecycle',
    code: 'owner_start_failed',
    message: error instanceof Error ? error.message : 'The BLEng owner did not start.',
  }
}
