import { Platform } from 'react-native'

import type { BlengAdapterObservation } from '../types/BlengAdapterObservation'
import type {
  BlengAdapterSnapshot,
  BlengCentral,
  BlengDeviceInfo,
  BlengDeviceQueryKind,
} from '../types/BlengCentral'
import type { BlengCompanionPresence } from '../types/BlengCompanionPresence'
import type { BlengFailureInfo } from '../types/BlengFailure'
import type { BlengOperation } from '../types/BlengOperation'
import type { BlengPeripheral, BlengScan, BlengScanOptions } from '../types/BlengScan'
import { Central } from '../generated/bleng_ffi'
import type { CentralLike, ForeignOwnerStart } from '../generated/bleng_ffi'
import { BlengOperationError } from '../operation'
import { initializeUbrnBindings } from '../ubrn/bootstrap'
import { holdUbrnCentral, releaseRetirementHold } from '../ubrn/bridge'
import {
  beginAdapterObservation as submitAdapterObservation,
  toAdapterSnapshot,
  type LaneOwner,
} from './adapter'
import { beginCompanionPresence as submitCompanionPresence } from './companion'
import {
  bridgeFailure,
  centralClosedFailure,
  toBlengFailureInfo,
  toCentralFailure,
} from './errors'
import {
  adoptPeripheral as submitAdoptPeripheral,
  beginAdoptPlatform as submitAdoptPlatform,
  beginDeviceQuery as submitDeviceQuery,
} from './inventory'
import { beginScan, type ScanOwner } from './scan'

interface ShutdownOutcome {
  closed: boolean
  failure?: BlengFailureInfo
}

/**
 * Constructs one React Native BLE central owner backed by the Rust `bleng-ffi` image.
 *
 * Construction is synchronous and performs no native work; call `await central.initialize()` to
 * install the JSI bindings, assemble the platform backend (`Central.nativeApple` or
 * `Central.nativeAndroid`), and read the initial adapter snapshot.
 */
export function createBlengCentral(): BlengCentral {
  return new CentralOwner()
}

/**
 * Single lifecycle state machine for a React Native `BlengCentral`:
 *
 * `idle` → `starting` → `running` → `closing` → `closed`.
 *
 * - Submissions before a successful `initialize()` throw `BlengOperationError` with
 *   `owner_uninitialized` (or the prior startup failure).
 * - Submissions once `close()` has been requested throw `BlengOperationError` with
 *   `central.closed`.
 * - A retryable shutdown failure keeps admission closed (`central.closed`) and keeps `isClosed`
 *   false so the caller may retry `close()`.
 */
class CentralOwner implements BlengCentral {
  private native: CentralLike | undefined
  private adapter: BlengAdapterSnapshot | undefined
  private starting: Promise<BlengAdapterSnapshot> | undefined
  private closeRequested = false
  private closed = false
  private closeFailure: BlengFailureInfo | undefined
  private closing: Promise<void> | undefined
  private startupCleanup: (() => Promise<ShutdownOutcome>) | undefined
  private startupFailure: BlengFailureInfo | undefined

  get isClosed(): boolean {
    return this.closed
  }

  initialize(): Promise<BlengAdapterSnapshot> {
    if (this.closeRequested) {
      return Promise.reject(new BlengOperationError(centralClosedFailure()))
    }
    if (this.adapter !== undefined) {
      return Promise.resolve(this.adapter)
    }
    if (this.starting === undefined) {
      this.starting = this.startNative().finally(() => {
        this.starting = undefined
      })
    }
    return this.starting.then((snapshot) => {
      if (this.closeRequested) {
        throw new BlengOperationError(centralClosedFailure())
      }
      return snapshot
    })
  }

  private async startNative(): Promise<BlengAdapterSnapshot> {
    try {
      // The generated modules are JSI globals, not TurboModules: install them into this engine
      // before the first native call. Idempotent per engine.
      initializeUbrnBindings()
    } catch (error) {
      const failure = startupFailureFrom(error)
      this.startupFailure = failure
      throw new BlengOperationError(failure)
    }

    let native: CentralLike
    try {
      if (Platform.OS === 'ios') {
        native = Central.nativeApple()
      } else if (Platform.OS === 'android') {
        native = Central.nativeAndroid()
      } else {
        throw new BlengOperationError({
          domain: 'lifecycle',
          code: 'unsupported_platform',
          message: `unsupported React Native platform: ${String(Platform.OS)}`,
        })
      }
    } catch (error) {
      const failure =
        error instanceof BlengOperationError ? error.failure : toCentralFailure(error)
      this.startupFailure = failure
      throw new BlengOperationError(failure)
    }

    try {
      // Establish the hold before yielding. A late start must never replace a newer owner's token.
      holdUbrnCentral(native)
      const started: ForeignOwnerStart = await native.start()
      const snapshot = toAdapterSnapshot(started.adapterSnapshot)
      this.native = native
      this.adapter = snapshot
      this.startupFailure = undefined
      return snapshot
    } catch (error) {
      const failure =
        error instanceof BlengOperationError ? error.failure : toCentralFailure(error)
      this.startupFailure = failure
      const cleanup = await shutdownCentral(native)
      if (!cleanup.closed || cleanup.failure !== undefined) {
        this.closeRequested = true
        this.startupCleanup = cleanup.closed
          ? () => Promise.resolve(cleanup)
          : () => shutdownCentral(native)
      }
      throw new BlengOperationError(failure)
    }
  }

