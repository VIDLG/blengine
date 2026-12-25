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
} from './runStatus'
export type {
  RunStatusKey,
  RunStatusFacts,
  RunStatusInput,
} from './runStatus'

export {
  WORKBENCH_PAGES,
  encodeActionLedger,
} from './actionLedger'
export type {
  SessionState,
  WorkbenchPage,
  ActionResult,
  ScanAction,
  LedgerAction,
  ActionLedgerEntry,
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
} from './gattProjection'
export type {
  GattTargetStatus,
  GattPropertiesLike,
  GattAddressableLike,
} from './gattProjection'
