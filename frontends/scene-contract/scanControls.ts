import type { GattPropertiesLike } from './gattProjection'
import type { Link, SceneScanView } from './scanView'

/** Scalar facts only. Hosts keep all capabilities, pending operations and identity checks. */
export interface ScanActivity {
  terminal: boolean
  startPending: boolean
  pullPending: boolean
  stopPending: boolean
  stopWaitConsumed: boolean
  cancelStartPending: boolean
  cancelStopPending: boolean
  connectPending: boolean
  cancelConnectPending: boolean
  autoPending: boolean
  deviceQueryPending: boolean
  platformAdoptPending: boolean
  linkEnded: boolean
  // Monotonic settlements distinguish a fresh answer from the same bytes still on screen.
  readTotal: number
  mtuQueryTotal: number
  phyQueryTotal: number
  descriptorReadTotal: number
}

export function initialScanActivity(source: 'scan' | 'adoption'): ScanActivity {
  return {
    terminal: source === 'adoption', startPending: source === 'scan',
    pullPending: false, stopPending: false, stopWaitConsumed: false,
    cancelStartPending: false, cancelStopPending: false, connectPending: false,
    cancelConnectPending: false, autoPending: false, deviceQueryPending: false,
    platformAdoptPending: false, linkEnded: false,
    readTotal: 0, mtuQueryTotal: 0, phyQueryTotal: 0, descriptorReadTotal: 0,
  }
}

export interface LinkActivity {
  cancelReadPending: boolean
  notifyPending: boolean
  notifyTerminal: boolean
  unverifiedNotification: boolean
  disconnectPending: boolean
  gattPending: boolean
  linkFactPending: boolean
  descriptorPending: boolean
  bondPending: boolean
}

export function initialLinkActivity(): LinkActivity {
  return {
    cancelReadPending: false, notifyPending: false, notifyTerminal: false,
    unverifiedNotification: false, disconnectPending: false, gattPending: false,
    linkFactPending: false, descriptorPending: false, bondPending: false,
  }
}

export function hasLiveLink(
  link: Link, run: Readonly<ScanActivity> | undefined, connection: Readonly<LinkActivity> | undefined,
): boolean {
  return connection !== undefined || link === 'connected' || link === 'disconnecting' ||
    link === 'connecting' || !!run?.connectPending || !!run?.autoPending
}

interface ControlFacts {
  view: Pick<SceneScanView<unknown, string>, 'link' | 'deviceKeys' | 'devicePlatforms'>
  run: Readonly<ScanActivity> | undefined
  connection: Readonly<LinkActivity> | undefined
  controlsEnabled: boolean
  currentRun: boolean
  validTimeout: boolean
  scanSubmitting: boolean
  hasStop: boolean
  hasPeripheral: boolean
  hasConnectHandle: boolean
  hasGatt: boolean
  hasSubscription: boolean
  gattReads: number
  properties: GattPropertiesLike | undefined
  descriptorPayloadReady: boolean
  inventoryPending: boolean
  adoptPending: boolean
}

export function projectScanControls(facts: ControlFacts) {
  const { view, run, connection, validTimeout } = facts
  const properties = facts.hasGatt ? facts.properties : undefined
  const current = facts.controlsEnabled && facts.currentRun && run !== undefined
  const active = current && !run.terminal
  const connected = current && connection !== undefined
  const linked = connected && view.link === 'connected' && validTimeout
  const gattReady = linked && !connection.gattPending
  const descriptorReady = linked && properties !== undefined && !connection.descriptorPending
  const notifications = linked && facts.hasSubscription && !connection.notifyPending && !connection.notifyTerminal
  // The last peripheral remains addressable after the scan ends, but not across owners.
  const canConnect = current && validTimeout && facts.hasPeripheral && !hasLiveLink(view.link, run, connection)
  const ownerReady = facts.controlsEnabled && validTimeout && !facts.scanSubmitting
  return {
    canPullScan: active && validTimeout && !run.pullPending,
    canStopScan: active && validTimeout && !run.stopPending,
    canCancelScanStart: active && !run.cancelStartPending,
    canCancelScanStop: active && facts.hasStop && !run.cancelStopPending,
    stopTitle: !facts.hasStop ? 'Stop scan'
      : run?.stopWaitConsumed && !run.stopPending ? 'Submit another stop' : 'Observe original stop',
    canConnect,
    canAutoConnect: canConnect,
    canCancelConnect: current && view.link === 'connecting' && facts.hasConnectHandle && !run.cancelConnectPending,
    canDisconnect: linked && !connection.disconnectPending,
    canDiscoverGatt: gattReady,
    canReadGatt: gattReady && !!properties?.readable,
    // Cancel needs the live queue, not a valid wait budget or an idle GATT lane.
    canCancelGattRead: connected && facts.gattReads > 0 && !connection.cancelReadPending,
    canWriteGatt: gattReady && !!(properties?.writableWithResponse || properties?.writableWithoutResponse),
    canWriteNoResponse: gattReady && !!properties?.writableWithoutResponse,
    canReadRssi: gattReady,
    canLinkFact: linked && !connection.linkFactPending,
    canReadDescriptor: descriptorReady,
    canWriteDescriptor: descriptorReady && facts.descriptorPayloadReady,
    canQueryDevices: linked && facts.hasPeripheral && !run.deviceQueryPending,
    canQueryInventory: ownerReady && !facts.inventoryPending && !run?.deviceQueryPending,
    canAdopt: ownerReady && (view.deviceKeys?.length ?? 0) > 0 && !facts.adoptPending,
    canAdoptPlatform: ownerReady && Object.keys(view.devicePlatforms ?? {}).length > 0 && !run?.platformAdoptPending,
    canCreateBond: linked && !connection.bondPending,
    canRemoveBond: linked && !connection.bondPending,
    canEnableNotifications: linked && !!(properties?.notifiable || properties?.indicatable) && !connection.notifyPending,
    // A lost GATT watch withdraws addresses and pulls but does not retire the disable handle.
    canPullNotification: notifications && facts.hasGatt,
    canDisableNotifications: notifications,
  }
}

export type ScanControls = ReturnType<typeof projectScanControls>
