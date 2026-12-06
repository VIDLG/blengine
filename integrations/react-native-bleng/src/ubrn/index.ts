/**
 * ubrn (uniffi-bindgen-react-native) JSI entry point.
 *
 * This file is the `turboModule.entrypoint` in `ubrn.config.yaml`. It is deliberately separate from
 * `src/index.ts`: importing the package entry must not install JSI globals, and importing this file
 * is how a host opts into the ubrn install path.
 *
 * The generated modules are raw JSI host objects, not TurboModules. `NativeBlengBridge.install()`
 * writes `NativeBlengCore` and `NativeBlengFfi` into the running Hermes runtime;
 * each namespace's `initialize()` then validates the UniFFI contract and API checksums.
 */
export * from './bootstrap'

// Namespaces are re-exported without flattening: `bleng_core` and `bleng_ffi` stay distinct.
export * as blengCore from '../generated/bleng_core'
export * as blengFfi from '../generated/bleng_ffi'
