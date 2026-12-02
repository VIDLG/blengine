# Desktop execution guide

How to run and verify the desktop lane (`examples/desktop/cli` (daemon), `examples/tauri-quickstart`
(Tauri quickstart), `frontends/dashboard`, `crates/bleng-{protocol,host,server}`,
`integrations/tauri-plugin-bleng`, and the workbench at `tests/consumers/tauri-bleng`). Architecture and ownership live in
[`examples/desktop/README.md`](../../examples/desktop/README.md); this page is only "what to
type and what it proves".

> **Naming note (2026-11-28, split 2026-11-29).** This lane moved from `apps/desktop/{protocol,host,server,ui,tauri}`
to `crates/bleng-{protocol,host,server}` + `examples/desktop/cli` + `frontends/dashboard` + the two
Tauri apps: `examples/tauri-quickstart` (quickstart, bin `bleng-tauri-quickstart`) and `tests/consumers/tauri-bleng`
(workbench, bin `bleng-desktop-window`). The Apple backend is the Rust one in
`platforms/apple-rust`, linked by `bleng-host`'s `apple-rust-backend` feature;
the CLI and workbench binaries are `bleng-desktop` and `bleng-desktop-window`, the env contract is
`BLENG_DESKTOP_BACKEND` / `BLENG_DESKTOP_SOCKET`, and the workbench identifier is
`dev.blengine.workbench` (the quickstart's is `dev.blengine.quickstart`; the launchd label for the CLI agent stays
`dev.blengine.desktop`). The dated reports under `docs/testing/reports/` describe the same code under
the names of their day; the findings are unchanged.

> **Ownership note (2026-11-29).** The scene plans moved to
[`tests/scenes/`](../../tests/scenes/README.md): a plan is lane-neutral data, and the workbench,
the mobile lanes and the desktop consumer each own a driver over the same files. The Tauri recipes moved from `just/desktop`
to [`just/tauri`](../../just/tauri/mod.just) and split by owner (`workbench-*`, `quickstart-*`, `gate`);
`just/desktop` keeps the daemon/CLI and the shared dashboard build. Dated reports keep their
original recipe names and paths.

Normal entry point, from the repository root:

```sh
pixi run just desktop::<recipe>   # the daemon/CLI sample and the shared dashboard
pixi run just tauri::<recipe>     # the Tauri sample host, plugin and consumer scenes
```

The scene plans are lane-neutral data under
[`tests/scenes/`](../../tests/scenes/README.md); the window accepts any plan path and embeds
none, and the desktop consumer runs the fake-lane plans with Playwright
(`desktop::desktop-e2e`).

## Automated gates

