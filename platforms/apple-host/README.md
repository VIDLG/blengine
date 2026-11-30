# `platforms/apple-host`

The **host assembly** half of the Apple platform: a small SwiftPM package whose only job is the
`@_cdecl` entry a Rust host process calls to obtain the production `AppleBleBackend` from
[`../apple`](../apple).

```swift
@_cdecl("bleng_apple_launch_backend")
public func blehubAppleLaunchBackend(_ ticket: UInt64) -> Int32
```

The Rust side creates a backend-handoff ticket, calls this symbol, and the function constructs
`AppleBleBackend` and delivers it through the canonical one-shot `deliverBackend` handoff. The Rust
process stays the single BLeng/registry owner; this package only creates the native object and
transfers it.

## Why this is a separate package next to `platforms/apple`

- `platforms/apple` is the platform image that ships inside the mobile App; a host-only `@_cdecl`
  entry has no business in a shipped platform image.
- A SwiftPM package cannot nest inside the package it depends on, and this one depends on
  `BleHubApple`.
- It must not live in `examples/` or `tests/`: `crates/bleng-host/build.rs` runs `swift build` for
  it, and a library never builds a sample or a test host.

## Who builds it

| Consumer | How |
|---|---|
| macOS host (`bleng-desktop`, the Tauri apps) | `crates/bleng-host/build.rs`, only under the `apple-backend` feature; it emits the link directives for the merged `BlengAppleLauncher` archive |
| iOS app | the app's Xcode project, patched by `tools/tauri_mobile/ios_apple_link.py` (Cargo cannot cross-build a SwiftPM package for an iOS destination) |

The build script runs `swift build` on every rebuild, so `.build/` is a local cache and is ignored
(`**/.build/`).

## The staging path is an input, and both manifests must agree

`BLEHUB_APPLE_UNIFFI_PACKAGE_PATH` (set by the staging recipes) names the **bindings-only** UniFFI
package. When it is absent — which is the case whenever Xcode evaluates the manifest, because
`cargo tauri ios build` does not forward it — this manifest falls back to
`../../.work/staged/apple-production-bindings`, relative to the package. `platforms/apple/Package.swift`
names the same directory, and the two literals must resolve to one package: if they drift, SwiftPM
resolves the bindings twice (one copy stale) and the binary aborts at run time with
`UniFFI API checksum mismatch` instead of failing to build. `tools/test_desktop_apple_link.py`
pins that agreement.
