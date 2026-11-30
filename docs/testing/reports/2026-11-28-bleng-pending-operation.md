# `bleng::PendingOperation`: one list of operations instead of three (2026-11-28)

The desktop host held "the operation in flight" as an enum with one arm per BLeng operation, plus a
`kind()` match and a `cancel()` match over those same nineteen arms. Three copies of one list, none
of which validated the others, and none of which lived beside the types it enumerated.

This replaces them with one trait in `bleng` and one table beside the operation types. It is a
**reviewed public-API change** to a freeze-tier crate, so the snapshot diff is part of the change.

## 1. The shape

`crates/bleng/src/facade/operations.rs`:

```rust
#[async_trait]
pub trait PendingOperation: Send + Sync {
    fn command_id(&self) -> CommandId;
    async fn cancel(&self) -> Result<(), BlengError>;
}
```

`async_trait` rather than a hand-rolled `-> Pin<Box<dyn Future>>` alias: the trait is used as
`Arc<dyn PendingOperation>`, and a native `async fn` is not dyn-compatible, so *some* boxing is
unavoidable. The macro's expansion is that same boxed future; writing it this way keeps the trait
and its impls reading as ordinary async code, removes `Box::pin` from every impl, and lets the
reviewed snapshot print the real signature instead of an alias name. Cost: `async-trait 0.1.89` was
already in the lock (the supervisor's `ffi` feature depends on it), the expansion contains no
`unsafe` (the crate is `#![deny(unsafe_code)]` and builds), and `bleng-supervisor` already applies
`#[async_trait]` to a public frozen-tier trait.

The nineteen implementations come from **one** `pending_operations!(…)` invocation in the same file,
one identifier per line. `BondOperation` is the single hand-written impl, because it is the one
handle that wraps two adapters (create/remove).

`InitializeOperation` is deliberately absent: the wire's `OperationKindDto` has no `initialize` arm,
so a host never records it as "in flight". The table is therefore exactly the wire's set.

No UniFFI attribute. `OperationFailureObserver` is the precedent: a Rust-only trait appears in
`api-snapshots/bleng-rust.txt` and in no binding.

## 2. What the host lost

`crates/bleng-host/src/operation.rs`:

```rust
pub struct InFlightOperation {
    kind: OperationKindDto,
    pending: Arc<dyn PendingOperation>,
}
```

- the enum and both nineteen-arm matches are gone (`kind()` and `cancel()` are field/method reads);
- `OperationSlot::record` is generic in the handle (`record(kind, Arc<P>)`) and performs the single
  type erasure itself, so every call site keeps its concrete type and no cast:
  `self.slot.record(OperationKindDto::Connect, Arc::clone(&operation))`.

Twenty-four call sites changed mechanically (18 in `bleng-host/src/lib.rs`, 3 in its tests, 1 in
`serve/scan.rs`, 2 in `serve/dispatch.rs`). The kind each one states is the fact that method already
owns; three names differ from the old variant name (`StartScan`→`scan_start`,
`EnableNotifications`→`subscribe`, `DisableNotifications`→`unsubscribe`) because the wire's spelling
was always the authority.

**Exhaustiveness did not weaken — it moved.** Adding an operation and calling `record` for it fails
to compile unless the type implements `PendingOperation`, i.e. unless it has a row in `bleng`'s
table. What is lost is only the old enum's compile error at a *second* list that no longer exists.

## 3. The snapshot is the review

`binding bleng-snapshot-update` produced exactly this, in `api-snapshots/bleng-rust.txt`:

```diff
+pub trait PendingOperation: Send + Sync {
+    fn command_id(&self) -> CommandId;
+    async fn cancel(&self) -> Result<(), BlengError>;
+}
```

`bleng-swift.txt`, `bleng-kotlin.txt` and the three BleHub snapshots are byte-identical. Three
reviewed gates had to agree before anything went green:

- `tools/api_snapshots.py` — `BLENG_DECLARATIONS["rust"]` gained `PendingOperation` (the fail-closed
  "unknown public declaration" gate; it was the reason 201 unit tests failed before the edit);
- `tools/test_api_snapshots.py` — `RUST_ONLY_DECLARATIONS`, kept deliberately independent of
  `BLENG_DECLARATIONS`, plus one assertion that pins the trait's presence in the snapshot;
- `tools/api_snapshots.py` again, for a defect this change walked into: the trait renderer kept only
  members starting with `fn `, so a public trait's `async fn` methods were **silently dropped from the
  reviewed snapshot**. `supervisor-rust.txt` never showed `ForeignPlatformOwnerSession`'s
  `wait_event_reader`, `resource_snapshot` or `execute_recovery_action`. The filter now accepts
  `fn`/`async fn`/`const fn`/`unsafe fn`, and that snapshot gained exactly those three lines.

The derived human-readable inventory moved only where declarations moved:
`docs/research/bleng/abi-freeze-inventory.md` now says `bleng` rust 29 → **30** declarations and
lists `PendingOperation`; the kotlin (47) and swift (48) counts are unchanged, and the supervisor's
112 is unchanged because three *methods* are not three *declarations*.

## 4. Wire

No wire change: `OperationKindDto` and `PROTOCOL_VERSION = 5` are untouched. Only its doc comment
moved from "the mapping lives in `InFlightOperation::kind`" to "the host method that submits the
operation states it", and `crates/bleng-protocol/ts/index.ts` was regenerated for that comment.

## 5. Verification

```text
pixi run cargo build -p bleng -p bleng-host -p bleng-server
pixi run cargo test -p bleng --all-targets                # 21 typed-operation tests + 1 loss model, all pass
pixi run cargo test -p bleng-supervisor                   # 55 + 22 + 8 + 29 pass
pixi run cargo check -p bleng-uniffi -p bleng-supervisor   # the image still builds
pixi run just desktop::check                               # 0 errors, 0 warnings
pixi run just desktop::test                                # 82 passed, 1 ignored
pixi run just desktop::lint                                # no issues
pixi run just binding bleng-snapshot-check                 # 32 tests OK, 6 snapshots verified
pixi run just binding snapshot-check                       # 3 BleHub snapshots unchanged
pixi run just binding freeze-inventory-check               # fresh, bleng rust 30 / kotlin 47 / swift 48
pixi run just desktop::plugin-check / plugin-test / plugin-lint
pixi run just desktop::mobile-test
pixi run just desktop::web-gate                            # 58
pixi run just desktop::web-e2e                             # 7/7
pixi run just desktop::scenes                              # 11/11
pixi run just docs-check-mermaid                           # 30 diagrams / 347 files
pixi run cargo doc -p bleng -p bleng-host --no-deps        # 0 warnings
pixi run just fmt && pixi run just lint-common             # clean
```

Not run: any RF lane and the Apple-backed window (both human steps). The fake backend proves the
plumbing, never the radio.
