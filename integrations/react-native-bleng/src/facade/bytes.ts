import { BlengOperationError } from '../operation'

/** Returns true for same-realm or cross-realm `ArrayBuffer` instances. */
function isArrayBuffer(value: unknown): value is ArrayBuffer {
  return (
    value instanceof ArrayBuffer ||
    Object.prototype.toString.call(value) === '[object ArrayBuffer]'
  )
}

/** Returns true for a strict byte buffer (`Uint8Array` or `ArrayBuffer`, including cross-realm). */
export function isStrictByteBuffer(value: unknown): value is Uint8Array | ArrayBuffer {
  return value instanceof Uint8Array || isArrayBuffer(value) || ArrayBuffer.isView(value)
}

/**
 * Validates and copies a strict byte payload for GATT characteristic/descriptor writes.
 *
 * Rejects non-byte inputs (strings, numbers, plain objects, arrays) instead of silently coercing
 * them into zero-filled or empty radio writes.
 */
export function requireWriteBytes(value: unknown): ArrayBuffer {
  if (!isStrictByteBuffer(value)) {
    throw new BlengOperationError({
      domain: 'input',
      code: 'invalid_value',
      message: 'write value must be a Uint8Array or ArrayBuffer',
    })
  }
  return copyByteArray(value)
}

/**
 * Validates and copies scan filter byte payloads (`Uint8Array`, `ArrayBuffer`, `ArrayBufferView`,
 * or an explicit array of integer byte values in `[0..255]`).
 */
export function requireFilterBytes(value: unknown, field: string): ArrayBuffer {
  if (isStrictByteBuffer(value)) {
    return copyByteArray(value)
  }
  if (Array.isArray(value)) {
    const out = new Uint8Array(value.length)
    for (let i = 0; i < value.length; i += 1) {
      const element = value[i]
      if (typeof element !== 'number' || !Number.isInteger(element) || element < 0 || element > 255) {
        throw new BlengOperationError({
          domain: 'input',
          code: 'invalid_scan_options',
          message: `${field}[${i}] must be an integer byte in 0..255`,
        })
      }
      out[i] = element
    }
    return out.buffer
  }
  throw new BlengOperationError({
    domain: 'input',
    code: 'invalid_scan_options',
    message: `${field} must be an ArrayBuffer, typed array, or byte array`,
  })
}

/**
 * Own a fresh `ArrayBuffer` copy of native bytes.
 *
 * The generated surface is `ArrayBuffer` today and `Uint8Array` in some ubrn outputs; both are
 * accepted, and a typed-array view is copied over exactly its `byteOffset..byteLength` window.
 * Nothing returned here aliases the caller's or native's memory.
 */
export function copyByteArray(value: ArrayBuffer | ArrayBufferView | ArrayLike<number>): ArrayBuffer {
  if (value instanceof ArrayBuffer) {
    return value.slice(0)
  }
  if (Object.prototype.toString.call(value) === '[object ArrayBuffer]') {
    const view = new Uint8Array(value as unknown as ArrayBuffer)
    const copy = new Uint8Array(view.length)
    copy.set(view)
    return copy.buffer
  }
  if (ArrayBuffer.isView(value)) {
    const bytes = new Uint8Array(value.buffer, value.byteOffset, value.byteLength)
    const copy = new Uint8Array(bytes.length)
    copy.set(bytes)
    return copy.buffer
  }
  return Uint8Array.from(value).buffer
}

/** Own a fresh `Uint8Array` copy of native bytes. */
export function copyUint8Array(value: ArrayBuffer | ArrayBufferView | ArrayLike<number>): Uint8Array {
  return new Uint8Array(copyByteArray(value))
}
