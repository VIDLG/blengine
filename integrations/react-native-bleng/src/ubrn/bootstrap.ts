/** Install and validate the generated bindings in the current JS runtime. */
import blengCoreModule from '../generated/bleng_core'
import blengFfiModule from '../generated/bleng_ffi'
import { resolveBridge } from './bridge'

export { holdUbrnCentral, retireUbrnCentral } from './bridge'

const JSI_GLOBALS = ['NativeBlengCore', 'NativeBlengFfi'] as const
const runtime = globalThis as typeof globalThis & {
  __blengValidatedContract?: number
} & Partial<Record<typeof JSI_GLOBALS[number], unknown>>

/** Installs fresh JSI host objects and checks that both globals exist. */
export function installUbrnBindings(): number {
  delete runtime.__blengValidatedContract
  const contract = resolveBridge().install()
  if (contract < 0) {
    throw new Error(
      '[bleng-ubrn] install was refused; the bridge needs the Hermes runtime and a live ' +
        'JavaScript context holder.',
    )
  }
  for (const name of JSI_GLOBALS) {
    if (typeof runtime[name] !== 'object' || runtime[name] === null) {
      throw new Error(`[bleng-ubrn] install returned ${contract} but ${name} is not present.`)
    }
  }
  return contract
}

/** Reuses the contract only after both namespaces validated their API checksums in this engine. */
export function initializeUbrnBindings(): number {
  if (runtime.__blengValidatedContract !== undefined) {
    return runtime.__blengValidatedContract
  }
  const contract = installUbrnBindings()
  blengCoreModule.initialize()
  blengFfiModule.initialize()
  runtime.__blengValidatedContract = contract
  return contract
}
