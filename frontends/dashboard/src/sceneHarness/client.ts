import * as bleng from "@blengine/tauri-bleng";

/**
 * Typed subset of `@blengine/tauri-bleng` driven by the Tauri RF scene harness.
 *
 * Injectable so Vitest can drive every one of the 18 RF scene flows deterministically
 * against an in-memory mock client without opening a WebView or touching a radio.
 */
export interface TauriBlengClient {
  initialize: typeof bleng.initialize;
  close: typeof bleng.close;
  beginScan: typeof bleng.beginScan;
  beginConnect: typeof bleng.beginConnect;
  beginAutoConnect: typeof bleng.beginAutoConnect;
  connectionEnd: typeof bleng.connectionEnd;
  beginDisconnect: typeof bleng.beginDisconnect;
  beginDiscoverGatt: typeof bleng.beginDiscoverGatt;
  awaitGattInvalidated: typeof bleng.awaitGattInvalidated;
  beginReadCharacteristic: typeof bleng.beginReadCharacteristic;
  beginWriteCharacteristic: typeof bleng.beginWriteCharacteristic;
  beginReadDescriptor: typeof bleng.beginReadDescriptor;
  beginWriteDescriptor: typeof bleng.beginWriteDescriptor;
  beginReadRssi: typeof bleng.beginReadRssi;
  beginQueryMtu: typeof bleng.beginQueryMtu;
  beginRequestMtu: typeof bleng.beginRequestMtu;
  beginQueryPhy: typeof bleng.beginQueryPhy;
  beginRequestPhy: typeof bleng.beginRequestPhy;
  beginSetConnectionPriority: typeof bleng.beginSetConnectionPriority;
  beginGattCacheRefresh: typeof bleng.beginGattCacheRefresh;
  beginBond: typeof bleng.beginBond;
  beginRemoveBond: typeof bleng.beginRemoveBond;
  beginDeviceQuery: typeof bleng.beginDeviceQuery;
  adoptPeripheral: typeof bleng.adoptPeripheral;
  beginAdoptPlatform: typeof bleng.beginAdoptPlatform;
  beginSubscription: typeof bleng.beginSubscription;
}

export const liveTauriBlengClient: TauriBlengClient = {
  initialize: bleng.initialize,
  close: bleng.close,
  beginScan: bleng.beginScan,
  beginConnect: bleng.beginConnect,
  beginAutoConnect: bleng.beginAutoConnect,
  connectionEnd: bleng.connectionEnd,
  beginDisconnect: bleng.beginDisconnect,
  beginDiscoverGatt: bleng.beginDiscoverGatt,
  awaitGattInvalidated: bleng.awaitGattInvalidated,
  beginReadCharacteristic: bleng.beginReadCharacteristic,
  beginWriteCharacteristic: bleng.beginWriteCharacteristic,
  beginReadDescriptor: bleng.beginReadDescriptor,
  beginWriteDescriptor: bleng.beginWriteDescriptor,
  beginReadRssi: bleng.beginReadRssi,
  beginQueryMtu: bleng.beginQueryMtu,
  beginRequestMtu: bleng.beginRequestMtu,
  beginQueryPhy: bleng.beginQueryPhy,
  beginRequestPhy: bleng.beginRequestPhy,
  beginSetConnectionPriority: bleng.beginSetConnectionPriority,
  beginGattCacheRefresh: bleng.beginGattCacheRefresh,
  beginBond: bleng.beginBond,
  beginRemoveBond: bleng.beginRemoveBond,
  beginDeviceQuery: bleng.beginDeviceQuery,
  adoptPeripheral: bleng.adoptPeripheral,
  beginAdoptPlatform: bleng.beginAdoptPlatform,
  beginSubscription: bleng.beginSubscription,
};
