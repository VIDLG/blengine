import { gattPropertyFlags, type GattPropertiesLike, type GattTargetStatus } from './gattProjection'
import type { ScanActivity } from './scanControls'
import { parseScanFilter } from './scanFilter'
import type { SceneScanView } from './scanView'

/**
 * The workbench's machine-readable status projection.
 *
 * `run-status` is ONE pinned text node carrying every scalar fact a scene needs,
 * encoded as `key=value` pairs joined by `;`. Both the React Native consumer and the
 * Tauri mobile scene harness encode from this single source of truth; the Python
 * decoder lives in `tools/rf/run_status.py`.
 */
export const RUN_STATUS_KEYS = [
  'state', 'page', 'scan', 'link', 'linkEnd', 'gatt', 'notify',
  'scanTotal', 'notifyTotal', 'notifyMode', 'gattRead', 'gattReads',
  'scanTimeout', 'scanFilter', 'gattTarget', 'gattMatch', 'gattProps', 'gattReadTotal',
  'mtu', 'mtuWrites', 'mtuQueryTotal', 'mtuRequest',
  'phy', 'phyValue', 'phyQueryTotal', 'phyRequest',
  'priority', 'refresh',
  'descriptor', 'descriptorValue', 'descriptorWrite', 'descriptorReadTotal',
  'devices', 'devicesCount', 'devicesPeer', 'devicesKind',
  'platformAdopt', 'platformAdoptMatches',
  'adopt',
  'auto',
  'bond',
  'failure',
] as const

export type RunStatusKey = (typeof RUN_STATUS_KEYS)[number]
export type RunStatusFacts = Record<RunStatusKey, string | number>

/** `none` is the projection's word for "this scene has no such value". */
export const RUN_STATUS_NONE = 'none'
/** A declared value the App cannot honour is reported as itself, never guessed. */
export const RUN_STATUS_UNKNOWN = 'unknown'

const SEPARATOR = ';'

/**
 * The identity of one rendered failure: `platform/code` when the platform reported one,
 * else `domain/code`, else `none`.
 */
export function failureIdentity(text: string): string {
  const trimmed = text.trim()
  if (trimmed === '') return RUN_STATUS_NONE
  const platform = /\[([^/\]\s:]+)\/([^\]\s:]+)(?:[^\]]*)\]$/.exec(trimmed)
  if (platform && platform[1] !== undefined && platform[2] !== undefined) {
    return `${platform[1].toLowerCase()}/${platform[2]}`
  }
  const domain = /^([a-z]+)\/([a-z0-9_.]+)/.exec(trimmed)
  if (domain && domain[1] !== undefined && domain[2] !== undefined) {
    return `${domain[1]}/${domain[2]}`
  }
  return RUN_STATUS_UNKNOWN
}

const field = (value: string): string => value.replace(/[;\r\n]+/g, ' ').trim()

export function encodeRunStatus(facts: RunStatusFacts): string {
  return RUN_STATUS_KEYS.map(key => `${key}=${field(String(facts[key]))}`).join(SEPARATOR)
}

export interface RunStatusInput {
  /** Session lifecycle state, as the status card shows it. */
  state: string
  /** Selected workbench page. */
  page: string
  view: {
    phase: string
    link: string
    linkEnd: string
    gattPhase: string
    gattRead: string
    notifyPhase: string
    notifyMode?: string | undefined
    total: number
    notifyTotal: number
    mtuPhase: string
    mtuValue?: string | undefined
    mtuRequestPhase: string
    phyPhase?: string | undefined
    phyValue?: string | undefined
    phyRequestPhase?: string | undefined
    priorityPhase: string
    refreshPhase: string
    descriptorPhase: string
    descriptorValue?: string | undefined
    descriptorWritePhase: string
    deviceQueryPhase: string
    deviceCount?: number | undefined
    devicePeer?: boolean | undefined
    deviceKind?: string | undefined
    adoptPhase: string
    platformAdoptPhase: string
    platformAdoptMatches?: boolean | undefined
    autoPhase: string
    bondPhase?: string | undefined
  }
  timeoutText: string
  filterText: string
  gattTarget: string
  gattMatch: string
  gattProps: string
  gattReads: number
  gattReadTotal: number
  mtuQueryTotal: number
  phyQueryTotal?: number | undefined
  descriptorReadTotal: number
  failureText?: string | undefined
}

