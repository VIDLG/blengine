import { formatFailureText, isNotSupportedCode, type FailureDetailsLike } from './scanFilter'
import type { DeviceKind, Phase, ScanPatch, SceneScanView } from './scanView'

export function observationTimeout(text: string): number {
  const value = /^\d+$/.test(text) ? Number(text) : NaN
  return Number.isSafeInteger(value) && value > 0 ? value : NaN
}

export function scanEndPatch(reason: string, failure?: FailureDetailsLike): ScanPatch {
  const error = failure ? formatFailureText(failure)
    : reason === 'failed' ? 'Scan ended: failed (no failure details reported)' : undefined
  return {
    phase: reason === 'ownerClosed' ? 'ownerClosed' : error !== undefined ? 'failed'
      : reason === 'requested' ? 'stopped' : 'ended',
    ended: reason, error, retained: false,
  }
}

/** An idle wait doesn't terminate a running scan or supersede a pending stop. */
export function scanPullFailure(phase: Phase, stopPending: boolean, timedOut: boolean, error: string): ScanPatch {
  return { phase: stopPending ? 'stopPending' : timedOut && phase === 'running' ? 'running' : 'failed', error }
}

const appendSample = (samples: string[], sample: string) => [...samples, sample].slice(-8)

export function advertisementView<Gatt, EndReason extends string>(
  view: SceneScanView<Gatt, EndReason>, sample: string,
): SceneScanView<Gatt, EndReason> {
  return {
    ...view, total: view.total + 1, samples: appendSample(view.samples, sample),
    ...(view.phase === 'running' ? { error: undefined } : {}),
  }
}

export function notificationView<Gatt, EndReason extends string>(
  view: SceneScanView<Gatt, EndReason>, sample: string, reverified: boolean,
): SceneScanView<Gatt, EndReason> {
  return {
    ...view, notifyTotal: view.notifyTotal + 1, notifySamples: appendSample(view.notifySamples, sample),
    notifyError: undefined, ...(reverified ? { notifyPhase: 'subscribed' } : {}),
  }
}

/** A replacement inventory revokes both lookup paths and the answers based on the old list. */
export function inventoryPendingPatch(kind: DeviceKind): ScanPatch {
  return {
    deviceQueryPhase: 'pending', deviceKind: kind, deviceCount: undefined, devicePeer: undefined,
    deviceKeys: undefined, devicePlatforms: undefined, adoptPhase: 'none',
    platformAdoptPhase: 'none', platformAdoptMatches: undefined, error: undefined,
  }
}

export function inventoryResultPatch(
  devices: readonly { key: string; platformId?: string | null | undefined }[], peerKey: string | undefined,
): ScanPatch {
  const keys = devices.map(device => device.key)
  const platforms: Record<string, string> = Object.create(null)
  for (const { key, platformId } of devices) {
    if (platformId != null) platforms[key] = platformId
  }
  return {
    deviceQueryPhase: 'done', deviceCount: keys.length, deviceKeys: keys, devicePlatforms: platforms,
    devicePeer: peerKey === undefined ? undefined : keys.includes(peerKey),
  }
}

export const LINK_FACT_FIELDS = {
  'mtu-query': 'mtuPhase', 'mtu-request': 'mtuRequestPhase',
  'phy-query': 'phyPhase', 'phy-request': 'phyRequestPhase',
  priority: 'priorityPhase', refresh: 'refreshPhase',
} as const
export type LinkFactAction = keyof typeof LINK_FACT_FIELDS

export function linkFactFailure(action: LinkFactAction, detail: string, code?: string): ScanPatch {
  return { [LINK_FACT_FIELDS[action]]: isNotSupportedCode(code) ? 'unsupported' : 'failed', error: detail }
}

/** Both platforms may report write limits without exposing a negotiated MTU. */
export function mtuResultPatch(info: {
  maximumWriteWithResponse?: number | null | undefined
  maximumWriteWithoutResponse?: number | null | undefined
}): ScanPatch {
  const withResponse = info?.maximumWriteWithResponse
  const withoutResponse = info?.maximumWriteWithoutResponse
  if (withResponse == null && withoutResponse == null) return {}
  return { mtuValue: `${withResponse ?? 'none'}/${withoutResponse ?? 'none'}` }
}

export function phyResultPatch(info: { txPhy: string; rxPhy: string }): ScanPatch {
  return { phyValue: `${info.txPhy}/${info.rxPhy}` }
}
