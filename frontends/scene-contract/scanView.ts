import { CCCD_UUID } from './scanFilter'

export type Phase = 'idle' | 'accepted' | 'starting' | 'running' | 'stopPending' | 'stopped'
  | 'failed' | 'ended' | 'ownerClosed'
export type Link = 'none' | 'connecting' | 'connected' | 'disconnecting' | 'disconnected'
export type GattPhase = 'none' | 'discovering' | 'ready' | 'failed'
export type GattRead = 'none' | 'waiting' | 'cancelled' | 'done' | 'failed'
/** A lost watch or failed disable proves neither subscription nor termination. */
export type NotifyPhase = 'none' | 'enabling' | 'subscribed' | 'unverified' | 'ended' | 'failed'
/** Unsupported is a platform answer, distinct from a timeout or other failure. */
export type LinkFact = 'none' | 'pending' | 'done' | 'unsupported' | 'failed'
export type DescriptorPhase = 'none' | 'done' | 'absent' | 'failed'
export type DescriptorWritePhase = 'none' | 'done' | 'unsupported' | 'failed'
export type BondPhase = 'none' | 'creating' | 'bonded' | 'removing' | 'removed' | 'unsupported' | 'failed'
export type DeviceKind = 'connected' | 'bonded' | 'companion'

/** Only the host can interpret its bounded topology and its native end vocabulary. */
export interface SceneScanView<Gatt, EndReason extends string> {
  phase: Phase
  link: Link
  linkEnd: 'none' | EndReason
  gattPhase: GattPhase
  gatt?: Gatt | undefined
  gattError?: string | undefined
  gattResult?: string | undefined
  gattRead: GattRead
  gattCancel?: string | undefined
  rssi?: number | undefined
  rssiError?: string | undefined
  notifyPhase: NotifyPhase
  notifyMode?: 'notification' | 'indication' | undefined
  notifyError?: string | undefined
  notifyTotal: number
  notifySamples: string[]
  mtuPhase: LinkFact
  mtuValue?: string | undefined
  mtuRequestPhase: LinkFact
  phyPhase: LinkFact
  phyValue?: string | undefined
  phyRequestPhase: LinkFact
  priorityPhase: LinkFact
  refreshPhase: LinkFact
  descriptorPhase: DescriptorPhase
  descriptorValue?: string | undefined
  descriptorWritePhase: DescriptorWritePhase
  deviceQueryPhase: LinkFact
  deviceCount?: number | undefined
  devicePeer?: boolean | undefined
  deviceKind?: DeviceKind | undefined
  /** Opaque owner-scoped lookup data, never rendered as status or evidence. */
  deviceKeys?: string[] | undefined
  devicePlatforms?: Record<string, string> | undefined
  platformAdoptPhase: LinkFact
  platformAdoptMatches?: boolean | undefined
  adoptPhase: LinkFact
  autoPhase: LinkFact
  bondPhase: BondPhase
  accepted: boolean
  retained: boolean
  total: number
  samples: string[]
  error?: string | undefined
  ended?: string | undefined
}

// Common patches can withdraw a topology, but cannot install a host capability or end reason.
export type ScanPatch = Partial<SceneScanView<never, never>>

/** Replace the pair on each edit: returning to the same UUIDs is a new selection. */
export function initialGattTargets() {
  return { gattTarget: '', descriptorTarget: CCCD_UUID }
}

export const EMPTY_DESCRIPTOR_FACTS = {
  descriptorPhase: 'none', descriptorValue: undefined, descriptorWritePhase: 'none',
} as const

