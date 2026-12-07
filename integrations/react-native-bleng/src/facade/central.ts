import { Platform } from 'react-native'
import { holdUbrnCentral, releaseRetirementHold } from '../ubrn/bridge'

import type {
  BlengAdapterSnapshot,
  BlengCloseResult,
  BlengDeviceQueryKind,
  BlengDeviceQuerySubmission,
  BlengInitializeResult,
  BlengPeripheralAdoptSubmission,
  BlengPlatformAdoptSubmission,
} from '../../specs/BlengCentral'
import type { BlengAdapterObservationSubmission } from '../../specs/BlengAdapterObservation'
import type { BlengCompanionPresenceSubmission } from '../../specs/BlengCompanionPresence'
import type { BlengFailureInfo } from '../../specs/BlengFailure'
import type { BlengScan, BlengScanOptions } from '../../specs/BlengScan'
import { BlengOperationError } from '../pending'
import { Central } from '../generated/bleng_ffi'
import type { CentralLike, ForeignOwnerStart } from '../generated/bleng_ffi'
import {
  beginAdapterObservation as submitAdapterObservation,
  toAdapterSnapshot,
  type LaneOwner,
} from './adapter'
import {
  adoptPeripheral as submitAdoptPeripheral,
  adoptPlatform as submitAdoptPlatform,
  beginDeviceQuery as submitDeviceQuery,
} from './inventory'
import { beginCompanionPresence as submitCompanionPresence } from './companion'
import {
  laneUnavailable,
  submissionUnavailable,
  toBlengFailureInfo,
  toCentralFailure,
} from './errors'
import { beginScan, type ScanOwner } from './scan'

/**
 * Assembles one Rust `Central` through the image's own constructor and returns its JS facade.
 */
export async function createCentral(): Promise<FacadeCentral> {
  let central: CentralLike
  try {
    if (Platform.OS === 'ios') {
      central = Central.nativeApple()
    } else if (Platform.OS === 'android') {
      central = Central.nativeAndroid()
    } else {
      throw new BlengOperationError({
        domain: 'lifecycle',
        code: 'unsupported_platform',
        message: `unsupported React Native platform: ${String(Platform.OS)}`,
      })
    }
  } catch (error) {
    if (error instanceof BlengOperationError) {
      throw error
    }
    throw new BlengOperationError(toCentralFailure(error))
  }

  try {
    // Establish the hold before yielding. A late start must never replace a newer owner's token.
    holdUbrnCentral(central)
    const started: ForeignOwnerStart = await central.start()
    return new CentralFacade(central, toAdapterSnapshot(started.adapterSnapshot))
  } catch (error) {
    const failure =
      error instanceof BlengOperationError ? error.failure : toCentralFailure(error)
    const cleanup = await shutdownCentral(central)
    if (!cleanup.closed || cleanup.failure !== undefined) {
      throw new StartupCleanupError(
        failure,
        cleanup.closed ? () => Promise.resolve(cleanup) : () => shutdownCentral(central),
      )
    }
    throw new BlengOperationError(failure)
  }
}

/** One started owner: the initialization snapshot plus owner-scoped submissions and close. */
export interface FacadeCentral {
  readonly adapter: BlengAdapterSnapshot
  initialize(): Promise<BlengInitializeResult>
  beginScan(options?: BlengScanOptions): BlengScan
  beginAdapterObservation(): BlengAdapterObservationSubmission
  beginDeviceQuery(
    kind: BlengDeviceQueryKind,
    serviceUuids: string[],
  ): BlengDeviceQuerySubmission
  adoptPeripheral(key: string): BlengPeripheralAdoptSubmission
  adoptPlatform(platformId: string): BlengPlatformAdoptSubmission
  beginCompanionPresence(): BlengCompanionPresenceSubmission
  close(): Promise<BlengCloseResult>
}

class CentralFacade implements FacadeCentral {
  readonly adapter: BlengAdapterSnapshot
  private central: CentralLike | undefined
  private closing: Promise<BlengCloseResult> | undefined
  private closingRequested = false

  constructor(central: CentralLike, adapter: BlengAdapterSnapshot) {
    this.central = central
    this.adapter = adapter
  }

  initialize(): Promise<BlengInitializeResult> {
    return Promise.resolve({ snapshot: this.adapter })
  }

  beginScan(options: BlengScanOptions = {}): BlengScan {
    const central = this.central
    if (central === undefined) {
      throw new BlengOperationError(
        submissionUnavailable('No started session is available for scan submission.'),
      )
    }
    const owner: ScanOwner = {
      central,
      isAvailable: () => this.isAvailable(),
    }
    return beginScan(owner, options)
  }

  beginAdapterObservation(): BlengAdapterObservationSubmission {
    const owner = this.laneOwner()
    return owner === undefined ? { failure: laneUnavailable() } : submitAdapterObservation(owner)
  }

  beginDeviceQuery(
    kind: BlengDeviceQueryKind,
    serviceUuids: string[],
  ): BlengDeviceQuerySubmission {
    const owner = this.laneOwner()
    return owner === undefined
      ? { failure: laneUnavailable() }
      : submitDeviceQuery(owner, kind, serviceUuids)
  }

  adoptPeripheral(key: string): BlengPeripheralAdoptSubmission {
    const owner = this.laneOwner()
    return owner === undefined ? { failure: laneUnavailable() } : submitAdoptPeripheral(owner, key)
  }

  adoptPlatform(platformId: string): BlengPlatformAdoptSubmission {
    const owner = this.laneOwner()
    return owner === undefined
      ? { failure: laneUnavailable() }
      : submitAdoptPlatform(owner, platformId)
  }

  beginCompanionPresence(): BlengCompanionPresenceSubmission {
    const owner = this.laneOwner()
    return owner === undefined ? { failure: laneUnavailable() } : submitCompanionPresence(owner)
  }

  close(): Promise<BlengCloseResult> {
    this.closingRequested = true
    if (this.closing !== undefined) {
      return this.closing
    }
    const central = this.central
    if (central === undefined) {
      return Promise.resolve({ closed: true })
    }
    this.closing = shutdownCentral(central).then((receipt) => {
      if (receipt.closed) {
        this.central = undefined
      } else {
        this.closing = undefined
      }
      return receipt
    })
    return this.closing
  }

  private isAvailable(): boolean {
    return this.central !== undefined && !this.closingRequested
  }

  private laneOwner(): LaneOwner | undefined {
    const central = this.central
    if (central === undefined) {
      return undefined
    }
    return {
      central,
      isAvailable: () => this.isAvailable(),
    }
  }
}

export class StartupCleanupError extends BlengOperationError {
  constructor(failure: BlengFailureInfo, readonly close: () => Promise<BlengCloseResult>) {
    super(failure)
  }
}

async function shutdownCentral(central: CentralLike): Promise<BlengCloseResult> {
  try {
    const { ownerClosed, failure } = await central.shutdownReceipt()
    const receipt: BlengCloseResult = { closed: ownerClosed }
    if (failure !== undefined) {
      receipt.failure = toBlengFailureInfo(failure)
    }
    if (ownerClosed) {
      try {
        releaseRetirementHold(central)
      } catch (error) {
        receipt.failure ??= toCentralFailure(error)
      }
    }
    return receipt
  } catch (error) {
    return { closed: false, failure: toCentralFailure(error) }
  }
}
