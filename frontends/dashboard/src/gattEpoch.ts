/** One high-water mark per live link. An invalidated session stays retired until rediscovery. */
export interface GattEpoch {
  gattSession: string | null;
  invalidatedThrough?: string;
  /** Observation failed. Only existing subscription control is still usable. */
  unverifiedSession?: string;
}

export function invalidateGatt(epoch: GattEpoch): GattEpoch {
  return {
    gattSession: null,
    invalidatedThrough: epoch.gattSession ?? epoch.unverifiedSession ?? epoch.invalidatedThrough ?? "0",
  };
}

/** Resource ids are nonzero decimal u64 strings. Compare without rounding or parsing malformed input. */
export function newerResourceId(candidate: string, previous = "0"): boolean {
  if (typeof candidate !== "string" || !/^[1-9]\d{0,19}$/.test(candidate)) return false;
  const id = BigInt(candidate);
  return id <= 0xffff_ffff_ffff_ffffn && id > BigInt(previous);
}

/** A reattached subscription can identify the active session before its services arrive. */
export function acceptsGatt(epoch: GattEpoch, session: string): boolean {
  return (epoch.gattSession !== null && session === epoch.gattSession) ||
    newerResourceId(session, epoch.gattSession ?? epoch.unverifiedSession ?? epoch.invalidatedThrough);
}
