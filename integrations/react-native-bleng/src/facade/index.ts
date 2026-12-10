/**
 * The ubrn facade: generated JSI objects projected onto the public `src/types/` capability shapes.
 */
export { createBlengCentral } from './central'

export { beginScan, copyByteArray } from './scan'
export type { ScanOwner } from './scan'

export { wrapConnection } from './connection'

export { wrapPeripheral } from './peripheral'

export {
  wrapBond,
  wrapGattCacheRefresh,
  wrapGattDiscovery,
  wrapGattSession,
  wrapMtu,
  wrapPriority,
  wrapRssi,
} from './gatt'

export {
  beginAdapterObservation,
  toAdapterSnapshot,
} from './adapter'
export type { LaneOwner } from './adapter'

export { adoptPeripheral, beginAdoptPlatform, beginDeviceQuery } from './inventory'

export { beginCompanionPresence } from './companion'

export {
  adapterBridgeFailure,
  bridgeFailure,
  centralClosedFailure,
  resolveTimeoutMs,
  toBlengFailureInfo,
  toCancelOutcome,
  toCentralFailure,
  toConnectionEnd,
  toFfiFailure,
  toScanEnd,
  toStreamEnd,
} from './errors'