| Gate | Recipe | Proves |
|---|---|---|
| Host + daemon type-check | `desktop::check` | the protocol, backend core and carriers compile for all targets |
| Host + daemon tests | `desktop::test` | the dispatch, leases, carriers, CLI/client and the Apple-link checker; the protocol's wire round-trips run here too (the crate is named explicitly, so resolving it as a dependency cannot skip them), including `scan_start` filters being forwarded to the platform predicate and an unusable filter becoming a `request` error; the HTTP test supplies its own dashboard and proves the asset table is served while an unknown path is a 404 (the library embeds no UI); the CLI's `build.rs` refuses a built `index.html` that carries an inline `<style>`, which the daemon's CSP would drop |
| CLI as a client | `desktop::test` | `gatt`/`read`/`write`/`subscribe`/`discover`/`devices`/`companion`/`adapter` over a real Unix socket: library-level flows plus eight process-boundary tests. Run against a daemon with `blehub <command> --name <peer>`; see `examples/desktop/README.md`. `--auto-connect` asks for a standing link; the dev fake refuses it with a typed error while macOS accepts it (CoreBluetooth `connect` already waits for the peer), and a serve test proves the flag reaches the backend (one-shot still connects). `discover --service …` proves a filter reaches the radio: the excluded service yields `scan finished: 0 advertisement(s)`, an unusable one exits 2 before scanning |
| Daemon diagnostics | `desktop::test` | `serve --verbose` writes one compact stderr line per lifecycle fact (client hello/grace/expired/release, scan start/stop/busy, connect/disconnect, cancel) and never a payload; a process-boundary test asserts the lines appear and that stdout stays empty |
| Cancellation | `desktop::test` | while an operation is in flight the daemon keeps reading: `cancel` → `cancel_result{operation, cancelled}` then the platform's own terminal, a request sent behind it runs afterwards in order, the session stays usable; nothing in flight → `{null, false}`; a second lease cannot cancel the owner's connect. The dev fake has a peer whose connect never answers, and its `cancel_operation` reports `Cancelled` |
| Single owner | `desktop::test` | a second `serve` on an occupied socket fails closed and **names the live owner** (`already in use by a running bleng-desktop serve (client c1, platform test, protocol v5, contract v1)`) by probing it with one `hello`/`quit`; a path nothing answers on is reported as possibly stale and is never deleted. Same check across a process boundary in `tests/cli_agent.rs` |
| launchd agent | `desktop::test` | `bleng-desktop agent install` / `status` / `uninstall` under a temporary `HOME`: the plist names the installing binary, `serve`, the recorded backend and the pinned socket, with `RunAtLoad`, `KeepAlive` (`SuccessfulExit: false`), `ProcessType Interactive` and logs under `~/Library/Logs/bleng-desktop`; the `launchctl` commands are **printed, never run**; `status` keeps "installed" and "answering" apart and, when nothing answers on an installed plist, points at the job's own log; `BLENG_DESKTOP_SOCKET` is the env contract that makes a CLI reach that daemon; the written file is parsed by `plutil -lint` and read back through `plutil -convert json`; a socket path too long for `sockaddr_un` (>103 bytes) is refused at install time. Loaded for real on 2026-11-28 (`docs/testing/reports/2026-11-28-desktop-agent-load.md`) |
| Lint | `desktop::lint` | `clippy -D warnings` on `protocol` + `host` + `server` + `cli` (`--no-deps`) |
| Dashboard | `desktop::web-gate` | `tsc`, 86 unit tests (reducer including per-connection views, the cancel/pending path, one-end-once dedupe across the two carriers, the monotonic link-end counter and the platform-adoption record, transport contract, hex parser, scan-filter form, protocol fixtures, and component rendering of the pinned surface), `vite build` with **React Compiler** on (Astryx/StyleX source build; no inline style in the emitted page) |
| Playwright (browser) | `desktop::desktop-e2e` (suite owned by `tests/consumers/desktop`, because it spawns the binary) | 7 carrier specs plus the 21 shared fake-lane scene plans from `tests/scenes/` — a real Chrome window against a real `bleng-desktop serve` (ephemeral port, fragment token, fake backend): `hello` → host/adapter, scan → advertisement, a scan filter that excludes the peer (and the same form matching it again), Cancel on a peer that never answers (`cancel connect: accepted`, then the engine's terminal), a second connect to the same peer refused by the engine while the first link survives, connect → GATT, the no-token refusal, and a CSP check (no policy violation, StyleX token applied, Astryx font loaded under `font-src 'self'`) |
| Scene (window) | `tauri::scene <name>` | the plan drives the real Tauri window through its pinned `data-testid` surface, writes a receipt with the resource snapshot, and exits by itself. Needs a GUI session; `fake` backend (no radio, no permission prompt) |
| All scenes | `tauri::scenes` | the twenty-one fake-backend scenes (scan, scan-filter, cancel-connect, gatt, io, io-hex, notify, descriptor, link-facts, bonds, adapter, devices-query, devices-kinds, adopt, adopt-platform, auto-connect, disconnect, passive-disconnect, connect-failure, recovery, recovery-ten) in sequence, derived from the scene files; one receipt each, non-zero if any fails. `cancel-connect` is the Cancel click: a peer that never answers, Cancel, `cancel connect: accepted`, then the engine's terminal. `recovery`/`recovery-ten` re-link the peer that drops every link and wait on the monotonic `link-ends` counter, so run i cannot be satisfied by run i-1's end |
| Radio scenes (no DK) | `tauri::scenes-radio` | the same driver against the production CoreBluetooth backend (`platforms/apple-rust`) and the Mac's controller: `radio-ready` (platform `apple`, `powered_on`, both authorizations) and `radio-scan` (real advertisements, `scan finished`). Exits non-zero if either fails |
| Radio peer scenes | `tauri::radio-fixture <a\|b>` then `tauri::scenes-radio-peer` | starts one fixture from a freshly frozen session with the `persistent` advertising policy, then runs `radio-connect`, `radio-reconnect` (second connect on the resumed advertisement) and `radio-gatt` on that single process. `tauri::scene-radio <name>` runs one plan against an already-started peer |
| Two-peer scene | `tauri::radio-fixtures` → `tauri::scene-radio radio-two-peers` → `tauri::radio-fixtures-stop` | starts **both** DKs from their own frozen sessions (state file under `.work/desktop-radio/pair/`, so `stop` signals exactly those processes), then connects to A, disconnects, connects to B. Also `tauri::radio-fixtures-status` reports the recorded pair |
| Two-link dashboard | `tauri::radio-fixtures` → `tauri::scene-radio radio-two-links` → `tauri::radio-fixtures-stop` | the same pair, but both links stay up: connect A, connect B, two tabs appear, GATT is discovered on B (15 characteristics) and switching to A shows **no** tree — per-connection state, on real RF (15 steps, 2.4 s, `resources at exit: {}`) |
| Radio write | `tauri::scene-radio radio-io` | connect → discover → write `fff10000` → read back (`63 6c 69`). Passes against the write-capacity fixture image (2026-11-27); the earlier failure was the peer's ATT 0x0D, fixed in the tester |
| Radio indication | `tauri::radio-indication` (desktop) or `tauri::radio-fixture a <dir> indication` → `tauri::android-scene …/mobile-radio-indication.json <dir>` | subscribes in indication mode to the fixture's indicate-only `fff50000`, waits for the host-applied value, then unsubscribes. The fixture's `indication` coordination writes the `indications` characteristic; the macOS plan's `handoff` steps write the marker when the App has subscribed (no host timer race), and the recipe also checks `value-applied`; Android refuses strict indication on a dual-property characteristic, which is why the plan targets the indicate-only one |
| Radio recovery | `tauri::radio-recovery` | the peer ends the link without a request and then advertises again: the App must announce `link ended (unrequested)` and link the same peer a second time, then take an operator disconnect. The plan's `handoff` steps tell the fixture when the App has subscribed and seen the link; the recipe also checks the fixture's `fault-triggered` and `recovery-ready`, so “it dropped” and “it re-advertised” are the peer's facts, not inferred from the App |
| Radio CCC reject | `tauri::radio-ccc-enable-reject` / `tauri::radio-ccc-disable-reject` | the peer refuses the App's own CCC write with ATT 14. Enable: the fixture arms `01 00` as soon as the peer appears, the App's Subscribe fails. Disable: the App subscribes successfully, the plan's `subscription-enabled` handoff tells the fixture to arm `00 00`, the App's Unsubscribe fails and it stays subscribed. Two receipts: the scene (`att 14`, and for disable the row still offers Unsubscribe) and the peer's (`refused`, CCC unchanged) |
| Radio write refusal | `tauri::radio-write-reject <a\|b>` | one declared peer-side refusal: the fixture binds the exact write as soon as the link is up, the window sends it, the peer refuses it. The scene requires the App's error line to name `att 14`; the fixture receipt requires `winner=REJECT`, `after == before` and no commit. Starts and stops its own fixture; `payload` must match the scene |
| Android write fault | `tauri::android-write-reject <a\|b>`, `tauri::android-write-commit <a\|b>` | the same two fixtures driven through the **Android** workbench. The Android backend words the refusal `status 14`, so `mobile-radio-write-reject.json` asserts that; the fixture receipt still requires `winner=REJECT`/`COMMIT` and `after == before` for a refusal. Needs the installed debug APK |
| Icon | `tauri::icon-check` | the committed window icon equals `tools/make_desktop_icon.py` output, and the `.icns` the macOS bundle needs was converted from that exact picture |
| Web assets | `desktop::web-stale` + `desktop::quickstart-ui-stale` (both are the first step of `tauri::gate`) | each UI's stamp (`<ui>/dist/ui-build.json`) matches the sources that produce it, naming `changed`/`added`/`removed` inputs. Content, never timestamps, so an embedded UI cannot silently be older than its sources. Two UIs are registered: the dashboard (daemon + workbench) and the quickstart's own `ui/` |
| Bundle invariants | `tauri::bundle-check` | 13 offline checks per app (quickstart and workbench): bundling enabled and targeting `app`, identifier/product/version agreement, fresh `.icns`, Bluetooth usage description + entitlement, non-empty `frontendDist`, no inline-script CSP |
| App bundle | `tauri::quickstart-bundle` | builds the macOS `.app` unsigned. Needs the human-installed Tauri CLI; without it the recipe fails closed and names the install command. Signing, notarization and TCC reset stay human |
| Plugin | `tauri::plugin-check`, `tauri::plugin-test`, `tauri::plugin-lint` | plugin setup, command, emit path and shutdown under `tauri::test::MockRuntime`; the recipes also build the **no-fake** library (`--lib`) so the production shape keeps compiling without the dev backend |
| Mobile host (deferred) | `tauri::mobile-check <target>`, `tauri::mobile-app-check <target>`, `tauri::quickstart-mobile-check <target>`, `tauri::workbench-test` | the plugin and both app crates (`tests/consumers/tauri-bleng`, `examples/tauri-quickstart`) for an iOS/Android target (fail-closed when the toolchain has no std for it), plus the deferred-owner contract: the first platform delivery is accepted, a second is refused (`owner_active`), a delivery after shutdown is refused (`closed`). Mock runtime, fake backend: no radio, no Xcode/Gradle project |
| Tauri window | `tauri::workbench-check` (builds the dashboard first) | `tauri::generate_context!`, `frontendDist`, capability resolution, `bleng:default` ACL |
| Quickstart UI | `desktop::quickstart-ui` (`desktop::quickstart-ui-deps` once) | builds `examples/tauri-quickstart/ui/dist` from React + Astryx over the guest package (`@blengine/tauri-bleng` and the generated protocol schema are aliased to their sources; React Compiler is on) and stamps its inputs. The sample embeds this, never the dashboard: the pinned machine surface the scenes drive belongs to the workbench |
| Window assets | `tauri::window-verify` / `tauri::quickstart-window-verify` | each built binary embeds the UI its `frontendDist` names (the workbench the dashboard, the quickstart its own `ui/`). A Tauri build without `custom-protocol` embeds nothing and opens a blank window, with no build error |
| iOS scene (simulator) | `tauri::ios-scene <name>` (`tauri::ios-scenes` for all twenty-one) | pushes the plan into the app's container, launches with the in-memory backend, and reads `bleng-scene-receipt.json` back. No WDA/tunnel; no RF (a simulator has no `bluetoothd`) |
| Scene plans | `tools.tests.tauri_mobile.test_scene_plans` | the consumer's plans are the only plans: each names itself, is validated by the shared schema (`tools/scenes/plan_schema.py`, the same one the RN lane uses), and every `id`/`within` is a `data-testid` the dashboard declares; `examples/tauri-quickstart` carries no `scenes/` copy |
| RN↔Tauri operation table | `desktop::api-parity` | every RN capability method maps to a Tauri command (or says why it has none) and every command names an RN method; a new operation on one side alone fails |
| All Tauri slices | `tauri::gate` | the rows above in one command (build + asset check + plugin tests + tooling tests) |
| Apple link (CLI) | `desktop::check-apple`, `desktop::apple-rust-build` | type-checks `bleng-host` with `apple-rust-backend`, then builds the real CLI into its own target directory (`.work/cargo-target/apple-rust`), so a later feature-less build cannot replace it |
| Apple link (window) | `tauri::apple-window-gate` | builds `bleng-desktop-window` with `apple-rust-backend` into `.work/cargo-target/tauri-apple-rust`, then the window-asset check |
| Real radio (window) | `tauri::scenes-radio`, `tauri::scenes-radio-peer`, `tauri::bundle-radio-gate`, `tauri::bundle-radio-peer-gate` | the window drives its own pinned surface from a plan and writes a receipt; the last two launch the **bundled** app through LaunchServices, so the receipt proves the *bundle's* own Bluetooth grant (`tools/desktop_bundle_window.py` judges it). No person reads a window and no WebDriver is involved |
| Staging tool | `pixi run -e apple-ci python -m unittest tools.apple.test_package_uniffi` | the bindings-only package carries no Rust archive (and refuses one) |

**RF re-verification (2026-11-28):** every radio lane above was re-run on the current tree — after
wire v5, the dev fake moving out of the production libraries, and `bleng::PendingOperation`
replacing the host's operation enum — against the same Mac controller and the DK pair. All eight
scenes passed (`radio-connect` 1.5 s, `radio-two-links` 3.6 s, `radio-io` 7.6 s, …), plus
`radio-write-reject` (peer `winner=REJECT`) and `radio-write-commit` (`winner=COMMIT before=00
after=78`). Receipts and environment: `docs/testing/reports/2026-11-28-desktop-real-rf-verification.md`
(second pass).

**RF re-verification (2026-11-29):** the whole radio surface was re-run on one tree — adapter +
authorizations, scan, connect, reconnect, GATT discovery/read, peer indication, passive disconnect +
re-link, both CCC rejections, write reject/commit with peer receipts, io round trip, two peers, both
scan filters (20 matching vs 0 non-matching) and the adapter-control/companion refusals — plus the
bundle identity through LaunchServices (`tauri::bundle-radio-gate` /
`bundle-radio-peer-gate`). Table and numbers:
`docs/testing/reports/2026-11-29-desktop-window-automation.md`.

Two things are always built by **manifest path** because they are standalone workspaces
(Tauri's dependency graph must not enter the root `Cargo.lock`):

```sh
cargo check --manifest-path integrations/tauri-plugin-bleng/Cargo.toml --all-targets
cargo check --manifest-path tests/consumers/tauri-bleng/Cargo.toml
```

The workbench reads `frontends/dashboard/dist` at compile time; the quickstart reads its own
`examples/tauri-quickstart/ui/dist` instead (a sample that embedded the workbench's machine surface
would be neither minimal nor honest). `tauri::workbench-check` and `tauri::quickstart-check` build
their UI first; a bare `cargo check` in either directory fails with a `frontendDist` error until
`pnpm --dir frontends/dashboard run build` (workbench) or `pnpm --dir examples/tauri-quickstart/ui
run build` (quickstart) has run once.

The Apple-linked builds need no Swift toolchain and no staging: `--features apple-rust-backend`
links `platforms/apple-rust` and the host constructs `AppleBackend` itself. They do need their own
target directory (see the table above), so an ordinary feature-less build cannot replace the
Apple-linked binary.

## Manual gates (human/device only)

These need a display, a radio, or a signing identity. They are not part of any recipe.

What still needs a person is narrow: the **first Bluetooth TCC prompt** (only when the
responsible process has no grant yet), and anything about a real radio. The UI itself does
not require clicking — the browser front end is driven by `desktop::desktop-e2e` (real Chrome),
the window by `tauri::scenes` (fake) and `tauri::scenes-radio` (real controller).

One more human step is the daemon's: `bleng-desktop agent install` writes
`~/Library/LaunchAgents/dev.blengine.desktop.plist` but never runs `launchctl`. Loading it
(`launchctl bootstrap gui/$(id -u) "…"`) changes which process owns the daemon; do that
deliberately, then `bleng-desktop agent status` (installed vs answering) and
`export BLENG_DESKTOP_SOCKET="…"` (printed by the install) are the whole check.

**Measured 2026-11-28:** the job loads and is supervised, and its first start **waits for the
Bluetooth consent prompt** (`tccd: AUTHREQ_PROMPTING service=kTCCServiceBluetoothAlways`) — that
run's grant did not carry over from the terminal.

**Measured 2026-11-29:** a later install needed **no prompt at all**: after `launchctl bootstrap`
the job was `state = running`, owned the socket, and over that socket reported
`adapter: powered_on`, `scan authorization: authorized`, `connection authorization: authorized`,
and `bleng-desktop discover --timeout 6` returned **224 advertisements** from the daemon's own
CoreBluetooth session. So a grant for that binary identity can exist already; do not conclude
"no prompt" means "no radio" — ask the daemon to scan instead. Install from a path nothing else
overwrites: the Apple-linked build now lives in its **own** target directory
(`.work/cargo-target/apple/debug/bleng-desktop`, see `just/desktop/mod.just`), so a plain
`cargo test` can no longer replace it with a feature-less binary. A **rebuild** is still a new
unsigned identity.

**The bundle's own identity is a machine gate, not a window to read (2026-11-29):**
`tauri::bundle-radio-gate` bundles the workbench into its own target directory, has LaunchServices
start it (`open -g -W -n … --args --scene … --scene-out …`), and validates the scene receipt
(`bundle_scene=radio-ready steps=7 result=passed`); `tauri::bundle-radio-peer-gate` does the same
with a real DK link (`bundle_scene=radio-gatt steps=15 result=passed`). What remains human is only
what cannot be mechanised: **signing/notarization** (desktop is a sample, so nothing is signed or
published) and answering a consent dialog *if* one ever appears.

TCC attribution, in one line: a terminal-launched binary inherits the **terminal's** Bluetooth
grant (permanent across rebuilds, measured); a bundled app is keyed on bundle id + signing
identity, and both Tauri apps carry an `Info.plist` with the usage description a bundle needs.
The launchd agent is the third case: the grant belongs to the agent's job, which survives a
reboot — and `tccutil reset` is still a human action.

```sh
pixi run just tauri::scenes              # all fifteen feature scenes, no clicks
pixi run just tauri::scenes-radio        # real Mac controller: adapter + scan
pixi run just tauri::radio-fixture a     # mint persistent session + start peer A
pixi run just tauri::scenes-radio-peer   # connect, reconnect, GATT on that fixture
pixi run just tauri::radio-fixtures      # mint sessions + start BOTH peers
pixi run just tauri::scene-radio radio-two-peers
pixi run just tauri::scene-radio radio-two-links
pixi run just tauri::radio-fixtures-stop # stop exactly the recorded pair
pixi run just peripheral::nrf52840-stop    # release a single `radio-fixture` peer
pixi run just tauri::scene notify        # one scene by name
pixi run just tauri::apple-window-gate   # build + symbol-owner check
pixi run just tauri::workbench-run apple       # window opens; TCC prompt appears if ungranted

# the daemon as a login item (human step: `launchctl bootstrap` is printed, not run)
bleng-desktop agent install --backend apple
bleng-desktop agent status
bleng-desktop agent uninstall
```

(The plain `tauri::workbench-run fake` binary comes from `tauri::workbench-build`;
`workbench-run apple` resolves the Apple-linked binary in
`.work/cargo-target/tauri-apple-rust`, which `apple-window-gate` builds. The fake lane's binaries
land in `.work/cargo-target/debug/`.)

1. The window opens with the dashboard and shows the adapter state (a `hello` frame
   arrived through the plugin's typed `initialize` command). Expect the heading
   `BLEngine`, a phase badge, and the Host/Scan/Connection/Inventory sections; a
   blank window means the frontend was built without Tauri's `custom-protocol` feature or
   with a wrong `frontendDist` (the build refuses the first, the second is a compile error).
2. Scan → connect → discover GATT → read/write → subscribe against the nRF52840 peer.
3. Quit the app; stderr must carry the `resources at exit: {…callbacks: 0…}` line.

With the Apple-linked binary, step 1 additionally proves the whole Rust path: `bleng-host`
constructed `AppleBackend` from `platforms/apple-rust`, handed it to the supervisor, and the adapter
snapshot in the dashboard came from CoreBluetooth. No Swift launcher and no `deliver_backend` are
involved.

### The one remaining human run, in order

Build the Apple-linked window first (its own target directory, so an earlier fake build cannot
get in the way):

```sh
pixi run just desktop::web                 # ui/dist the window embeds
pixi run just tauri::apple-window-gate   # build + verify the Apple-linked window
```

Optional peer, so scan/connect has something to find (second terminal):

```sh
pixi run just tauri::radio-fixture a     # DK-A advertises (BleHubMultiRfV2DKA)
```

Then launch and watch the terminal:

```sh
pixi run just tauri::workbench-run apple
```

- If macOS asks *"Terminal/zed would like to use Bluetooth"*, click **Allow**.
- If it was denied in the past: System Settings → Privacy & Security → Bluetooth, enable the
  terminal app, and relaunch. `tccutil reset Bluetooth` is a human action; no recipe runs it.
- In the window: adapter `powered_on`, both authorizations `authorized`; **Scan** lists
  `BleHubMultiRfV2DKA`; **Connect** shows the GATT tree; open a characteristic to read/write;
  **Subscribe** delivers a notification.
- Quit with ⌘Q. The terminal must print `bleng: resources at exit: {…}` with zero live
  resources.

Record the result (this is the only missing evidence for the sample): paste the
`bleng: resources at exit:` line, the peer identity and the macOS version into a short report
under `docs/testing/reports/`. If the prompt never appeared, say so explicitly — that means the
launch inherited an existing terminal grant, which is a different (also valid) attribution
than the one a bundle would get.

Stop the peer afterwards: `pixi run just peripheral::nrf52840-stop`.

`apple` additionally needs a build with `--features apple-rust-backend`; it needs no Swift
toolchain and no UniFFI staging, only the TCC prompts that a person must answer. The fake backend
never touches a radio and is **not** RF evidence.

## Constraints worth remembering

- `BLENG_DESKTOP_BACKEND` accepts `fake` or `apple-rust` (`apple`/`macos` are older spellings),
  and both Tauri windows expose the same choice as `--backend`; anything else exits `2` instead of
  choosing a backend silently.
- `BLENG_DESKTOP_SOCKET` is the fallback for `--socket` (both the CLI and `serve`), which is how the
  agent's pinned socket is reachable without repeating the flag; `bleng-desktop agent install` prints
  the exact `export` line.
- The agent's socket lives at `~/Library/Application Support/blehub/desktop.sock`: stable across
  reboots and private to the user. A Unix socket address holds at most 103 bytes, so a very long
  home path is refused at install time with `--socket` in the message — not written as a plist
  whose job could never start.
- A plugin command is `plugin:<name>|<command>` and the plugin name/ACL key is the crate
  name minus `tauri-plugin-` (`bleng`). Both sides pin it in tests.
- The in-process carrier and `serve` live in `examples/desktop/cli`, whose carriers are
  `#[cfg(unix)]`: there is no Windows build of the plugin yet.
- Never commit the generated artifacts: plugin `permissions/autogenerated/`,
  `permissions/schemas/`, each standalone workspace's `gen/`, `target/` and `Cargo.lock`.
