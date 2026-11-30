# Wire v4, the dev-backend boundary, and the `serve` split (2026-11-28)

Three changes from the "make the shape ideal" pass, each verified offline. No ABI snapshot moved;
no RF lane ran (the fake backend is not RF evidence, and the Apple/TCC path is a human step).

## 1. Wire v4: one shape for the adapter snapshot, and a typed cancel

`PROTOCOL_VERSION` 3 → 4. The JSON shape changed in three places, so the exact-match handshake
keeps both halves of a connection on one build.

| Before | After |
|---|---|
| `hello{platform, adapter, scan_authorization, connection_authorization, adapter_name, …}` | `hello{platform, adapter: AdapterDto, …}` |
| `adapter{state, scan_authorization, connection_authorization, name}` (flattened) | `adapter{adapter: AdapterDto}` |
| `cancel{operation?: string}` / `cancel_result{operation?: string}` | `cancel{operation?: OperationKindDto}` / `cancel_result{operation?: OperationKindDto}` |

Why:

- **`hello` and the `adapter` frame are the same fact.** They now carry the same `AdapterDto`, so a
  client has one handler for "what the radio is" and Rust has one `From<&AdapterSnapshot>` (the
  `adapter` frame previously flattened the struct, which meant two wire shapes for one struct and a
  ts-rs special case). `AdapterDto` gained a documented `Default` ("nothing observed yet"), which is
  what a `hello` with no snapshot already had to spell out.
- **The operation kind was the last enum-shaped string on the wire.** `OperationKindDto` (19 arms,
  one per BLeng operation a host can submit) is now what `InFlightOperation::kind()` returns, so the
  host's vocabulary and the wire's spelling are the same code — not a mapping. An *unknown* name is
  now a parse error instead of being treated as a mismatch: a client that sends one does not speak
  this vocabulary, while a *different valid* kind still cancels nothing.

Consumers updated: the daemon's `hello`/`adapter` construction, `client.rs`'s `HelloReport`
(`adapter: AdapterDto`), the CLI's prints, the dashboard reducer (`adaptAdapter`), the sample
adapter's frame synthesis, both fixtures families (`hello-*`, `adapter`), and the tests that
compared strings (now through `Display`).

**A defect the bump exposed:** `probe_owner` printed the *contract* version under the word
"protocol" (`protocol v{contract_version}`). It now prints both (`protocol v4, contract v1`), and the
`docs/testing/desktop.md` quote matches.

`Error.category` was still an open code at v4; §5 replaces it with a closed `ErrorCategoryDto` plus an
open `code` field, in the same batch.

## 2. The fake backend is test-only, and nothing inherits it

The rule now: **no build carries an in-memory radio unless it asks.**

| Crate | Before | After |
|---|---|---|
| `crates/bleng-host` | fake behind `dev-fake-backend` | unchanged (the library never defaults it on) |
| `crates/bleng-server` | **unconditionally** enabled `bleng-host/dev-fake-backend` | `dev-fake-backend` feature (off), forwarded; its own tests get it through a dev-dependency |
| `integrations/tauri-plugin-bleng` | `default = ["dev-fake-backend"]` — **every host app inherited a fake radio** | `default = []`; its tests enable the feature as a dev-dependency |
| `examples/desktop/tauri` | relied on the plugin's default | opts in itself (`default = ["custom-protocol", "dev-fake-backend"]`) |
| `examples/desktop/cli` | relied on the server's unconditional feature | `default = ["dev-fake-backend"]` (it is the offline scene/e2e harness) |
| `examples/tauri-mobile` | dev-dependency only | unchanged |

And the *default backend is no longer the fake*: `bleng-desktop scan|serve|agent install` now
defaults to `--backend apple`, so a real run drives the real radio and an unlinked Apple build fails
with the host's typed `NotLinked` (which names the build flag) instead of silently scanning nothing.
The window sample still falls back to the fake when the build links no Apple backend, but it prints
why. Every recipe, scene, e2e harness and test that wants the fake passes it explicitly (they
already did).

## 3. `serve.rs` split by reason to change

`crates/bleng-server/src/serve.rs` was 2 517 lines: the session loop, the whole request
vocabulary, lease bookkeeping, scan fan-out, carrier entry points and wire helpers in one file.

| File | Lines | Owns |
|---|---|---|
| `serve/mod.rs` | ~750 | `Daemon` and its state, `new`, carrier entry points, wire helpers, the frame-codec glue |
| `serve/dispatch.rs` | ~840 | the one `match` over every `ClientRequest` |
| `serve/session.rs` | ~350 | one carrier session: read loop, out-of-band `cancel`, `hello`, reattach |
| `serve/scan.rs` | ~350 | start/watch/stop, broadcast, eviction, overflow |
| `serve/leases.rs` | ~270 | what a lease owns, its bounded queue, connection/subscription bookkeeping, teardown |

Pure moves: no signature change beyond `pub(super)` on the moved methods, no behaviour change, no
public API change (`serve::*` re-exports what callers use). The module doc now carries the file map;
`crates/bleng-server/README.md`'s reading order follows it. `cargo doc -p bleng-server` is warning-free
(it had six pre-existing broken/private intra-doc links, fixed here).

## 4. The fake backend became its own crate

The previous section made the fake opt-in; this one takes it out of `bleng-host` entirely.

- **`crates/blehub-fake`** holds the in-memory `BleBackend` (moved verbatim from
  `bleng-host/src/dev_fake.rs`). It depends on `blehub` only and says in its own doc that it is a
  test/sample double, never RF evidence.
