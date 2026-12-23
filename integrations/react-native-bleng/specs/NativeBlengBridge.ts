import type { TurboModule } from 'react-native';
import { TurboModuleRegistry } from 'react-native';

/**
 * React Native codegen spec for the ubrn (uniffi-bindgen-react-native) JSI bridge.
 *
 * The generated JSI host objects are raw JSI globals, not TurboModules, so a native module is
 * needed to (a) install them into the live Hermes runtime and (b) retain/retire the Rust owner on
 * engine teardown. Keeping the surface in `specs/` makes RN codegen produce the Java
 * `NativeBlengBridgeSpec` the Kotlin module implements, and the C++ provider autolinking registers.
 */
export interface Spec extends TurboModule {
  /**
   * Installs the two generated JSI host objects into this engine's runtime.
   *
   * Blocking/synchronous: it must run before the generated namespaces call `initialize()` (which
   * validates API checksums).
   *
   * @returns the image's UniFFI contract version, or `-1` when the runtime/holder is unusable.
   */
  install(): number;

  /**
   * Retains an independent native reference to the JS-owned Central by its monotonic owner id.
   *
   * Blocking/synchronous (`boolean` return prevents RN Android codegen from emitting `VoidKind`,
   * which would otherwise dispatch asynchronously via `invokeAsync`).
   *
   * @param ownerId the 64-bit owner id as a canonical decimal string (`central.ownerId().toString(10)`).
   * @returns `true` if the owner was retained, `false` if invalid, unavailable, or torn down.
   */
  hold(ownerId: string): boolean;

  /**
   * Closes retained owner(s) under the image's bounded drain. Engine teardown does the same.
   *
   * Blocking/synchronous (`boolean` return prevents RN Android codegen from emitting `VoidKind`,
   * which would otherwise dispatch asynchronously via `invokeAsync` and race `invalidate()`). The
   * actual native retirement work still runs off the JS thread while tracked by the teardown
   * barrier.
   *
   * @param ownerId canonical decimal owner id to retire, or `""` to retire every owner held by
   *   this runtime.
   * @returns `true` if the retirement request was accepted, `false` if `ownerId` was invalid.
   */
  retire(ownerId: string): boolean;
}

export default TurboModuleRegistry.getEnforcing<Spec>('NativeBlengBridge');