export function scanDisplayFacts(
  filter: ReturnType<typeof parseScanFilter>,
  resolution: { status: GattTargetStatus; matches: number; entry?: { properties: GattPropertiesLike } | undefined },
  run: Readonly<ScanActivity> | undefined,
  gattReads: number,
) {
  return {
    filterError: filter.error,
    filterSummary: filter.uuids.length === 0
      ? 'Filter: none (unfiltered scan)' : `Filter: ${filter.uuids.join(', ')}`,
    gattTargetStatus: resolution.status,
    gattTargetMatches: resolution.matches,
    gattTargetProperties: resolution.entry ? gattPropertyFlags(resolution.entry) : RUN_STATUS_NONE,
    gattReads,
    gattReadTotal: run?.readTotal ?? 0,
    mtuQueryTotal: run?.mtuQueryTotal ?? 0,
    phyQueryTotal: run?.phyQueryTotal ?? 0,
    descriptorReadTotal: run?.descriptorReadTotal ?? 0,
  }
}

/** Derive the machine surface from the same render facts as the panels. */
export function workbenchRunStatus(
  state: string, page: string,
  scan: ReturnType<typeof scanDisplayFacts> & {
    view: SceneScanView<unknown, string>; timeoutText: string; filterText: string; gattTarget: string
  },
): string {
  const { view } = scan
  return encodeRunStatus(runStatusFacts({
    state, page, view, timeoutText: scan.timeoutText, filterText: scan.filterText,
    gattTarget: scan.gattTarget, gattMatch: scan.gattTargetStatus, gattProps: scan.gattTargetProperties,
    gattReads: scan.gattReads, gattReadTotal: scan.gattReadTotal, mtuQueryTotal: scan.mtuQueryTotal,
    phyQueryTotal: scan.phyQueryTotal, descriptorReadTotal: scan.descriptorReadTotal,
    // A failed connect is reported only by the scan/link lane, so it leads.
    failureText: view.error ?? view.notifyError ?? view.gattError,
  }))
}

export function runStatusFacts(input: RunStatusInput): RunStatusFacts {
  const { view } = input
  const filter = parseScanFilter(input.filterText)
  const timeout = /^[0-9]+$/.test(input.timeoutText.trim())
    ? input.timeoutText.trim()
    : RUN_STATUS_UNKNOWN
  const declared = input.gattTarget.trim().toLowerCase()
  return {
    state: input.state,
    page: input.page,
    scan: view.phase,
    link: view.link,
    linkEnd: view.linkEnd,
    gatt: view.gattPhase,
    notify: view.notifyPhase,
    scanTotal: view.total,
    notifyTotal: view.notifyTotal,
    notifyMode: view.notifyMode
      ?? (view.notifyPhase === 'none' ? RUN_STATUS_NONE : RUN_STATUS_UNKNOWN),
    gattRead: view.gattRead,
    gattReads: input.gattReads,
    gattReadTotal: input.gattReadTotal,
    mtu: view.mtuPhase,
    mtuWrites: view.mtuValue ?? RUN_STATUS_NONE,
    mtuQueryTotal: input.mtuQueryTotal,
    mtuRequest: view.mtuRequestPhase,
    phy: view.phyPhase ?? RUN_STATUS_NONE,
    phyValue: view.phyValue ?? RUN_STATUS_NONE,
    phyQueryTotal: input.phyQueryTotal ?? 0,
    phyRequest: view.phyRequestPhase ?? RUN_STATUS_NONE,
    priority: view.priorityPhase,
    refresh: view.refreshPhase,
    descriptor: view.descriptorPhase,
    descriptorValue: view.descriptorValue ?? RUN_STATUS_NONE,
    descriptorWrite: view.descriptorWritePhase,
    descriptorReadTotal: input.descriptorReadTotal,
    devices: view.deviceQueryPhase,
    devicesCount: view.deviceCount ?? RUN_STATUS_NONE,
    devicesPeer: view.devicePeer === undefined
      ? RUN_STATUS_NONE
      : view.devicePeer ? 'yes' : 'no',
    devicesKind: view.deviceKind ?? RUN_STATUS_NONE,
    adopt: view.adoptPhase,
    platformAdopt: view.platformAdoptPhase,
    platformAdoptMatches: view.platformAdoptMatches === undefined
      ? RUN_STATUS_NONE
      : view.platformAdoptMatches ? 'yes' : 'no',
    auto: view.autoPhase,
    bond: view.bondPhase ?? RUN_STATUS_NONE,
    scanTimeout: timeout,
    scanFilter: filter.error !== undefined
      ? RUN_STATUS_UNKNOWN
      : filter.uuids.length === 0 ? RUN_STATUS_NONE : filter.uuids.join(','),
    gattTarget: declared === '' ? RUN_STATUS_NONE : declared,
    gattMatch: input.gattMatch,
    gattProps: input.gattProps,
    failure: failureIdentity(input.failureText ?? ''),
  }
}
