package dev.blengine.bleng.rust;

/**
 * Retains and retires a JS-owned BLeng {@code Central} across a React Native engine teardown.
 *
 * <p>A UniFFI object handle belongs to the process and image that created it, so the image — not
 * the bridge — owns this lifetime. The bridge passes the raw handle, keeps the returned token, and
 * presents the same token when the engine goes away. A token from an older engine is refused rather
 * than closing the newer engine's owner.
 *
 * <p>This class lives with the {@code bleng-ffi} crate whose image exports the symbols; the BLeng
 * AAR adds {@code crates/bleng-ffi/java} as a source root. It is not part of the BLE backend's
 * seam, and the Tauri plugin (which links the backend directly and never loads this image) does not
 * compile it.
 *
 * <p>Both methods are {@code native}: the symbols live in {@code libbleng_ffi.so}, which the
 * caller must load first (the Android platform seam does it during its own initialization).
 */
public final class CentralLifetime {
    private CentralLifetime() {}

    /**
     * Takes an independent native reference to the central behind {@code handle}.
     *
     * @param handle the UniFFI object handle of a {@code Central} created in this process.
     * @return a positive token that {@link #retire(long)} must present, or a negative value when
     *     the handle is unusable.
     */
    public static native long hold(long handle);

    /**
     * Closes the retention {@code token} owns.
     *
     * @param token the value returned by {@link #hold(long)}.
     * @return {@code 0} retired, {@code 1} nothing held, {@code 2} the drain timed out,
     *     {@code 3} the owner reported an error, {@code 4} the token is stale.
     */
    public static native int retire(long token);
}