function freshLinkFacts() {
  return {
    gattPhase: 'none', gatt: undefined, gattError: undefined, gattResult: undefined,
    gattRead: 'none', gattCancel: undefined, rssi: undefined, rssiError: undefined,
    notifyPhase: 'none', notifyMode: undefined, notifyError: undefined,
    notifySamples: [] as string[], notifyTotal: 0,
    mtuPhase: 'none', mtuValue: undefined, mtuRequestPhase: 'none',
    phyPhase: 'none', phyValue: undefined, phyRequestPhase: 'none',
    priorityPhase: 'none', refreshPhase: 'none',
    ...EMPTY_DESCRIPTOR_FACTS,
    bondPhase: 'none',
  } as const
}

export function emptyScanView<Gatt = never, EndReason extends string = never>(): SceneScanView<Gatt, EndReason> {
  return {
    ...freshLinkFacts(),
    phase: 'idle', link: 'none', linkEnd: 'none', accepted: false, retained: false,
    total: 0, samples: [], deviceQueryPhase: 'none', adoptPhase: 'none',
    platformAdoptPhase: 'none', autoPhase: 'none',
  }
}

/** A new connection replaces link facts, not the run's samples or owner inventory. */
export function connectedLinkPatch(auto: boolean): ScanPatch {
  return {
    ...freshLinkFacts(),
    ...(auto ? { autoPhase: 'done' } : {}),
    link: 'connected', linkEnd: 'none', error: undefined,
  }
}

export function withdrawnGattPatch(discovering: boolean, subscribed: boolean, lost?: string): ScanPatch {
  return {
    gatt: undefined, gattPhase: discovering ? 'discovering' : lost === undefined ? 'none' : 'failed',
    gattError: lost, gattRead: 'none',
    ...EMPTY_DESCRIPTOR_FACTS,
    ...(subscribed && lost !== undefined ? { notifyPhase: 'unverified' } : {}),
    ...(subscribed && lost === undefined ? { notifyPhase: 'ended', notifyError: undefined } : {}),
  }
}

const settled = (fact: LinkFact): LinkFact => fact === 'pending' ? 'none' : fact

function settledLinkFacts(view: SceneScanView<unknown, string>): ScanPatch {
  return {
    gatt: undefined, gattPhase: 'none',
    mtuPhase: settled(view.mtuPhase), mtuRequestPhase: settled(view.mtuRequestPhase),
    phyPhase: settled(view.phyPhase), phyRequestPhase: settled(view.phyRequestPhase),
    priorityPhase: settled(view.priorityPhase), refreshPhase: settled(view.refreshPhase),
    bondPhase: view.bondPhase === 'creating' || view.bondPhase === 'removing' ? 'none' : view.bondPhase,
  }
}

export function linkEndedView<Gatt, EndReason extends string>(
  view: SceneScanView<Gatt, EndReason>, reason: EndReason, subscribed: boolean, failure?: string,
): SceneScanView<Gatt, EndReason> {
  return {
    ...view, ...settledLinkFacts(view),
    link: 'disconnected', linkEnd: reason, gattRead: 'none',
    ...(subscribed ? { notifyPhase: 'ended', notifyError: undefined } : {}),
    ...(failure === undefined ? {} : { error: failure }),
  }
}

/** Owner retirement isn't a disconnect receipt. Preserve a real end, and settled evidence. */
export function ownerClosedView<Gatt, EndReason extends string>(
  view: SceneScanView<Gatt, EndReason>, hadRun: boolean,
): SceneScanView<Gatt, EndReason> {
  return {
    ...view, ...settledLinkFacts(view),
    ...(hadRun ? { phase: 'ownerClosed', retained: false } : {}),
    link: view.link === 'disconnected' ? 'disconnected' : 'none',
    gattRead: view.gattRead === 'waiting' ? 'none' : view.gattRead,
    notifyPhase: view.notifyPhase === 'subscribed' || view.notifyPhase === 'enabling' ? 'none' : view.notifyPhase,
    deviceQueryPhase: settled(view.deviceQueryPhase), adoptPhase: settled(view.adoptPhase),
    platformAdoptPhase: settled(view.platformAdoptPhase), autoPhase: settled(view.autoPhase),
  }
}
