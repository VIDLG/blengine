/**
 * The ubrn facade: generated JSI objects projected onto the public `specs/` capability shapes.
 */
export { createCentral } from './central'
export type { FacadeCentral } from './central'

export { beginScan, copyByteArray } from './scan'
export type { ScanOwner } from './scan'

export { wrapConnection } from './connection'
export type { FacadeConnection } from './connection'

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
export type { FacadeGattSession } from './gatt'

export {
  beginAdapterObservation,
  toAdapterSnapshot,
} from './adapter'
export type { LaneOwner } from './adapter'

export { adoptPeripheral, adoptPlatform, beginDeviceQuery } from './inventory'

export { beginCompanionPresence } from './companion'

export {
  adapterBridgeFailure,
  bridgeFailure,
  laneUnavailable,
  submissionUnavailable,
  toBlengFailureInfo,
  toCancelReceipt,
  toCentralFailure,
  toConnectionEnd,
  toFfiFailure,
  toScanEnd,
  toStreamEnd,
} from './errors'
