/**
 * The run's own action ledger, as machine data, shared by both React Native and Tauri
 * formal RF scene harnesses.
 *
 * ```text
 * omitted=0
 * 1|start|succeeded|
 * 2|begin-scan|succeeded|
 * 3|notify-pull|succeeded|ended: disabled
 * ```
 *
 * The decoder is `tools/rf/action_ledger.py`.
 */

import { EVIDENCE_LIMIT } from './scanFilter'

export type SessionState =
  | 'idle'
  | 'starting'
  | 'started'
  | 'closing'
  | 'closed'
  | 'closedWithError'
  | 'failed'

export type WorkbenchPage = 'Tests' | 'Current run' | 'Probe' | 'Evidence'

export const WORKBENCH_PAGES = [
  ['tests', 'Tests'],
  ['current', 'Current run'],
  ['probe', 'Probe'],
  ['evidence', 'Evidence'],
] as const

export type ActionResult = 'pending' | 'succeeded' | 'failed'

export type ScanAction =
  | 'begin-scan'
  | 'scan-start-wait'
  | 'scan-pull'
  | 'scan-stop'
  | 'scan-cancel-start'
  | 'scan-cancel-stop'
  | 'connect'
  | 'connect-wait'
  | 'cancel-connect'
  | 'disconnect'
  | 'disconnect-wait'
  | 'gatt-discover'
  | 'gatt-discover-wait'
  | 'gatt-read'
  | 'gatt-read-wait'
  | 'gatt-read-cancel'
  | 'gatt-write'
  | 'gatt-write-wait'
  | 'gatt-write-no-response'
  | 'gatt-write-no-response-wait'
  | 'rssi'
  | 'notify-enable'
  | 'notify-enable-wait'
  | 'notify-pull'
  | 'notify-disable'
  | 'notify-disable-wait'
  | 'mtu-query'
  | 'mtu-query-wait'
  | 'mtu-request'
  | 'mtu-request-wait'
  | 'phy-query'
  | 'phy-query-wait'
  | 'phy-request'
  | 'phy-request-wait'
  | 'priority'
  | 'priority-wait'
  | 'refresh'
  | 'refresh-wait'
  | 'descriptor-read'
  | 'descriptor-read-wait'
  | 'descriptor-write'
  | 'descriptor-write-wait'
  | 'devices-query'
  | 'devices-query-wait'
  | 'adopt'
  | 'adopt-platform'
  | 'adopt-platform-wait'
  | 'auto-connect'
  | 'auto-connect-wait'
  | 'create-bond'
  | 'create-bond-wait'
  | 'remove-bond'
  | 'remove-bond-wait'

export type LedgerAction = 'start' | 'close' | ScanAction

export interface ActionLedgerEntry {
  sequence: number
  action: string
  result: string
  error?: string | undefined
}

export interface SceneEvidence<Snapshot> {
  run: number
  entries: ActionLedgerEntry[]
  omitted: number
  snapshot?: Snapshot | undefined
}

export function recordAction<Snapshot>(
  previous: SceneEvidence<Snapshot> | undefined, run: number, sequence: number, action: LedgerAction,
): SceneEvidence<Snapshot> {
  const current = previous?.run === run ? previous : { run, entries: [], omitted: 0 }
  const entries = [...current.entries, { sequence, action, result: 'pending' }]
  return {
    ...current,
    entries: entries.slice(-EVIDENCE_LIMIT),
    omitted: current.omitted + Math.max(0, entries.length - EVIDENCE_LIMIT),
  }
}

export function settleAction<Snapshot>(
  current: SceneEvidence<Snapshot>, sequence: number, result: ActionResult, error?: string,
): SceneEvidence<Snapshot> {
  return {
    ...current,
    entries: current.entries.map(entry => entry.sequence === sequence ? { ...entry, result, error } : entry),
  }
}

const SEPARATOR = '|'
const HEADER = 'omitted='

const field = (value: string): string => value.replace(/[|\r\n]+/g, ' ').trim()

export function encodeActionLedger(
  entries: readonly ActionLedgerEntry[],
  omitted: number,
): string {
  const lines = [`${HEADER}${Math.max(0, Math.trunc(omitted))}`]
  for (const entry of entries) {
    lines.push(
      [
        String(entry.sequence),
        field(entry.action),
        field(entry.result),
        field(entry.error ?? ''),
      ].join(SEPARATOR),
    )
  }
  return lines.join('\n')
}
