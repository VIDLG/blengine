/// Canonical machine-readable identifier vocabulary matching `frontends/scene-contract/ids.ts`.
///
/// Every identifier here is mechanically verified against `frontends/scene-contract/ids.ts`
/// by `tools/tests/rf/test_workbench_ids.py` so Flutter, React Native, and Tauri share one
/// single scene-plan identifier contract.
abstract final class WorkbenchIds {
  // workbench
  static const String title = 'formal-host-title';
  static const String page = 'workbench-page';
  static const String state = 'session-state';
  static const String error = 'session-error';
  static const String retirementWarning = 'session-retirement-warning';
  static const String content = 'workbench-content';
  static const String sessionControls = 'session-controls';
  static const String startSession = 'start-session';
  static const String closeSession = 'close-session';
  static const String runStatus = 'run-status';
  static const String scanLatest = 'scan-latest';
  static const String notifyLatest = 'notify-latest';
  static const String lifecycleEvidence = 'lifecycle-evidence';
  static const String actionLedger = 'action-ledger';
  static const String evidenceRun = 'evidence-run';
  static const String evidenceOmitted = 'evidence-omitted';

  // nav
  static const String navTests = 'workbench-tests';
  static const String navCurrent = 'workbench-current';
  static const String navProbe = 'workbench-probe';
  static const String navEvidence = 'workbench-evidence';
  static String navPage(String identifier) => 'workbench-$identifier';

  // scan
  static const String scanConfiguration = 'scan-configuration';
  static const String scanFilter = 'scan-filter';
  static const String scanFilterError = 'scan-filter-error';
  static const String scanSummary = 'scan-summary';
  static const String scanState = 'scan-state';
  static const String scanCount = 'scan-count';
  static const String scanAccepted = 'scan-accepted';
  static const String scanError = 'scan-error';
  static const String scanEnded = 'scan-ended';
  static const String scanResource = 'scan-resource';
  static const String scanSampleViewport = 'scan-sample-viewport';
  static const String scanSamples = 'scan-samples';
  static const String scanPrimaryControls = 'scan-primary-controls';
  static const String cancelScanStart = 'cancel-scan-start';
  static const String cancelScanStop = 'cancel-scan-stop';

  // link
  static const String linkControls = 'link-controls';
  static const String linkState = 'link-state';
  static const String linkDetail = 'link-detail';

  // gatt
  static const String gattActionStrip = 'gatt-action-strip';
  static const String gattPanel = 'gatt-panel';
  static const String gattSummary = 'gatt-summary';
  static const String gattRows = 'gatt-rows';
  static const String gattState = 'gatt-state';
  static const String gattTargetStatus = 'gatt-target-status';
  static const String gattResult = 'gatt-result';
  static const String gattError = 'gatt-error';
  static const String gattCancel = 'gatt-cancel';

  // notify
  static const String notifyActionStrip = 'notify-action-strip';
  static const String notifyPanel = 'notify-panel';
  static const String notifyMode = 'notify-mode';
  static const String notifyCount = 'notify-count';
  static const String notifySamples = 'notify-samples';
  static const String notifyState = 'notify-state';
  static const String notifyError = 'notify-error';

  // rssi
  static const String rssiValue = 'rssi-value';
  static const String rssiError = 'rssi-error';

  // command
  static const String commandConsole = 'command-console';
  static const String commandOutcome = 'command-outcome';

  // probe
  static const String probeConsole = 'probe-console';
  static const String probeAutoStrip = 'probe-auto-strip';
  static const String probeInventoryStrip = 'probe-inventory-strip';

  // controls
  static const String startScan = 'start-scan';
  static const String nextScanEvent = 'next-scan-event';
  static const String stopScan = 'stop-scan';
  static const String connectPeripheral = 'connect-peripheral';
  static const String cancelConnect = 'cancel-connect';
  static const String disconnectPeripheral = 'disconnect-peripheral';
  static const String discoverGatt = 'discover-gatt';
  static const String readRssi = 'read-rssi';
  static const String mtuQuery = 'mtu-query';
  static const String mtuRequest = 'mtu-request';
  static const String phyQuery = 'phy-query';
  static const String phyRequest = 'phy-request';
  static const String priorityHigh = 'priority-high';
  static const String refreshGatt = 'refresh-gatt';
  static const String devicesQuery = 'devices-query';
  static const String adoptPeripheral = 'adopt-peripheral';
  static const String adoptPlatform = 'adopt-platform';
  static const String devicesBonded = 'devices-bonded';
  static const String devicesCompanion = 'devices-companion';
  static const String autoConnect = 'auto-connect';
  static const String createBond = 'create-bond';
  static const String removeBond = 'remove-bond';
  static const String descriptorTarget = 'descriptor-target';
  static const String descriptorRead = 'descriptor-read';
  static const String descriptorWrite = 'descriptor-write';
  static const String gattTarget = 'gatt-target';
  static const String gattRead = 'gatt-read';
  static const String gattWrite = 'gatt-write';
  static const String gattWriteNoResponse = 'gatt-write-no-response';
  static const String gattSubscribe = 'gatt-subscribe';
  static const String gattWriteValue = 'gatt-write-value';
  static const String cancelGattRead = 'cancel-gatt-read';
  static const String pullNotification = 'pull-notification';
  static const String disableNotifications = 'disable-notifications';
  static const String scanObservationTimeout = 'scan-observation-timeout';
  static const String scanServiceFilter = 'scan-service-filter';

  // snapshot
  static String adapterState([String prefix = '']) => '${prefix}adapter-state';
  static String scanAuthorization([String prefix = '']) =>
      '${prefix}scan-authorization';
  static String connectionAuthorization([String prefix = '']) =>
      '${prefix}connection-authorization';
  static String adapterName([String prefix = '']) => '${prefix}adapter-name';
}
