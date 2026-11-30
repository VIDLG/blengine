# Desktop: the Tauri plugin and its window (2026-11-27)

The third desktop carrier, and the end of the "desktop front end" slice: a Tauri 2 plugin that
gives one webview the *daemon's own* BLE session over an in-memory pipe, plus the first-party
window that ships it. Candidate evidence for `PLAN.md` §5.7 / §5.7.1 and Phase 7. It is **not**
RF evidence, and it does not touch the mobile ABI or any API snapshot.

## What changed

1. **The protocol became its own crate** — `crates/bleng-ipc` (`bleng-ipc`,
   internal). `ClientRequest` / `ServerFrame` / `JsonCodec` / base64 / `PROTOCOL_VERSION` moved
   out of `examples/desktop/cli/src/protocol.rs` unchanged, and the server re-exports it
   (`pub use blehub_desktop_protocol as protocol`). The plugin and the daemon now share one
   wire vocabulary without the plugin depending on the daemon binary's module layout.
2. **An in-process carrier** — `examples/desktop/cli/src/inproc.rs`. `InProcessSession::start`
   assembles one host with `Daemon::new` and serves a single client over
   `tokio::io::duplex`: `split()` yields a request sender, a frame receiver and an
   `InProcessGuard`, whose `shutdown()` sends `Quit`, stops the pumps and returns the
   supervisor's `ResourceSnapshot`. The dispatch, leases, fan-out, notification delivery and
   teardown are the ones `bleng-desktop serve` runs; only the pipe differs.
3. **The plugin** — `integrations/tauri-plugin-bleng`:
   - one command `bleng_send { request }` and one event `bleng://frame`;
   - plugin name (and ACL key) `bleng`; permission set `bleng:default` → `allow-bleng-send`;
   - `init(BackendChoice)` runs the session in Tauri's `setup` hook and pumps frames to the
     webview; `shutdown(&AppHandle)` releases the owner and reports resource-zero;
   - a standalone `[workspace]`, so Tauri's dependency graph never rewrites the root
     `Cargo.lock`;
   - `dev-fake-backend` (default) and `apple-backend` features, forwarded to the host. The
     Apple choice without the feature fails at assembly with the host's typed `NotLinked`
     error — never a silent fallback to the fake.
4. **The window** — `examples/desktop/tauri` (`bleng-desktop-window`): registers the plugin, embeds
   `examples/desktop/ui/dist` as `frontendDist`, grants `bleng:default` to the `main` window,
   selects the backend (`BLENG_DESKTOP_BACKEND=fake|apple`, unknown value exits `2`) and releases the
   owner on `RunEvent::Exit`. Also a standalone workspace.
5. **The dashboard speaks the plugin protocol** — `transport.ts` now invokes
   `plugin:bleng|bleng_send` rather than `bleng_send`.
6. **The window icon is generated, not pasted** — `tools/make_desktop_icon.py` (stdlib only,
   no Pillow) renders a 256×256 rounded badge with a broadcast motif and has a `--check` mode,
   so the committed PNG is reproducible (`just desktop::icon-check`).
7. **Recipes and ignores** — `desktop::web-test`, `desktop::web-gate`, `desktop::icon(-check)`,
   `desktop::plugin-check/-test/-lint`, `desktop::app-check/-build`, `desktop::tauri-gate`;
   local `.gitignore` files for the two standalone workspaces (generated ACL files, `gen/`,
   `target/`, their own locks).

## The defect this slice caught

`transport.ts` invoked `bleng_send`. Tauri only routes plugin commands under
`plugin:<name>|`, so every request would have been rejected with `Command bleng_send not
found` — and the failure would only appear in a launched window. Reading Tauri's dispatch
(`webview/mod.rs`) showed the prefix and the ACL key derivation (`plugin:{key}|{cmd}`, key =
crate name minus `tauri-plugin-`), so the name is now composed from `PLUGIN_NAME` +
`SEND_COMMAND` in Rust and pinned as a literal in JS: a rename fails a test instead of a
window.

