# Backend and FFI seams: what is left, and what it costs

Date: 2026-12-01. This is the durable answer to "where does FFI still exist, and what would
simplify it". It records structure and the ordered retirement plan, not a run log.

## 1. The two seams, mapped

There are exactly two places where code changes language. Everything else is a Rust trait call.

| Lane | JS → Rust (top seam) | Rust → radio (bottom seam) |
|---|---|---|
| Tauri desktop / iOS / Android | **no FFI**: `integrations/tauri-plugin-bleng` is a Rust crate whose Tauri commands own a `Host` in Tauri state; the guest JS calls `invoke` | `blehub::BleBackend` trait impl: `platforms/apple-rust` (macOS/iOS), `platforms/android-rust` (Android), or the injected fake |
| React Native Android | JS → Nitro (JSI/C++) → one Kotlin class → UniFFI-generated Kotlin → Rust | `blehub::BleBackend` trait impl: `platforms/android-rust`, assembled by `Supervisor.nativeAndroid` |
| React Native iOS | JS → Nitro (JSI/C++) → Swift → UniFFI-generated Swift → Rust | **foreign** `BleBackend` implemented **in Swift** (`platforms/apple`), handed to the supervisor through `ForeignPlatformOwnerSession` |
| Desktop sample (`bleng-desktop`) | n/a (native binary, `bleng-server` over UDS/HTTP) | `platforms/apple-rust` — a Rust trait object the host constructs itself |

So the bottom seam is already the simple one on four of five rows: a Rust trait implemented in
Rust. The single exception is the Swift Apple backend on the RN iOS lane, and everything expensive
about this repository's FFI is attributable to it.

## 2. Finding — the ticket registry is *not* an FFI leftover

`crates/blehub/src/assembly.rs` (`BackendAssembly`, `attach_backend`, a global ticket map) looks
like the "a foreign platform hands a backend in by ticket" pattern that the Rust backends made
obsolete. It is not:

- `crates/bleng/src/runtime/backend_port.rs` uses `BackendAssembly` + `attach_backend` to admit a
  backend **in-process** and to account for construction/cleanup failures before the runtime commits
  the actor. That is the path `NativeSessionFactory::from_backend` / `from_constructor` take, i.e.
  every native owner on Android and the desktop host.

`BackendAssembly` followed the same rule when the Swift backend was removed from the desktop: the
registry stayed, the `deliver_backend` export went with the launcher that needed it. A Swift backend
on the RN iOS lane still hands a foreign *session* in through its own signature, not through this
registry.

## 3. Finding — "who creates the backend" already has one answer per platform

| Platform | Owner creation | Rule |
|---|---|---|
| macOS desktop (Rust host) | `Host::assemble(BackendChoice::AppleRust)` | host builds its own backend |
| iOS / Android Tauri app | JNI/Swift calls into Rust, which assembles `Host::assemble_with(backend)` and `deliver_backend(app, host)` | the platform hands a **ready Host**, never a backend object |
| React Native Android | `Supervisor.nativeAndroid(config)` | Rust builds the backend per owner generation |
| React Native iOS | `Supervisor(factory: ApplePlatformSessionFactory)` | **legacy**: the platform hands a foreign *session*, and Swift builds the backend |

Two plugin entry points in Tauri (`init(Backend)` eager, `init_deferred()` + `deliver_backend`
deferred) are not two owners: they answer "can this process build its own backend, or must the
platform hand a Host later". Keep both; the rule above is what keeps them from multiplying.

## 4. Finding — the top seam cannot be unified, and should not be

Tauri and React Native are different bridges by construction:

- Tauri: `#[tauri::command]` + `bleng-protocol` DTOs (ts-rs generated) + a guest TS package. The
  DTOs have **one** definition.
- React Native: Nitro requires self-contained `*.nitro.ts` specs (codegen parses them; they cannot
  import the ts-rs output), so the JS surface has a **second** type definition, and the Kotlin/Swift
  layers hand-map UniFFI records onto Nitro models (`BlengAdapterMapping`, `BlengScanMapping`,
  `BlengFailureMapping`, `BlengGattMapping`, …).

