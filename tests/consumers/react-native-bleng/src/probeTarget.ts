import { CANONICAL_UUID } from '@blengine/scene-contract'
import type { HarnessPlan } from './sceneRunner'

export type ProbeTarget = { nameA: string; readUuid: string; expectedHex: string }
export type DualProbeTarget = ProbeTarget & { nameB: string }

// Both probe grammars require open first. Check the whole plan before creating a Central.
export function parseProbeTarget(plan: HarnessPlan): ProbeTarget | DualProbeTarget {
  const [open, ...later] = plan.steps
  if ('target' in plan || later.some(step => 'target' in step)) {
    throw new Error('probe target is only allowed on open')
  }
  const raw = open.target
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
    throw new Error('open requires a probe target object')
  }
  const { nameA, readUuid, expectedHex } = raw
  if (typeof nameA !== 'string' || !nameA.trim()) throw new Error('invalid probe target nameA')
  if (typeof readUuid !== 'string' || !CANONICAL_UUID.test(readUuid.toLowerCase())) {
    throw new Error('invalid probe target readUuid')
  }
  if (typeof expectedHex !== 'string' || !/^(?:[0-9a-fA-F]{2})+$/.test(expectedHex)) {
    throw new Error('invalid probe target expectedHex')
  }
  const target = { nameA, readUuid: readUuid.toLowerCase(), expectedHex: expectedHex.toLowerCase() }
  if (open.op === 'systemProbe') {
    if (Object.keys(raw).length !== 3) throw new Error('unexpected system probe target field')
    return target
  }
  if (Object.keys(raw).length !== 4 || !('nameB' in raw) || typeof raw.nameB !== 'string' ||
      !raw.nameB.trim() || raw.nameB.trim() === nameA.trim()) {
    throw new Error('dual probe target requires two distinct names and no extra fields')
  }
  return { ...target, nameB: raw.nameB }
}
