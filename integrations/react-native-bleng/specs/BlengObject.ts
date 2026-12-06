/**
 * The lifecycle surface every owner-created capability exposes, independent of the bridge.
 *
 * It used to come from Nitro's `HybridObject`. Keeping it as a plain interface means the public
 * types no longer depend on a code generator, while the shape integrators already use is unchanged.
 */
export interface BlengObject {
  /** The capability's native identity, for diagnostics only. */
  readonly name: string
  /** Releases this capability. It never stops native work another capability owns. */
  dispose(): void
  toString(): string
  /** Identity comparison, as the bridge base type promised. */
  equals(other: unknown): boolean
}