- **`bleng-host` lost the module, the `dev-fake-backend` feature, the `BackendChoice::Fake` variant
  and `ProviderError::FeatureDisabled`.** `BackendChoice` now names only backends the crate can
  build for real (`Apple`), so "which backends does the host know?" and "which backends exist?" are
  the same question again. A caller that wants the double injects it through
  `Host::assemble_with(backend, label)` — the same seam iOS/Android use.
- **`bleng-server` gained `serve::OwnerSource`**: `Production(BackendChoice)` for a backend the
  crate builds, `Backend(Arc<dyn BleBackend>, label)` for one the caller built. Every `serve_*`
  entry point and `InProcessSession::start` take it, so the daemon library links no fake at all;
  its tests dev-depend on `blehub-fake`.
- **The Tauri adapter owns its own `Backend` enum** (`Apple`, plus `Fake` only under its
  `dev-fake-backend` feature, which now pulls the fake crate rather than a host feature). Its
  recipes build the no-fake library first (`--lib`) and then the tests with the feature, so the
  production shape is compiled on every run.
- The CLI sample links `blehub-fake` directly (it is the offline scene/e2e harness) and maps
  `--backend fake` to an injected owner; the window sample still defaults to the fake but prints why
  when no Apple backend is linked, and refuses to guess when its feature is off.

Net effect: no library in the dependency graph contains an in-memory radio. `grep -r
'BackendChoice::Fake|dev_fake' crates/ examples/ integrations/` returns nothing.

## Verification

```text
pixi run just desktop::check                 # 0 errors, 0 warnings
pixi run just desktop::test                  # 82 passed, 1 ignored
pixi run just desktop::lint                  # no issues
pixi run just desktop::plugin-test           # 15 passed
pixi run just desktop::plugin-lint           # no issues (lib without the feature + tests with it)
cargo check -p bleng-host --lib              # no fake in the host library
cargo check -p bleng-server --lib            # no fake in the daemon library
cargo check --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --lib
pixi run just desktop::mobile-test           # 3 passed
pixi run just desktop::web-gate              # 56 passed (tsc + vitest + vite build)
pixi run just desktop::web-e2e               # 7/7 (browser against a real daemon, fake backend)
pixi run just desktop::scenes                # 11/11 (window, fake backend)
pixi run just docs-check-mermaid             # 30 diagrams / 345 files
pixi run cargo doc -p bleng-server --no-deps # 0 warnings
```

Not run: any Apple-backed window launch (TCC prompt is a human step), any RF lane, and
`desktop::app-bundle` (needs the human-installed Tauri CLI). The fake backend proves the plumbing,
never the radio.

## 5. Wire v5: an error names its boundary, and its code separately

`PROTOCOL_VERSION` 4 → 5. One frame changed shape.

| Before | After |
|---|---|
| `error{category: string, message}` | `error{category: ErrorCategoryDto, code?: string \| null, message}` |

**Why two fields.** v4's `category` was a free string doing two jobs: *which boundary answered* (a
closed set a front end must be able to `switch` on) and *that boundary's own finer code* (an open set
only the adapter knows). The dashboard had to string-match `"protocol"` to decide fatality, and the
daemon still put `"request"`, `"connect"`, `"host"`, `"scan"` into the same field. Now:

- `ErrorCategoryDto { Protocol, Identity, Request, Connect, Notify, Scan, Host, Adapter }` — closed,
  `Display` and serde spell the same word, pinned by a test. The dashboard treats `protocol` and
  `identity` as fatal by enum, not by string.
- `code: Option<String>` — **open**, and the daemon never fills it (`None` on every daemon-side frame).
  Only an adapter projects its typed command failures here (`scan_active`, `invalid_filter`, …); those
  codes are not the daemon's vocabulary, so they must not have to be enumerated in `bleng-protocol`.

The HTTP carrier's admission rejection also renamed its field `category` → `reason`: it is a carrier
admission vocabulary (`no_token`, `origin`, …), not a protocol frame's category, and naming them the
same hid that they were two different things.

Consumers: every daemon error frame now names the enum (`scan.rs` 3, `mod.rs` 2, `dispatch.rs` 5,
`session.rs` 3); `client.rs` prints `category/code: message`; the sample adapter synthesises
`category: "adapter"` with the plugin's own code; the reducer logs `error [category/code]` (or
`error [category]` when `code` is null); fixtures gained `error-adapter.json` and `error.json` grew
`code: null`; `protocol.ts` declares version 5.

A stale sample scene was the only casualty: `cancel-connect` waited for the literal
`error [connect]`, which is now `error [adapter/connect]` (the adapter answered). The scene plan was
updated — a scene plan is a sample asset, not the ABI.

### Verification for this section

```text
pixi run just desktop::check                 # 0 errors, 0 warnings
pixi run just desktop::test                  # 82 passed, 1 ignored
pixi run just desktop::lint                  # no issues
pixi run just desktop::plugin-check          # production (no fake) + tests-with-fake
pixi run just desktop::plugin-test           # 15 passed
pixi run just desktop::plugin-lint           # no issues
pixi run just desktop::mobile-test           # 3 passed
pixi run just desktop::web-gate              # 58 passed (tsc + vitest + vite build)
pixi run just desktop::web-e2e               # 7/7 (browser against a real daemon, fake backend)
pixi run just desktop::scenes                # 11/11 (window, fake backend)
pixi run just docs-check-mermaid             # 30 diagrams / 346 files
pixi run cargo doc -p bleng-server --no-deps # 0 warnings
```
