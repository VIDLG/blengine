// Compile-time cross-platform proof: one shared business module accepts either
// `@blengine/react-native` or `@blengine/tauri` interchangeably through the unified
// `BlengCentral` contract and `Bleng*` type surface.
import * as rn from '@blengine/react-native'
import * as tauri from '@blengine/tauri'
import type {
  BlengAdapterSnapshot,
  BlengBond,
  BlengCentral,
  BlengConnection,
  BlengEnd,
  BlengGattSession,
  BlengOperation,
  BlengScan,
  BlengScanOptions,
  BlengSubscription,
} from '@blengine/react-native'
import type {
  BlengCentral as TauriBlengCentral,
  BlengConnection as TauriBlengConnection,
  BlengEnd as TauriBlengEnd,
  BlengScan as TauriBlengScan,
} from '@blengine/tauri'

// Mutual assignability proves the two published `.d.ts` surfaces stay 1:1 aligned.
type AssertAssignable<To, _From extends To> = true
export type _CentralRnToTauri = AssertAssignable<TauriBlengCentral, BlengCentral>
export type _CentralTauriToRn = AssertAssignable<BlengCentral, TauriBlengCentral>
export type _ConnectionMutual = AssertAssignable<BlengConnection, TauriBlengConnection>
export type _ScanMutual = AssertAssignable<BlengScan, TauriBlengScan>
export type _EndMutual = AssertAssignable<BlengEnd, TauriBlengEnd>

export interface BlengPlatformRuntime {
  BLENG_ERROR_CODES: typeof rn.BLENG_ERROR_CODES
  createBlengCentral(): BlengCentral
  run: typeof rn.run
  shareLane: typeof rn.shareLane
  watchAdapter: typeof rn.watchAdapter
  watchEnd: typeof rn.watchEnd
  isBlengError: typeof rn.isBlengError
  isBlengTimeout: typeof rn.isBlengTimeout
  failureReason: typeof rn.failureReason
}

// Both installed packages satisfy the exact same cross-platform runtime contract.
export const rnRuntime: BlengPlatformRuntime = rn
export const tauriRuntime: BlengPlatformRuntime = tauri

export async function runSharedBleFlow(
  runtime: BlengPlatformRuntime,
  options: BlengScanOptions = {},
): Promise<{
  snapshot: BlengAdapterSnapshot
  connection: BlengConnection
  session: BlengGattSession
  subscription?: BlengSubscription
  bond?: BlengBond
}> {
  const central = runtime.createBlengCentral()
  const snapshot = await central.initialize()
  const stopAdapter = runtime.watchAdapter(central, () => undefined)
  try {
    const scan: BlengScan = central.beginScan(options)
    await scan.waitUntilStarted(5_000)
    const event = await scan.nextEvent(5_000)
    await runtime.run(scan.beginStop(), { timeoutMs: 5_000 })
    if (event.kind !== 'advertisement') {
      throw new Error(`scan ended: ${event.ended.reason}`)
    }
    const connectOp: BlengOperation<BlengConnection> = event.advertisement.peripheral.beginConnect()
    const connection = await runtime.run(connectOp, { timeoutMs: 10_000 })
    const stopEnd = runtime.watchEnd(connection, () => undefined)
    const session = await runtime.run(connection.beginDiscoverGatt(), { timeoutMs: 10_000 })
    stopEnd()
    return { snapshot, connection, session }
  } catch (error) {
    if (runtime.isBlengError(error) && !runtime.isBlengTimeout(error)) {
      throw new Error(`${error.code}: ${runtime.failureReason(error)}`)
    }
    throw error
  } finally {
    stopAdapter()
    await central.close()
  }
}