  beginScan(options: BlengScanOptions = {}): BlengScan {
    const owner: ScanOwner = {
      central: this.requireNative(),
      isAvailable: () => this.isAvailable(),
      isObservationOpen: () => this.isObservationOpen(),
    }
    return beginScan(owner, options)
  }

  beginAdapterObservation(): BlengAdapterObservation {
    return submitAdapterObservation(this.requireLaneOwner())
  }

  beginDeviceQuery(
    kind: BlengDeviceQueryKind,
    serviceUuids: string[] = [],
  ): BlengOperation<BlengDeviceInfo[]> {
    return submitDeviceQuery(this.requireLaneOwner(), kind, serviceUuids)
  }

  adoptPeripheral(key: string): BlengPeripheral {
    return submitAdoptPeripheral(this.requireLaneOwner(), key)
  }

  beginAdoptPlatform(platformId: string): BlengOperation<BlengPeripheral> {
    return submitAdoptPlatform(this.requireLaneOwner(), platformId)
  }

  beginCompanionPresence(): BlengCompanionPresence {
    return submitCompanionPresence(this.requireLaneOwner())
  }

  close(): Promise<void> {
    this.closeRequested = true
    if (this.closeFailure !== undefined) {
      return Promise.reject(new BlengOperationError(this.closeFailure))
    }
    if (this.closed) {
      return Promise.resolve()
    }
    if (this.closing === undefined) {
      this.closing = this.closeOwner().finally(() => {
        this.closing = undefined
      })
    }
    return this.closing
  }

  private async closeOwner(): Promise<void> {
    if (this.starting !== undefined) {
      try {
        await this.starting
      } catch {
        // initialize() reports the start failure. close() answers for the allocated owner's cleanup.
      }
    }
    if (this.native !== undefined) {
      const receipt = await shutdownCentral(this.native)
      if (receipt.closed) {
        this.native = undefined
        this.adapter = undefined
        this.closed = true
        if (receipt.failure !== undefined) {
          this.closeFailure = receipt.failure
        }
      }
      if (!receipt.closed || receipt.failure !== undefined) {
        throw new BlengOperationError(
          receipt.failure ?? bridgeFailure('lifecycle', 'Owner retirement did not complete.'),
        )
      }
      return
    }
    if (this.startupCleanup !== undefined) {
      const receipt = await this.startupCleanup()
      if (receipt.closed) {
        this.startupCleanup = undefined
        this.closed = true
        if (receipt.failure !== undefined) {
          this.closeFailure = receipt.failure
        }
      }
      if (!receipt.closed || receipt.failure !== undefined) {
        throw new BlengOperationError(
          receipt.failure ?? bridgeFailure('lifecycle', 'Owner retirement did not complete.'),
        )
      }
      return
    }
    this.closed = true
  }

  private isAvailable(): boolean {
    return this.native !== undefined && !this.closeRequested
  }

  private isObservationOpen(): boolean {
    return this.native !== undefined && !this.closed
  }

  private requireNative(): CentralLike {
    if (this.closeRequested) {
      throw new BlengOperationError(centralClosedFailure())
    }
    if (this.native === undefined) {
      throw new BlengOperationError(
        this.startupFailure ?? {
          domain: 'lifecycle',
          code: 'owner_uninitialized',
          message: 'The BLEngine owner has not been started; await initialize() first.',
        },
      )
    }
    return this.native
  }

  private requireLaneOwner(): LaneOwner {
    return {
      central: this.requireNative(),
      isAvailable: () => this.isAvailable(),
      isObservationOpen: () => this.isObservationOpen(),
    }
  }
}

async function shutdownCentral(central: CentralLike): Promise<ShutdownOutcome> {
  try {
    const { ownerClosed, failure } = await central.shutdownReceipt()
    const receipt: ShutdownOutcome = { closed: ownerClosed }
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

function startupFailureFrom(error: unknown): BlengFailureInfo {
  if (error instanceof BlengOperationError) {
    return error.failure
  }
  return {
    domain: 'lifecycle',
    code: 'owner_start_failed',
    message: error instanceof Error ? error.message : 'The BLEngine owner did not start.',
  }
}
