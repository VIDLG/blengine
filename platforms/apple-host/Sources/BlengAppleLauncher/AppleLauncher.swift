import BleHubApple
import BleHubUniFfi
import Foundation

/// Rust-owned Apple host launcher for the production Apple backend.
///
/// Linked by the macOS host through `bleng-host/build.rs` and by the iOS app through its
/// SwiftPM package graph; both resolve the same `@_cdecl` symbol, so the two finals cannot
/// build the backend differently.
///
/// The Rust `blehub` binary creates a backend-handoff ticket, calls this symbol
/// through `@_cdecl`, and this function creates the production `AppleBleBackend`
/// and delivers it back through the canonical one-shot `deliverBackend` handoff.
/// The Rust process stays the single BLeng/registry owner; this file only creates
/// the native backend object and transfers it.
///
/// Returns `0` on success. A non-zero code is a typed launcher failure the Rust
/// side reports without retrying or fabricating a backend.
@_cdecl("bleng_apple_launch_backend")
public func blehubAppleLaunchBackend(_ ticket: UInt64) -> Int32 {
  do {
    let backend = try AppleBleBackend(
      queueLabel: "dev.blengine.workbench.apple",
      restoreIdentifier: nil
    )
    try deliverBackend(ticket: ticket, backend: backend)
    return 0
  } catch {
    return 1
  }
}
