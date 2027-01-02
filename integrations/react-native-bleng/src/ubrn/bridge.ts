import { TurboModuleRegistry, type TurboModule } from 'react-native'
import { bridgeFailure } from '../facade/errors'
import { BlengOperationError } from '../operation'

/** Runtime shape of `specs/NativeBlengBridge.ts` exposed to JS without coupling `src/` rootDir to `specs/`. */
export interface NativeBlengBridgeSpec extends TurboModule {
  install(): number
  hold(ownerId: string): boolean
  retire(ownerId: string): boolean
}

export interface RetainedOwnerHandle {
  ownerId(): bigint
}

export function resolveBridge(): NativeBlengBridgeSpec {
  try {
    return TurboModuleRegistry.getEnforcing<NativeBlengBridgeSpec>('NativeBlengBridge')
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error)
    throw new Error(`[bleng-ubrn] NativeBlengBridge is not registered (${detail}).`)
  }
}

// Native tracks one token per retained owner id. Track each JS central -> ownerId independently so
// multiple `createBlengCentral()` instances never overwrite or leak each other's native hold.
const runtime = globalThis as typeof globalThis & {
  __blengRetainedCentrals?: WeakMap<object, string>
}

function retainedMap(): WeakMap<object, string> {
  if (runtime.__blengRetainedCentrals === undefined) {
    runtime.__blengRetainedCentrals = new WeakMap<object, string>()
  }
  return runtime.__blengRetainedCentrals
}

export function holdUbrnCentral(central: RetainedOwnerHandle): void {
  const ownerId = central.ownerId()
  if (typeof ownerId !== 'bigint' || ownerId <= BigInt(0)) {
    throw new BlengOperationError(
      bridgeFailure(
        'lifecycle',
        `[bleng-ubrn] central has no positive owner id (got ${String(ownerId)}).`,
      ),
    )
  }
  const encoded = ownerId.toString(10)
  const held = resolveBridge().hold(encoded)
  if (held !== true) {
    throw new BlengOperationError(
      bridgeFailure(
        'lifecycle',
        `[bleng-ubrn] native bridge refused retention hold for owner ${encoded}.`,
      ),
    )
  }
  retainedMap().set(central as object, encoded)
}

export function retireUbrnCentral(ownerId = ''): void {
  resolveBridge().retire(ownerId)
  if (ownerId === '') {
    delete runtime.__blengRetainedCentrals
  }
}

export function releaseRetirementHold(central: unknown): void {
  if (typeof central !== 'object' || central === null) {
    return
  }
  const map = runtime.__blengRetainedCentrals
  const ownerId = map?.get(central)
  if (ownerId !== undefined) {
    map?.delete(central)
    retireUbrnCentral(ownerId)
  }
}
