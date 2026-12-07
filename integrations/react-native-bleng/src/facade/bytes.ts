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