The second silent trap was an unused `SHUTDOWN_FLUSH` constant in `inproc.rs` left by an
earlier draft; the compiler caught it during the first plugin build.

## Evidence

| Command | Result |
|---|---|
| `cargo check --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --all-targets` | clean (first resolution of Tauri's graph; `Builder` needs `tauri-plugin`'s `build` feature and a `links` key, both now set) |
| `cargo test --manifest-path integrations/tauri-plugin-bleng/Cargo.toml` | 3 passed |
| `cargo clippy --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --all-targets -- -D warnings` | clean |
| `cargo check --manifest-path examples/desktop/tauri/Cargo.toml` | clean |
| `cargo build --manifest-path examples/desktop/tauri/Cargo.toml` | links `target/debug/bleng-desktop-window` in 36.02 s |
| `npm run typecheck` (ui) | clean |
| `npm test` (ui) | 13 passed (2 files: 10 reducer, 3 transport) |
| `npm run build` (ui) | `dist` 0.40 kB html + 16.92 kB css + 277 kB js + 2 lazy Tauri chunks |
| `pixi run just fmt` / `pixi run just lint` | clean — `cargo clippy --workspace --all-targets -- -D warnings` covers the desktop crates too (the extraction surfaced `JsonCodec::new` without `Default`, now implemented) |
| `pixi run just --fmt --check` | clean |
| `pixi run just docs-check-mermaid` | clean |
| `pixi run python -m tools.api_snapshots check` | 3 reviewed snapshots verified, unchanged |
| `pixi run python tools/make_desktop_icon.py --check` | up to date (5 333 bytes) |
| `pixi run just desktop::check` / `desktop::test` (host + server) | unchanged, green (protocol move is a re-export) |

What the plugin tests actually prove (`tauri::test::MockRuntime`, no window, no display):

- `a_request_runs_on_the_daemon_and_answers_as_an_event` — `hello` (protocol 2, client id
  echoed, platform `test`), then `scan_start` → `scan_started` → `event` → `scan_done`, then
  `shutdown` reports `callbacks: 0`. This is the production `setup` hook, managed state,
  command body and emit path.
- `shutting_down_twice_is_a_no_op` — the second call returns `ResourceSnapshot::default()`.
- `the_ipc_names_match_the_ui` — `plugin:bleng|bleng_send` is composed from the pinned parts
  and the crate name is `tauri-plugin-bleng` (the ACL key derivation).
- The JS side (`transport.test.ts`) drives the real `@tauri-apps/api` with a stubbed
  `window.__TAURI_INTERNALS__`: it listens on `bleng://frame` via `plugin:event|listen`,
  invokes `plugin:bleng|bleng_send` with `{ request }`, delivers a frame to `onFrame`, and
  unlistens on `close`.

The build-time ACL is also mechanical evidence:

```text
plugins: ['bleng', 'core', 'core:app', 'core:event', …]
bleng.default: { identifier: 'default', permissions: ['allow-bleng-send'] }
allow-bleng-send.commands.allow: ['bleng_send']
```

which is the runtime key `plugin:bleng|bleng_send` the webview now invokes.

## What is not proven (human/device only)

- Window creation, webview asset loading and the real IPC crossing: no GUI launch was run.
- Any radio, including TCC prompts: the fake backend never touches one.
- Bundling/signing (`bundle.active = false`, no icon set, no keychain).
- Windows and Linux: `examples/desktop/cli`'s carriers are `#[cfg(unix)]`, so the plugin does
  not build on Windows yet.

## Notes for the next slice

- `crates/bleng-host` stays in `apps/` by its own criteria: the plugin is now a real second
  consumer (criterion 1 met), but the generic half is still moving (criterion 2), and splitting
  it now would create a second thing to freeze. The split stays
  `crates/bleng-desktop` + `crates/bleng-host` when the typed surface stops changing.
- `integrations/archive/tauri-plugin-blehub` retires after the window passes a real
  click-through against the nRF52840 peer; nothing from it was reused here.
- A Flutter adapter stays exploration
  (`docs/research/integrations/flutter-integration-assessment.md`).