That duplication is irreducible without replacing Nitro or generating specs from the protocol. The
two public JS surfaces are kept aligned by a **mechanical table**: `tools/api_parity.py` maps every
RN capability method to the Tauri command that serves it (or records why it has no command), and
`tools/tests/test_api_parity.py` fails when either side gains an operation the table does not name
(`just desktop api-parity`, part of `tauri::gate`). The table is the review artifact: adding an
operation is one row plus code in both adapters; deleting one removes its rows in the same change.

## 5. What the Swift backend still costs (and what deleting it removes)

Retiring the Swift Apple backend — i.e. running `platforms/apple-rust` on iOS too — deletes, in one
reviewed change:

| Area | Removed |
|---|---|
| `platforms/` | `apple/` (Swift CoreBluetooth backend, ~40 files) |
| FFI image | `ForeignPlatformOwnerSession`, `ForeignPlatformOwnerSessionFactory`, their adapters, `Supervisor(factory:config:)`, and the `Foreign*` config/result records they force into the snapshot |
| React Native iOS | `ApplePlatformSession.swift` (the Swift session/factory/restore logic), the `BleHubApple` pod dependency, and the `apple-rust-backend` wiring in the package |
| Test tooling | the Swift/foreign-session branches of `tests/ffi/runtime`, the `apple/blehub` artifact consumers, `just/apple` recipes for the engine packaging |

Gates, in order:

1. **iPhone RF on `blehub-apple`.** This is the only blocker. Every scene the Swift backend passes
   must pass through the Rust backend on the signed phone first; until then the Swift path is the
   *mobile-verified* one and deleting it would trade evidence for tidiness.
2. After (1): flip the RN iOS owner to a `Supervisor.nativeApple(config)` constructor symmetric with
   `native_android`, re-run the iOS simulator lanes and the iPhone sequence, then delete the table
   above in one reviewed change with the API snapshots.

### Done: the macOS step

The desktop sample used to be the Swift backend's last macOS consumer (`apple-host` launcher,
`BackendChoice::Apple`, `deliver_backend`). It now builds `platforms/apple-rust` through
`apple-rust-backend` on every lane — the CLI, the workbench window, the quickstart and the bundle —
and `platforms/apple-host`, `bleng-host/{build.rs,apple.rs}`, `BackendChoice::Apple`,
`BackendHandoff`/`deliver_backend`, `tools/desktop_apple_link.py` and the `nm`/`otool` link gate are
gone. The window/bundle RF gates and the desktop browser suite were re-baselined on the Rust path
in the same change. What remains is the iOS half above.

## 6. Rules for new code

1. A platform's BLE work is a Rust `blehub::BleBackend` implementation under `platforms/`. Do not add
   a second language to a backend; `platforms/android-rust`'s Java seam is the ceiling (it forwards a
   framework callback and performs one framework call).
2. A host receives a backend, never a handle: `Host::assemble_with(backend)` / `NativeSessionFactory`.
   No new ticket, global registry or FFI callback may hand a *platform object* into Rust.
3. A framework adapter may depend on `crates/` and `integrations/`, never on `examples/` or
   `tests/consumers/`. Adapters project through `bleng-protocol`; a second DTO definition needs a
   mechanical parity test, not a comment.
4. An FFI export exists only when a foreign implementation is unavoidable. The test is "could this
   be a Rust value instead?" — `native_android` is the shape of the answer.

## 7. Related evidence

- `docs/testing/reports/2026-12-01-android-jni-audit.md` — the bottom seam's per-crossing audit
  (one topology pull, values ride callbacks).
- `docs/testing/reports/2026-11-30-rust-android-full-scene-sequence.md` — the Android sequence on the
  Rust owner, and the Kotlin backend's retirement.
- `docs/research/integrations/tauri-and-react-native-adapters.md` — the adapter split, kept as the
  background for §4.
