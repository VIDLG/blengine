/**
 * Pure TypeScript constants and formatting helpers shared by the React Native and Tauri
 * scene harnesses.
 */

export const CANONICAL_UUID =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/

/** Standard Bluetooth SIG Client Characteristic Configuration Descriptor UUID. */
export const CCCD_UUID = '00002902-0000-1000-8000-00805f9b34fb'

/** Standard Bluetooth SIG Characteristic User Description Descriptor UUID. */
export const CUD_UUID = '00002901-0000-1000-8000-00805f9b34fb'

/** Observation timeout default restored on every new session. */
export const DEFAULT_OBSERVATION_TIMEOUT_TEXT = '5000'

/** Default hex write payload restored on every new session. */
export const DEFAULT_WRITE_TEXT = '01'

/** MTU requested by the link-facts probe. */
export const EXPECTED_MTU = 247

/** Bounded UI evidence window matching `tools/rf/action_ledger.py`. */
export const EVIDENCE_LIMIT = 48

export const CANCELLED_CODE = 'bleng.cancelled'
export const OBSERVATION_TIMEOUT_CODE = 'bleng.timeout'
export const NOT_SUPPORTED_SUFFIX = '.not_supported'

export interface FailureDetailsLike {
  readonly domain: string
  readonly code: string
  readonly message: string
  readonly platform?: {
    readonly platform: string
    readonly code?: string | null | undefined
    readonly name?: string | null | undefined
    readonly message?: string | null | undefined
  } | null | undefined
}

export function isNotSupportedCode(code: string | undefined): boolean {
  return (
    code !== undefined &&
    (code === 'not_supported' || code.endsWith(NOT_SUPPORTED_SUFFIX))
  )
}

/**
 * Format a structured failure into the canonical single-line string parsed by
 * `runStatus.ts` (`failureIdentity`) and recorded in `action-ledger`.
 */
export function formatFailureText(failure: FailureDetailsLike): string {
  const platform = failure.platform
  if (!platform) {
    return `${failure.domain}/${failure.code}: ${failure.message}`
  }
  const code =
    platform.code === undefined || platform.code === null ? '' : `/${platform.code}`
  const name =
    platform.name === undefined || platform.name === null ? '' : ` ${platform.name}`
  const message =
    platform.message === undefined || platform.message === null
      ? ''
      : `: ${platform.message}`
  return `${failure.domain}/${failure.code}: ${failure.message} [${platform.platform}${code}${name}${message}]`
}

/**
 * Parse the manual scan filter: comma-separated 128-bit UUIDs, or nothing.
 */
export function parseScanFilter(text: string): {
  uuids: string[]
  error?: string | undefined
} {
  const items = text
    .split(',')
    .map(item => item.trim().toLowerCase())
    .filter(Boolean)
  for (const item of items) {
    if (!CANONICAL_UUID.test(item)) {
      return { uuids: [], error: `Not a full 128-bit UUID: ${item.slice(0, 40)}` }
    }
  }
  return { uuids: [...new Set(items)] }
}

/** Format raw bytes as `<len> bytes [<hex prefix>]`, matching RN's `binary()`. */
export function formatBinaryBytes(bytes: Uint8Array): string {
  const prefix = Array.from(bytes.subarray(0, Math.min(16, bytes.byteLength)), byte =>
    byte.toString(16).padStart(2, '0'),
  ).join(' ')
  return `${bytes.byteLength} bytes [${prefix}${bytes.byteLength > 16 ? ' …' : ''}]`
}

/** Format raw bytes as lowercase hex without separators (e.g. `0100`). */
export function formatPlainHex(bytes: Uint8Array): string {
  return Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('')
}

/** Parse whitespace/colon/dash-separated hex bytes (or empty string -> 0 bytes). */
export function parseHexPayload(text: string): Uint8Array | undefined {
  const cleaned = text.replace(/[\s:-]+/g, '').trim()
  if (cleaned === '') return new Uint8Array(0)
  if (cleaned.length % 2 !== 0 || !/^[0-9a-fA-F]+$/.test(cleaned)) {
    return undefined
  }
  const out = new Uint8Array(cleaned.length / 2)
  for (let i = 0; i < out.length; i += 1) {
    out[i] = Number.parseInt(cleaned.slice(i * 2, i * 2 + 2), 16)
  }
  return out
}

export interface AdvertisementSummaryInput {
  readonly localName?: string | null | undefined
  readonly rssi?: number | null | undefined
  readonly connectable?: boolean | null | undefined
  readonly services: readonly string[]
  readonly manufacturerData?: readonly {
    readonly companyId: number
    readonly payload: Uint8Array
  }[] | null | undefined
  readonly serviceData?: readonly {
    readonly serviceUuid: string
    readonly payload: Uint8Array
  }[] | null | undefined
}

function formatLimitedList(values: readonly string[], limit: number): string {
  const head = values.slice(0, limit).map(value => value.slice(0, 160)).join(', ') || 'none'
  return `${head}${values.length > limit ? ` (+${values.length - limit} omitted)` : ''}`
}

/**
 * Format one advertisement observation into the bounded multi-line summary shared by
 * React Native and Tauri scene harnesses.
 */
export function formatAdvertisementSummary(input: AdvertisementSummaryInput): string {
  const mfg = input.manufacturerData ?? []
  const svc = input.serviceData ?? []
  const manufacturers = mfg
    .slice(0, 4)
    .map(item => `company=${item.companyId}: ${formatBinaryBytes(item.payload)}`)
  const serviceData = svc
    .slice(0, 4)
    .map(item => `service=${item.serviceUuid.slice(0, 160)}: ${formatBinaryBytes(item.payload)}`)
  const name =
    input.localName === null || input.localName === undefined
      ? 'not reported'
      : JSON.stringify(input.localName.slice(0, 160))
  const rssi = input.rssi ?? 'not reported'
  const connectable =
    input.connectable === null || input.connectable === undefined
      ? 'not reported'
      : String(input.connectable)
  return (
    `name=${name}; rssi=${rssi}; connectable=${connectable}\n` +
    `services=${formatLimitedList(input.services, 8)}\n` +
    `manufacturer=${manufacturers.join(', ') || 'none'}${mfg.length > 4 ? ' (more omitted)' : ''}\n` +
    `service data=${serviceData.join(', ') || 'none'}${svc.length > 4 ? ' (more omitted)' : ''}`
  )
}
