export { Ids } from './ids'
export type { IdVocabulary } from './ids'

export {
  CANONICAL_UUID,
  CCCD_UUID,
  CUD_UUID,
  DEFAULT_OBSERVATION_TIMEOUT_TEXT,
  DEFAULT_WRITE_TEXT,
  EXPECTED_MTU,
  EVIDENCE_LIMIT,
  CANCELLED_CODE,
  OBSERVATION_TIMEOUT_CODE,
  NOT_SUPPORTED_SUFFIX,
  isNotSupportedCode,
  formatFailureText,
  parseScanFilter,
  formatAdvertisementSummary,
  formatBinaryBytes,
  formatPlainHex,
} from './scanFilter'
export type { AdvertisementSummaryInput, FailureDetailsLike } from './scanFilter'

export {
  RUN_STATUS_KEYS,
  RUN_STATUS_NONE,
  RUN_STATUS_UNKNOWN,
  failureIdentity,
  encodeRunStatus,
  runStatusFacts,
  scanDisplayFacts,
  workbenchRunStatus,
} from './runStatus'
export type {
  RunStatusKey,
  RunStatusFacts,
  RunStatusInput,
} from './runStatus'

export {
  WORKBENCH_PAGES,
  encodeActionLedger,
  recordAction,
  settleAction,
} from './actionLedger'
export type {
  SessionState,
  WorkbenchPage,
  ActionResult,
  ScanAction,
  LedgerAction,
  ActionLedgerEntry,
  SceneEvidence,
} from './actionLedger'

export {
  GATT_ADDRESSABLE_LIMIT,
  GATT_DESCRIPTOR_LIMIT,
  retainGattCharacteristicsRoundRobin,
  resolveDeclaredGattTarget,
  gattPropertyFlags,
  gattCharacteristicText,
  normalizeDescriptorTarget,
  matchesDescriptorUuid,
  isCccdDescriptorTarget,
  descriptorWriteBytes,
} from './gattProjection'
export type {
  GattTargetStatus,
  GattPropertiesLike,
  GattAddressableLike,
} from './gattProjection'

export {
  initialGattTargets, EMPTY_DESCRIPTOR_FACTS,
  emptyScanView, connectedLinkPatch, withdrawnGattPatch, linkEndedView, ownerClosedView,
} from './scanView'
export type {
  Phase, Link, GattPhase, GattRead, NotifyPhase, LinkFact, DescriptorPhase,
  DescriptorWritePhase, BondPhase, DeviceKind, SceneScanView,
} from './scanView'
export {
  initialScanActivity, initialLinkActivity, hasLiveLink, projectScanControls,
} from './scanControls'
export type { ScanActivity, LinkActivity, ScanControls } from './scanControls'
export {
  observationTimeout, scanEndPatch, scanPullFailure, advertisementView, notificationView,
  inventoryPendingPatch, inventoryResultPatch, LINK_FACT_FIELDS, linkFactFailure,
  mtuResultPatch, phyResultPatch,
} from './scanResults'
export type { LinkFactAction } from './scanResults'
