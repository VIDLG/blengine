# `bleng-uniffi` — the final BLeng package image

The BLeng line's one native image: `blehub` (contract) + `bleng` (owner) + `bleng-supervisor` with
the `ffi` feature (recovery and the platform-session boundary). React Native's Swift and Kotlin
bindings are generated from this crate, and nothing else.

```
blehub ─┐
bleng ──┼── bleng-uniffi  →  cdylib / staticlib / rlib  →  bleng Apple package, bleng Android AAR
supervisor (ffi) ─┘
```

## Why it exists

Three libraries and one foreign surface. Assembling the image here means:

- `blehub-uniffi` does **not** depend on BLeng (the low-level package stays independent);
- the exported foreign vocabulary (`ForeignPlatformOwnerSession`, `Supervisor`, `ForeignOwnerContext`,
  …) lives in exactly one place;
- the generated Swift/Kotlin can be diffed against a snapshot instead of against a build log.

## Reading order

1. `src/lib.rs` — the three re-exports and the explicit list of foreign-facing supervisor types.
   That list *is* the language surface: if a type is not exported here, no binding sees it.
2. `crates/bleng-supervisor/src/ffi/` — what each of those types does on the Rust side.
3. `src/uniffi_bindgen.rs` — the `uniffi-bindgen` entry point (feature `bindgen`).
4. `integrations/react-native-bleng/` — the consumer that owns the Swift/Kotlin call sites.

## Contract status

**Freeze tier.** Snapshotted as `api-snapshots/bleng-{swift,kotlin}.txt` and
`api-snapshots/supervisor-{swift,kotlin}.txt`. Adding a re-export here is a **public API change**
even though the line is short: it widens what every foreign consumer may call.
