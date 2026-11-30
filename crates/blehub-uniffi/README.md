# `blehub-uniffi` — the final BleHub package image

Not a library of its own: this crate exists so that a **language package** is assembled from exactly
one native image. It re-exports `blehub` (including its UniFFI scaffolding) and builds the
`uniffi-bindgen` binary the packaging tools invoke.

```
blehub (contract + Hub)
   └── blehub-uniffi  →  cdylib / staticlib / rlib  →  Swift package, Kotlin AAR
```

## Why it exists

If a foreign package linked `blehub` directly, the FFI scaffolding would be emitted wherever the
crate happened to be compiled, and two artifacts could each own a copy of the registry. One image per
package line makes "which symbols does this package ship" a mechanical question.

## Reading order

1. `src/lib.rs` — three lines, all of them meaningful: the re-export, the glob, and
   `uniffi_reexport_scaffolding!()`.
2. `src/uniffi_bindgen.rs` — the `uniffi-bindgen` entry point (feature `bindgen`).
3. `tools/apple/`, `tools/android/`, `tools/package_bleng_*.py` — the packagers that consume it.
4. `docs/research/integrations/uniffi-generated-wrapper-and-metadata.md` — how the wrapper, metadata
   and the generated `${crate}/generated/…` trees relate.

## Contract status

**Freeze tier.** The ABI it produces is compared by `binding snapshot-check`
(`api-snapshots/{swift,kotlin}.txt`). It owns no DTO of its own: every exported type comes from
`blehub`, so a shape change is reviewed there, once.

`crate-type` is deliberate (`cdylib` + `staticlib` + `rlib`): the Apple packager wants a static
archive, the Kotlin packager a shared object, and tests want an `rlib`.
