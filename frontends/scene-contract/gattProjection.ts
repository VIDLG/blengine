export const GATT_ADDRESSABLE_LIMIT = 64
export const GATT_DESCRIPTOR_LIMIT = 8

export type GattTargetStatus = 'none' | 'invalid' | 'ambiguous' | 'one'

export interface GattPropertiesLike {
  readable: boolean
  writableWithResponse: boolean
  writableWithoutResponse: boolean
  notifiable: boolean
  indicatable: boolean
}

export interface GattAddressableLike {
  uuid: string
  properties: GattPropertiesLike
}

/**
 * Retain a bounded subset of discovered characteristics, spending budget round-robin across
 * services so later application services are represented even when standard services appear first.
 */
export function retainGattCharacteristicsRoundRobin<S, C, E>(
  discovered: ReadonlyArray<{ service: S; characteristics: readonly C[] }>,
  limit: number,
  buildEntry: (serviceIndex: number, characteristicIndex: number, characteristic: C) => E,
): {
  retained: E[][]
  characteristics: number
  omitted: number
  addressable: E[]
} {
  const characteristics = discovered.reduce(
    (total, entry) => total + entry.characteristics.length,
    0,
  )
  const retained: E[][] = discovered.map(() => [])
  let retainedCount = 0
  const deepest = discovered.reduce(
    (depth, entry) => Math.max(depth, entry.characteristics.length),
    0,
  )
  for (let index = 0; index < deepest && retainedCount < limit; index += 1) {
    for (let serviceIndex = 0; serviceIndex < discovered.length; serviceIndex += 1) {
      if (retainedCount >= limit) break
      const entry = discovered[serviceIndex]
      if (entry === undefined) continue
      const characteristic = entry.characteristics[index]
      if (characteristic === undefined) continue
      retained[serviceIndex]!.push(buildEntry(serviceIndex, index, characteristic))
      retainedCount += 1
    }
  }
  return {
    retained,
    characteristics,
    omitted: characteristics - retainedCount,
    addressable: retained.flat(),
  }
}

/**
 * Resolve a declared characteristic UUID against a bounded topology.
 *
 * Exactly one match is an answer; zero matches, unparsable UUIDs, and duplicates are refusals.
 */
export function resolveDeclaredGattTarget<E extends { uuid: string }>(
  addressable: readonly E[] | undefined,
  declared: string,
): { status: GattTargetStatus; entry?: E | undefined; matches: number } {
  const target = declared.trim().toLowerCase()
  if (target === '') return { status: 'none', matches: 0 }
  if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(target)) {
    return { status: 'invalid', matches: 0 }
  }
  const matches = (addressable ?? []).filter(entry => entry.uuid.toLowerCase() === target)
  if (matches.length === 0) return { status: 'none', matches: 0 }
  if (matches.length > 1) return { status: 'ambiguous', matches: matches.length }
  return { status: 'one', entry: matches[0], matches: 1 }
}

/** Platform-reported characteristic capabilities in a stable machine-readable order. */
export function gattPropertyFlags(entry: { properties: GattPropertiesLike }): string {
  const { properties } = entry
  return (
    [
      properties.readable ? 'read' : undefined,
      properties.writableWithResponse ? 'write' : undefined,
      properties.writableWithoutResponse ? 'writeNoResponse' : undefined,
      properties.notifiable ? 'notify' : undefined,
      properties.indicatable ? 'indicate' : undefined,
    ]
      .filter((flag): flag is string => flag !== undefined)
      .join(',') || 'none'
  )
}

/** One-line evidence text: UUID plus platform-reported properties in a fixed order. */
export function gattCharacteristicText(entry: GattAddressableLike): string {
  return `${entry.uuid} [${gattPropertyFlags(entry)}]`
}

const SHORT_UUID_16_HEX = /^[0-9a-f]{4}$/
const SHORT_UUID_32_HEX = /^[0-9a-f]{8}$/

/**
 * Normalizes a descriptor target string, expanding 16-bit and 32-bit Bluetooth SIG short UUIDs
 * (e.g. `2902`, `00002902`) to their canonical 128-bit lowercase form.
 */
export function normalizeDescriptorTarget(raw: string, fallback: string): string {
  const target = (raw.trim() || fallback).toLowerCase()
  if (SHORT_UUID_16_HEX.test(target)) {
    return `0000${target}-0000-1000-8000-00805f9b34fb`
  }
  if (SHORT_UUID_32_HEX.test(target)) {
    return `${target}-0000-1000-8000-00805f9b34fb`
  }
  return target
}

/** Matches a discovered descriptor UUID against a user/plan descriptor target string. */
export function matchesDescriptorUuid(
  candidateUuid: string,
  rawTarget: string,
  fallback: string,
): boolean {
  const target = normalizeDescriptorTarget(rawTarget, fallback)
  if (target === '') return false
  const candidate = normalizeDescriptorTarget(candidateUuid, '')
  return candidate === target
}

/** Returns true when `rawTarget` addresses the Bluetooth SIG CCCD (`0x2902`). */
export function isCccdDescriptorTarget(rawTarget: string, cccdUuid: string): boolean {
  const canonicalCccd = normalizeDescriptorTarget(cccdUuid, '')
  if (canonicalCccd === '') return false
  return normalizeDescriptorTarget(rawTarget, canonicalCccd) === canonicalCccd
}

/** Echo the bytes actually read from the CCCD. Other descriptors use the declared UTF-8 text. */
export function descriptorWriteBytes(
  isCccd: boolean, lastValue: string | undefined, text: string | undefined,
): Uint8Array | undefined {
  if (!isCccd) return text ? new TextEncoder().encode(text) : undefined
  if (lastValue === undefined) return undefined
  return new Uint8Array(lastValue.match(/.{2}/g)?.map(pair => Number.parseInt(pair, 16)) ?? [])
}
