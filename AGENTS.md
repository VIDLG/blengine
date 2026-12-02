# AGENTS.md

## Purpose and source of truth

Read this file before researching or changing BleHub. It contains durable rules and navigation,
not a run log.

When sources disagree, use this order:

1. Current user conversation.
2. This file.
3. [`.plan/PLAN.md`](.plan/PLAN.md), the single approved architecture plan.
4. `docs/research/`, downloaded official evidence, local source, then narrow official online material.

Reports preserve candidate facts and failures; they do not change the plan, freeze ABI, or turn a
pending gate into a pass.

## Current baseline

- Release order: **Apple → Android → Apple + Android ABI freeze**. Windows and old Tauri/BLESS/QEMU/
  Android-Peripheral/RN-macOS lanes are historical unless explicitly re-admitted by the plan.
- Release **shape** (`PLAN.md` §1.6): what ships is *packages*, never apps —
  `@blengine/react-native-bleng` and `@blengine/tauri-bleng` (+ the plugin crate) are the package
  line and both are still `private`, while `examples/*` and `tests/consumers/*` are samples and test
  hosts. App-level signing/notarization therefore belongs to the **integrator**, who ships their own
  app with their own identity, Info.plist usage strings and Android permissions; only *development*
  signing (a physical iPhone) stays a human step here. Publishing a package still presupposes the
  ABI freeze and its own review.
  Until then the deliverable is **local**: `pixi run just package::all` packs the three npm lines
  (`@blengine/bleng-protocol`, `@blengine/react-native-bleng`, `@blengine/tauri-bleng`) into
  `dist/<name>/<version>/`; with native staging present, `package::maven` and `package::apple` add
  the two native **packages** (`bleng-android`, `kind: maven`; `bleng-apple`, `kind: podspec`),
  and `package::release` turns the result into the exact file set for one GitHub Release
  (`SHA256SUMS` + `RELEASE.md` + the machine-readable `release.json`). `BLENG_DIST` moves the root, `package::list` prints what an
  integrator reads, `package::verify` re-checks every kind and the release export, `package::stale`
  re-packs each package's
  recorded inputs into a scratch dist (and re-exports `release/`) and reports
  `fresh`/`stale`/`unverifiable`/`absent` (content, not timestamps; `stale-strict` also fails when
  staging is gone), `package::smoke` repacks and installs
  the tarballs into `tests/consumers/packaged/` (the artifact-only consumer: no alias back into the
  checkout, then `tsc --noEmit` and jest against the installed entry), and `package::gate` (tooling
  tests + `verify --allow-empty`) runs inside `just verify`. Version lives in `VERSION` (`0.0.1`) and
  license is MIT, both checked by `tools/test_versions.py` at every declaration site. Design,
  measured numbers and the native channel decision:
  [`docs/research/integrations/packaging.md`](docs/research/integrations/packaging.md)
  and [`native-package-channels.md`](docs/research/integrations/native-package-channels.md).
- Desktop lane (re-admitted 2026-11-27, macOS-first; `PLAN.md` §5.7). It is a sample lane, not
  a release: nothing is packaged, signed, notarized or published, and `tauri::quickstart-bundle` is an
  optional human demo step outside every gate. Layering is one-way — `crates/bleng-{protocol,host,server}`
  are reusable (and not part of the frozen ABI); `frontends/dashboard` is the shared React + Astryx
  front end (the standard for `frontends/`, consumed by the daemon and the workbench — the quickstart
  ships its own minimal `ui/`);
  `integrations/tauri-plugin-bleng` is the framework adapter, which may depend on the crates but
  never on `examples/`. Two Tauri apps, two jobs: `examples/tauri-quickstart` is the usage **quickstart** (one
  window, no test apparatus), and `tests/consumers/tauri-bleng` is the **workbench** (scene
  executor, pinned surface and mobile shells; the plans themselves are lane-neutral data in
  `tests/scenes/`). The
  workbench is self-contained and consumes packages only; `examples/` and `tests/consumers/`
  never depend on each other. Just follows the same split: `just/desktop` is the daemon/CLI and the
  shared dashboard build, `just/tauri` is the workbench + quickstart + plugin lane. One Rust backend core
  (`crates/bleng-host`)
  behind one binary (`bleng-desktop`): one-shot CLI and `serve` daemon over
  UDS/stdio/loopback HTTP+WS/in-process carrier (protocol v5) — plus a browser dashboard
  and a first-party window (`bleng-desktop-window`).
  The Apple-linked CLI is built into its **own** target directory
  (`.work/cargo-target/apple-rust/debug/bleng-desktop`, `just desktop apple-rust-build`), so a
  plain `cargo test`/`just desktop test` can no longer replace it with a feature-less binary — the
  trap that gave a launchd job `last exit code = 1` twice.
  Functionally complete offline for macOS (11 fake scenes + 7 Playwright e2e pass on
  2026-11-28, plus `bleng-desktop serve --verbose` diagnostics). `scan_start` carries
  platform scan filters (service UUIDs, name prefix/exact name, minimum RSSI,
  company/manufacturer data, duplicates), forwarded to the radio rather than post-filtered,
  so `bleng-desktop discover` and the dashboard filter before delivery and an unusable
  filter is a request error. A macOS launchd declaration exists too (`bleng-desktop agent
  install` writes the plist; `launchctl` stays a human step), a second `serve` on an
  occupied socket names the live owner instead of only failing to bind, and a client can
  `cancel` the operation it is waiting on (`cancel_result` reports platform acceptance; the
  terminal still follows, and another lease cannot cancel yours). The launchd agent was
  installed and loaded for real on 2026-11-28: launchd supervises it and it waits on the
  Bluetooth consent prompt, which only a person can answer (report
  `docs/testing/reports/2026-11-28-desktop-agent-load.md`).
  The session library embeds no UI (a front end passes its dashboard in), the Apple backend is
  linked straight from `platforms/apple-rust` through `bleng-host`'s `apple-rust-backend` feature
  (no Swift toolchain, no UniFFI staging, no backend handoff), and the plugin takes its backend as
  an argument instead of assembling one — so the same adapter serves a Tauri mobile host too.
  "Complete" is not a pass, and the window/RF gates stay human/device steps: the first window
  launch and a real-RF window run both happened on 2026-11-28 (8 radio scenes plus 2
  peer-decided write faults on the current tree, report
  `docs/testing/reports/2026-11-28-desktop-real-rf-verification.md`), while the bundled/signed TCC
  identity and the launchd agent's own grant remain open: the agent is now verified by a real
  scan through its own socket (`discover` → 224 advertisements, 2026-11-29) and the **bundle's**
  identity is a machine gate (`tauri::bundle-radio-gate` / `bundle-radio-peer-gate` launch the
  `.app` through LaunchServices and judge its scene receipt — no window to read), report
  `docs/testing/reports/2026-11-29-desktop-window-automation.md`. What stays human there is
  signing/notarization (desktop is a sample: nothing is signed or published) and answering a
  consent dialog if one appears. A host `ld` defect currently blocks the
  *release* `.app` bundle (every release proc-macro dylib comes out with a mis-aligned LINKEDIT
  string pool, even with a clean target dir and the pinned toolchain), so the click-through bundle
  is built with `--debug`; the diagnosis, the reproduction and the debug path are in
  `docs/testing/reports/2026-11-29-desktop-bundle-host-ld.md`. Windows/Linux backends stay deferred
  (the socket carrier is still `cfg(unix)`, and no Rust targets are installed). The 2026-12-01 flip
  to Apple-Rust-only (deletion set, target directories, the shutdown idempotence fix and the
  RN↔Tauri parity gate) is recorded in
  `docs/testing/reports/2026-12-01-desktop-apple-rust-only.md`.
- **Rust Apple backend, P0 (2026-11-30).** `platforms/apple-rust` (crate `blehub-apple`) implements
  `blehub::BleBackend` directly against CoreBluetooth via `objc2` (no Swift, no UniFFI, no handoff),
  with one mutex-serialized state shared by commands and the delegate queue (the watchdog, the scan
  predicates and the locked-state delivery it uses come from `crates/blehub-backend`, the same
  implementation the Android backend uses). On the Mac's own
  controller a real run passed unfiltered scan (130 advertisements) and a full fixture sequence —
  connect, GATT discovery, read `BleHub`, write + read-back, subscribe, a real peer-written
  notification with the fixture's `value-applied` receipt, RSSI, MTU, connected inventory and
  disconnect (`just apple rust-backend-gatt a`; report
  `docs/testing/reports/2026-11-30-rust-apple-backend-p0.md`). GATT I/O is queued and serialized per
  link with a 30 s watchdog, and a watchdog expiry retires the link fail-closed. `bleng-host`
  assembles it behind `apple-rust-backend`, and a real run through the whole stack observed
  advertisements and shut down with zero callbacks. The
  shared `radio-*` scenes also pass in the browser consumer against it — all fourteen:
  `radio-ready`, `radio-scan`, `radio-connect`, `radio-gatt`, `radio-io`, `radio-write-commit`,
  `radio-reconnect`, `radio-indication`, `radio-recovery`, `radio-write-reject`,
  `radio-ccc-enable-reject`, `radio-ccc-disable-reject`, `radio-two-links`, `radio-two-peers`
  (the fake family still passes 28/28). The **Tauri workbench window** drives the same crate through
  the plugin and passes the same fourteen (`just tauri::apple-rust-radio-scenes`,
  `apple-rust-scene-coordinated`, `apple-rust-radio-faults`, `apple-rust-two-peers`). That lane
  found one display defect: the peer-fault plans assert `att 14`, `OperationFailure`'s `message` is
  identity-free by contract, and the window's transport printed only that message — so the
  dashboard now renders `platform` details once (`frontends/dashboard/src/failure.ts`, mirroring
  `PlatformErrorDetails::identity()`), the same way the RN App derives its own failure identity. The
  watchdog **expiry** path is now real-RF evidence too: the firmware's own hold cap (20 s) is shorter
  than the production 30 s budget, so `just apple rust-backend-watchdog a` arms a parked read under
  an attested session (`desktop-read-hold`, `tests/peripherals/nrf52840/read_hold.py`), constructs
  the backend with `AppleBackend::with_io_timeout(4 s)` and proves the fail-closed terminal
  (`Timeout`, link retired, next dispatch `InvalidState`, peer lost the link while holding). It is
  now the **only** Apple backend: the desktop host and the Tauri plugin (desktop and iOS) assemble
  it, and the Swift Apple backend survives only on the RN iOS lane. iOS now has compile coverage
  for both iOS targets, the bundle rule that decides whether restoration is requested
  (`src/restore.rs`: bundle id, only when `UIBackgroundModes` lists `bluetooth-central`), and an
  in-app assembly proof on the simulator — the workbench built with `apple-rust-backend` lets the
  plugin assemble the owner itself and reports `backend=apple-rust bootstrap=installed
  adapter=unavailable` — while the same binary still runs the in-memory iOS scene lane (all 21
  non-radio plans re-passed on the simulator on 2026-11-30). That round also fixed the receipt
  writer: `record` used `writeln!`, which issues one `write` per fragment, so two observers landing
  together could interleave into `adapter=unavailablebleng:`; it now appends the whole line in one
  `write_all`. iOS RF, background restoration across a real relaunch and the iPhone scene sequence
  still need the signed phone.
  On the RN iOS lane the Swift backend is still the mobile-verified one until the Rust backend
  passes the same sequences there.
  Android's library options are recorded in
  `docs/research/platform/rust-android-backend-options-2026-11-30.md`.
- **Rust Android backend, P0 (2026-11-30).** `platforms/android-rust` (crate `blehub-android`)
  implements `blehub::BleBackend` with all logic in Rust behind one mechanical Java seam
  (`java/dev/blengine/blehub/rust/BleHubSeam.java`), because Android exposes BLE only through the
  supports BLE. Its watchdog, scan predicates and locked-state delivery come from
  `crates/blehub-backend`, so both platform crates share one implementation of each. The JVM handle
  and the app `Context` come from the app's own `BleHubSeam.initialize(Context)` call (cached as
  `GlobalRef`s), not from `JNI_OnLoad` or `ndk-context`; there is no `ndk-context` dependency. Covered so far: the adapter snapshot (state, both authorizations, name) and one
  active scan (platform service-UUID filter, name prefix/exact/min-RSSI predicates, duplicates,
  connectable); every other capability answers `NotSupported` naming itself. Both Android ABIs
  type-check, the seam compiles with `javac -Werror` against android-37 and inside the app's Gradle
  (the plugin's Android module adds its source root), and **the workbench now has no other Android
  backend**: the Kotlin handoff path, its AAR dependency and its packaging exclusion were removed on
  2026-11-30, so a plain launch installs the Rust backend with no ticket and no `--backend` choice
  (`real` is it). The platform half now **ships inside the plugin** (2026-12-01):
  `integrations/tauri-plugin-bleng/android/` is wired into an integrator's app by `tauri-build` from
  `build.rs`'s `.android_path("android")`, so the workbench (and any host) writes no Kotlin, no
  `src/android.rs` and no generated-project patch — `BlengPlugin` (registered from Rust) initializes
  `BleHubSeam` and asks for the permissions, and the plugin's Rust half assembles the owner. Real RF through it:
  `mobile-radio-scan` passes on the phone (`scene=passed`, advertisements observed from the Rust
  scanner), and so does the lane-neutral `radio-gatt` (`scene=passed`: scan, connect, 21
  characteristics discovered, `fff30000` read as `42 6c 65 48 75 62`, then the link's own terminal),
  so connection, discovery and characteristic read/write are device-verified. The earlier "the scene
  executor does not complete against this backend" was two real Rust defects, not an executor
  problem: `dispose` joined the watchdog thread while the backend state still held the timer
  `Sender` (the thread waited out its deadline, up to an hour, and blocked disposal, so no receipt
  was ever written), and `disconnect` called `BluetoothGatt.close()` before the state change it was
  waiting for — a closed client never delivers `STATE_DISCONNECTED`, which is the only publisher of
  the link's terminal. Descriptors, subscriptions, RSSI, MTU query/request, connection priority and
  GATT cache invalidation landed next (P0.3) and are device-verified too: on the phone
  `mobile-radio-descriptor` (the peer's CCCD reads `00 00`, `01 00` after subscribing),
  `mobile-radio-notify` and `mobile-radio-indication` all pass, and a scratch RF variant of the
  `link-facts` steps observes a real `rssi -47 dBm`, `mtu 23` on query, `mtu 251` after a requested
  185, the priority request and the GATT cache refresh. The shared `link-facts` plan keeps the
  in-memory backend's constants (`-50 dBm`, `517`), so it is not an RF plan. Inventories, adoption
  and bonding landed next (P0.4): the connected inventory answers `BleHubMultiRfV2DKA key=4
  connected`, `adopt_platform` on that row's `platform_id` answers `peer 4`, the bonded inventory
  answers, and the companion inventory is a typed `not_supported` naming itself — all on the phone.
  `create_bond`/`remove_bond` are implemented (platform broadcast is the terminal, `removeBond` is
  reflective, a programmatic PIN is refused) but were deliberately **not** run on a device: pairing
  changes the phone's own state and can raise a system dialog. The shared plans for these commands
  are fake-lane plans (`devices-query` waits for `host-platform == "test"`), so the RF evidence is
  the same steps without those assertions. Still missing: companion association and the
  advertisement's service-data sections. **The RN package runs on the Rust owner too (2026-11-30):**
  its Kotlin side is one class (`AndroidRustSupervisorOwner`) that loads the image, initializes the
  Java seam and calls `Supervisor.nativeAndroid`; the session factory moved down into
  `crates/bleng-supervisor` (`NativeSessionFactory::from_backend` / `from_constructor`), and the
  `bleng` AAR now carries the Android backend and the seam, so the RN lane depends on one artifact
  instead of two. Device evidence: **the whole managed sequence passes in one run** (2026-11-30,
  `.work/rn-managed/sequence-20261130-d`, all 22 scenes, APK `40891f96…`), including the three
  peer-decided fault scenes. Getting there cost two real backend defects, both fixed in that round:
  `cancel_operation` answered `NotInFlight` for everything (a queued read was never withdrawn, so
  `cancellation` waited out the fixture's own 20 s hold cap and read `android/14`; `gatt::cancel_queued`
  now withdraws a queued operation locally and settles it `Cancelled`, answers `NotCancellable` for one
  at the framework or a connect/discovery, and `NotInFlight` otherwise, with three host tests); and
  `BleHubSeam.writeCharacteristic` mirrored Android's write-type integers backwards (`1`/`2`), so
  **every acknowledged write went out as a Write Command** and `write-reject` (which arms a
  `RESPONSE_WRITE`) saw the firmware retire the ticket as `CONFLICTING_TRAFFIC` and drop the link —
  the seam now takes a `boolean` and picks `WRITE_TYPE_DEFAULT`/`WRITE_TYPE_NO_RESPONSE` itself. `io`
  had passed throughout, because a Write Command stores the value too; only a peer that decides the
  answer can tell the two opcodes apart. `DirectFixture.require_hold_held` now reports the ticket's
  own `infrastructure`/`opcode`/`observed`/`before`/`expected`, which is what named the defect.
  That was the last thing in front of the Kotlin backend: `platforms/android` and
  `tests/consumers/android/blehub` are now **deleted**, the Maven package line is one repo
  (`.work/staged/android-bleng-maven`, one coordinate `dev.blengine:bleng`), and the Android
  artifact lane is `ffi::android-bleng-build` plus `tests/consumers/android/bleng`. Android now has
  exactly one BLE implementation, in Rust. Report
  `docs/testing/reports/2026-11-30-rust-android-full-scene-sequence.md`.
  **The standing `auto_connect` link is implemented and
  RF-proven**: the flag goes to `connectGatt(autoConnect = true)`, and
  `just tauri::android-auto-connect` withdraws the peer, requests the link while nothing is
  advertising, then lets the peer return — the link appears with no further tap (`scene=passed`).
  That scene needed a new host channel: on Android the phone cannot write the fixture's directory, so
  a `handoff` request goes to the app's own sandbox and the scene tool carries it to the fixture and
  writes the ack back, which is why `peer-withdraw`/`peer-return` are acknowledged actions.
  The scan surface gained
  manufacturer sections in the canonical advertisement and accepts `company_id` /
  `manufacturer_data` predicates plus Android scanner tuning — but the dashboard's scan form sends
  neither the tuning fields nor anything else about them, so that path is host-tested only and is
  **not** device evidence; the company-id field was added to the form and its filter is RF-verified
  both ways (company 89 → only the fixture, 65535 → none, no filter → 35 ambient peers), and
  `tests/scenes/mobile-radio-scan-company.json` pins the matching direction. The fixture profile now
  declares `advertising.manufacturer_data` (company `0x0059`, encoded by the host over BTP — no
  re-flash). Duplicates are collapsed per peer unless the caller asked for every advertisement,
  which the device shows as `×1` per row by default.
  Reports `docs/testing/reports/2026-11-30-rust-android-backend-p0.md`,
  `docs/testing/reports/2026-11-30-rust-android-link-path.md`,
  `docs/testing/reports/2026-11-30-rust-android-gatt-io.md`,
  `docs/testing/reports/2026-11-30-rust-android-inventory.md`,
  `docs/testing/reports/2026-11-30-rust-android-scan-surface.md`,
  `docs/testing/reports/2026-11-30-rust-android-mobile-radio-session.md`,
  `docs/testing/reports/2026-11-30-rust-android-auto-connect.md` and
  `docs/testing/reports/2026-11-30-rust-android-full-scene-sequence.md`.
  **The JNI seam was audited for what a Rust backend makes redundant (2026-12-01), report
  `docs/testing/reports/2026-12-01-android-jni-audit.md`.** Discovery is now **one** crossing
  (`BleHubSeam.topology` → `mapper::topology`, a bounds-checked size-prefixed blob) instead of one
  per attribute field, and read values ride their callback instead of a second call that
  re-resolved the attribute; the seam lost nine topology getters, two value getters and four
  arity-specific helpers (40 → 30 statics, `jni_bridge` 1324 → 1144 lines). The sequence above was
  re-passed 22/22 twice across that change. A second pass removed the remaining mechanical
  duplication: ten copies of the "did the framework accept this?" block became one `accept_bool`,
  and the device inventory is **one** table (`BleHubSeam.deviceRecords` → `mapper::device_records`)
  instead of two address lists plus a name per row — `knowsAddress` now answers from that same
  table, so the seam lost another two statics (40 → 28) and `jni_bridge` reached 1068 lines. The
  workbench install glue is one `request(...)` helper instead of two duplicated JNI entries. That
  pass was re-run on the phone (`android-rust-radio`, including `mobile-radio-adopt-platform`, the
  inventory path). The same round ran the iOS simulator lanes:
  `BleHubBlengHostNativeTests` 48/48 and `BleHubBlengHostUITests` 2 passed + 2 declared skips
  (consent needs the host permission recipe; the scene driver has no plan on that lane) —
  simulator passes are not RF evidence.
  `just tauri::android-rust-radio` is the whole lane: **three** fixture sessions, eight plans
  (a session's coordination mode is fixed at start and the `notification` handshake is consumed
  once, so different peer behaviour means a different session). Session one (`scan-company`,
  `scan`, `radio-gatt`, `adopt-platform`, `descriptor`, `notify`) all `scene=passed` with
  `notification=applied` on 2026-11-30; `rust-background` adds the away window and
  `android-auto-connect` the withdraw-then-return peer. Android throttles one app to five scans per
  30 s, so the session spaces its launches by 10 s: a plan whose `advertisement` list is empty of
  even the room's ambient peers was throttled, not left without a peer.
  `handoff` names now say which kind they are — a gate names the state the App reached
  (`subscription-enabled`, `subscription-disabled`, `connected`), an acked action is an imperative
  to the peer (`peer-withdraw`, `peer-return`, acknowledged as `<name>-applied`). `connected` keeps
  its name on purpose: the fixture's `passive-disconnect` coordination is driven by the Apple
  probe lanes too, so one fact keeps one name across lanes. The vocabulary has **one source**,
  `tools/scenes/handoffs.json`, and three readers that cannot share code: the validator
  (`handoffs.NAMES`), the Tauri driver (`include_str!`), and every macOS/iOS probe app (generated
  `tests/hil/apple/support/SceneHandoffMarkers.swift`). Python producers name a marker through
  `handoffs.Marker`, Swift call sites through `SceneHandoffMarkers`, and
  `tools/tests/test_handoff_vocabulary.py` refuses a literal on either side, requires a handler for
  every declared name, pins the embedded path and re-renders the Swift file — so adding or renaming
  a marker is one spec diff. The spec is **compiled into the App**, so a plan that uses a new marker
  needs a rebuilt APK; an old install answers `scene=plan-error … is not in the vocabulary`, which
  `tools/tauri_mobile/android_scene.py` now treats as a failure (a verdict without a `code=` is
  still a verdict, and a pushed plan with no verdict at all is a failure too — it used to report
  that as green).

- Tauri lane split (2026-11-29): the automated **workbench** is `tests/consumers/tauri-bleng`
  (self-contained: app crate, scene executor, pinned surface, mobile shells) and the
  usage **quickstart** is `examples/tauri-quickstart`; the shared React + Astryx dashboard moved to
  `frontends/dashboard`. The quickstart is one crate for three targets too (`src/lib.rs` carries
  the `mobile_entry_point`, `src/main.rs` the desktop CLI) but carries no scene apparatus, so its
  mobile coverage is compile-only (`tauri::quickstart-mobile-check <target>`). Offline gates green (`tauri::gate`, 19 fake scenes on macOS, on the iOS
  simulator and on the Android device at the split; the lane now has 21 plans — `adopt`, then
  `adopt-platform`, which re-addresses the connected peer by its `platform_id` without scanning.
  After `adopt-platform` was added the whole set passed 21/21 on the macOS window, in the browser
  suite, on the Android device (fake backend, rebuilt APK) and on the iOS simulator
  (`ios_bootstrap=installed adapter=unavailable`, 2026-11-29) —
  79 dashboard tests, the desktop browser suite (7 carrier specs + the 21 shared scene plans) in
  `tests/consumers/desktop`, 82 daemon tests); the rebuilt Android APK re-passed `radio-gatt`, `mobile-radio-notify`, and the peer-decided `android-write-reject`/`android-write-commit` (a
  fresh coordination directory per run), and the rebuilt iOS simulator app reported
  `bootstrap=installed adapter=unavailable`. The iOS target also gained an in-process scene lane:
  the host writes the plan into the app container and launches with the in-memory backend, and
  the whole fake-backend scene lane passed on the simulator (report
  `docs/testing/reports/2026-11-29-tauri-ios-scene-lane.md`); iOS RF still needs a signed phone.
  Report `docs/testing/reports/2026-11-29-tauri-consumer-split.md`.
- Tauri API shape (2026-11-29, report `docs/testing/reports/2026-11-29-tauri-scene-parity.md`,
  unification `docs/testing/reports/2026-11-29-tauri-rn-operation-parity.md`):
  the guest package is `@blengine/tauri-bleng` (scope shared with the RN package), and its 39
  commands are the JS function names in snake_case with RN's word order (`begin_scan` /
  `beginScan`, `begin_subscription` / `beginSubscription`). That alignment is mechanical, not a
  convention: `tools/api_parity.py` maps every RN capability method to its Tauri command (or records
  why it has none) and `just desktop api-parity` (inside `tauri::gate`) fails when either adapter
  gains an operation alone. The whole operation model is the RN
  one: **every** operation has a submission (`begin_*` → `{ operation }`), one generic
  `wait_operation` / `cancel_operation` pair, and three lane-bound `wait_*` (`wait_connect`,
  `wait_scan_started`, `wait_subscription_enabled`) that install the lane the submission was bound
  to. `bleng-host` has the same single submission path internally (`PendingCommand`), so no method
  can reach an operation while skipping its typed identity or its cancel. Streams are **pull
  cursors** (`scan_next`, `subscription_next`, `companion_presence_next`, `bond_next`,
  `adapter_next`), not push channels and not event topics — the host lane already owns the bounded,
  fail-closed backlog, a second outstanding pull is `delivery.pull_busy`, and a quiet lane is
  `bleng.timeout`. A link's end is a retained pull (`connection_end`), so a window that subscribed
  late (a webview reload) still learns it — the same shape as RN's `connection.awaitEnd`. Failures
  carry RN's projection (`{ domain, code, message, platform? }`, domains
  `input|submission|operation|observation|delivery|lifecycle`), delivered as a rejection rather
  than RN's `{ failure }` arm — and the *table* behind it is one: `bleng-supervisor/src/failure.rs`
  (FFI-free) owns every code, the UniFFI views delegate to it, and `bleng-host` implements
  `From<HostError>` over the same table, so the two surfaces cannot name one failure two ways.
  The desktop lane's browser e2e moved from `frontends/dashboard/e2e`
  to `tests/consumers/desktop` (a UI package may not spawn the CLI, and its binary path was stale),
  and the scene plans themselves moved to `tests/scenes/` so the Tauri executor, the mobile
  in-process lanes and the desktop Playwright runner all drive the same files.
- Active Peripheral: standalone **nRF52840 Multifunction Fault v2 + BTP**. Resolve live identity,
  capabilities and installed image from receipts and the physical lease; build evidence is not RF evidence.
- RF priority: real Mac controller, real Android/iPhone Central and physical nRF52840 DK. Sniffer is
  passive diagnostics; no silent firmware, radio, permission or Linux/BabbleSim setup.
- RN has one workbench: **Tests → Current run → Evidence**. Browsing issues no BLE commands. Host
  tooling owns installation, physical control, cleanup and final bundle verdict.
- UI gates target platform-native drivers (iOS XCTest, Android instrumented). The iOS in-process
  scene driver is live: a host-owned declarative plan over the App's pinned machine surface, one
  `XCTAttachment` receipt read back with `xcresulttool export attachments`, no WDA/Appium/tunnel.
  It cannot scroll by design — a machine fact the tree lacks is pinned in the App instead — and it
  answers only system prompts its plan declares, by declared title and button text. The managed
  envelope is driver-independent (`SceneDriver`): **every** managed iOS scene (`scan`, `notification`,
  `indication`, `io`, `cancellation`, `write-reject`, the two `ccc-*-reject` scenes,
  `passive-disconnect`, `recovery`, `recovery-ten`, `background`, `disconnect`, `connect-failure`)
  now runs in-process
  through the same
  admission/lease/fixture/cleanup path, so iOS keeps no Appium lane at all. Android now has the
  same in-process shape (`scene_android_native` + `BlengSceneDriverInstrumentedTest` over the
  same plans), with one platform fact encoded: an instrumented test runs inside the target
  package's own process, so a scene is one process whose host actions are in-band `handoff`
  steps, and binding/cleanup prove the installation rather than the launch pid. A repeated
  host action is one *occurrence* per request file, never one per action name — a scene that
  drops the peer every cycle must be answered every cycle. Twenty-one managed scenes exist; the
  newest, `adopt` (one inventory key re-addressed as a capability, connecting nothing), passed in
  the whole 21-scene Android sequence on 2026-11-29 but has no iOS device run. On
  the real Android device `scan` … `indication`, `background`, `io`, `disconnect`,
  `connect-failure`, `cancellation`, `write-reject`, the two `ccc-*-reject` scenes,
  `passive-disconnect`, `recovery` and `recovery-ten` passed in one sequence on 2026-11-24, and
  `link-facts` (MTU query/request, connection priority, GATT-cache invalidation) passed on
  2026-11-25 as its own run, then `descriptor-io` (the peer's own CCCD read across a
  subscription's lifecycle) and `devices-query` (the platform's `connected` inventory must
  contain the linked peer) each passed on 2026-11-25 as its own run, `auto-connect` (a
  standing "connect when the peer appears" request, proved against a peer the host had
  withdrawn) passed on 2026-11-26 as its own run, `devices-kinds` (`bonded`/`companion`
  inventories, answered with no peer and no link at all) passed on 2026-11-26 as its own run, and
  `adapter-control` (radio power in both directions, also with no peer: both platforms refuse,
  Android at the operation terminal and Apple at dispatch) passed on both devices the same day.
  `auto-connect` introduced the `Probe` page:
  capabilities outside the observation main line get their own pinned surface instead of
  growing `CommandConsole`, whose fixed height has caused two real regressions. Each of the
  newest five caught a real defect: `disconnect` (App claimed `subscribed` on a dead link),
  `connect-failure` (machine surface reported a failed connect as `failure=none` while the
  panel and ledger carried it), `link-facts` (a longer control strip pushed a later control out
  of the viewport, where Android renders nothing), `descriptor-io` (a `tapUntil` whose expected
  value already equalled the on-screen value was skipped entirely, so the final "unchanged" read
  was a fake witness; fixed with a monotonic `descriptorReadTotal` and a plan-declared `advance`
  guard) and `devices-query` (verification exposed that `tapUntil` with `advance` re-tapped
  before its operation settled, overflowing the App's 32-entry ledger window and dropping the
  scene's first actions; fixed in both drivers by waiting for the counter to advance after each
  tap, and `_require_ledger` now refuses a truncated window explicitly). `auto-connect` caught
  no App defect; it caught a missing page declaration in its own plan, which is now stated as a
  `workbench-page` wait so moving a control between pages fails by name. `devices-kinds` caught
  a structural one: the probe borrowed a `ScanRun` the scene never creates, so the button was
  enabled and the handler returned immediately; inventories other than `connected` are now
  fenced on an owner-scoped probe record instead of a run (and its ledger shape is derived from
  each answer, so "one answered, one refused" is legal where "both the same" is not required).
  **Sequences**: the whole order passed in one Android run on 2026-11-26 (`scene_sequence=passed`,
  all 20, every bundle `integrity=passed`, `cleanup_errors=[]`, 11.9 min; closing run
  `.work/android-native-sequence/2026-11-26-d`, report
  `docs/testing/reports/2026-11-26-closed-loop.md`), including `background`. That scene's earlier
  failure was not a flake but a **fake witness**: the post-return pull's wait was satisfied by the
  value already on screen, so `drained` was read before the away-window value arrived
  (`notifyTotal=1`, then 2 a moment later). The plan now waits on the App's own counter. iOS has
  its own sequence: the whole order also passed in one iPhone run on 2026-11-26
  (`scene_sequence=passed`, all 20, every bundle offline `integrity=passed`, `cleanup_errors=[]`,
  33.4 min; report `docs/testing/reports/2026-11-26-ios-sequence-20.md`). Both platforms' sequences
  in the same batch, with the 4 native lanes, 6 artifact consumers and 9 snapshots, are recorded in
  `docs/testing/reports/2026-11-26-closed-loop.md`. Because the Peripheral image changed on
  2026-11-27 (tester attribute values now grow to the ATT maximum), those mobile results describe the
  **previous** image: both 20-scene sequences were re-passed on the current one (Android 12.2 min,
  iOS 25.0 min; iOS needed a phone reboot first because XCTest refused to enable automation mode
  three times) — report `docs/testing/reports/2026-11-27-image-reverification.md`. The mobile lane
  restarted on 2026-11-28 after the desktop close-out (macOS-only decision; desktop Windows/Linux
  deferred indefinitely): 179 host JS tests, the Android JVM unit tests, the debug/test APKs, the
  on-device native contract test and the **full 20-scene Android sequence** passed on the current
  tree (report `docs/testing/reports/2026-11-28-mobile-lane-restart.md`); that sequence was
  re-passed as **21/21** on 2026-11-29 with the rebuilt App (the new `adopt` scene included,
  12.3 min, every bundle `cleanup_errors=[]`, `host_gate=pending`) — report
  `docs/testing/reports/2026-11-29-tauri-rn-operation-parity.md` (eighth pass). On the current
  candidate the whole **22/22** set passed in one Android run (2026-11-29,
  `.work/android-native-sequence/2026-11-29-g`, 22 bundles offline `integrity_status=passed`), and
  that run caught a host-UI defect rather than a BLE one: the pinned machine surface had grown past
  the screen, so `action-ledger` (its last node) was absent from Android's accessibility tree and
  `ccc-disable-reject` timed out on a fact it could never read. The machine text was compacted and
  the Android driver now asserts the ledger is on screen after every `activate`
  (`PlanError: the pinned surface overflows the screen…`) — report
  `docs/testing/reports/2026-11-29-rn-pinned-surface-overflow.md`. The iOS 22-scene
  sequence has **not** been re-run on this candidate, while the iOS simulator native contract test
  passes
  **48/48** as of 2026-11-29: the two `BlengHostReload` cases were a test-asset misread, not a
  product defect — `initialize()` reports a refusal as the `{ failure }` arm of a *fulfilled*
  result, and the reload bundle now branches on that arm with `isBlengFailure`
  (report `docs/testing/reports/2026-11-29-ios-native-contract-48.md`). A simulator pass is not RF
  evidence. The tracked `ios/Podfile.lock` is
  checkout-relative as of the same day, and `ApplePlatformSession` requests CBCentralManager state
  restoration only when the bundle declares `bluetooth-central`. **Tauri mobile now has Android RF
evidence and no iOS one.** The plugin's `mobile.rs` and the workbench app
(`tests/consumers/tauri-bleng`) serve desktop, iOS and Android; on iOS the simulator app installs
the Apple owner through the shared launcher
(`bootstrap=installed`, `tauri::ios-bootstrap`) but has no Bluetooth, so `adapter` is
`unavailable` there. On the OnePlus PHB110 the plugin's Android half
(`integrations/tauri-plugin-bleng/android/`, registered from Rust; the seam is the platform crate's
`java/` source, not a copy) initializes the platform seam and the plugin's Rust half installs the
owner, and the radio answers:
`tauri::android-scene` prints `android_bootstrap=installed adapter=powered_on`, and
`… radio-gatt.json` drives the real dashboard to scan (real advertisements), connect, discover 21
characteristics and read the fixture's `BleHub` bytes (`scene=passed`), and the fixture's
subscription handshake yields a real notification (`mobile-radio-notify.json`,
`notification=applied`), and the `fff20000` CCCD reads `00 00` before and `01 00` after a
subscription (`mobile-radio-descriptor.json`). A 12 s home/away window
(`android_scene --background-after/--background-for`) showed the App processing a real
notification and its own unsubscribe **before** the host resumed the task, in the same pid; the
sample has no `connectedDevice` foreground service, so no long/Doze/soak claim follows. A
physical iPhone remains
the only missing radio answer; the plugin requests the Bluetooth runtime permissions itself on the host's first BLE call (`initialize`), not at app launch (the dialog's
"Allow" is still a human tap, so radio runs on the lab phone pre-grant with `pm grant`). The sample
apps' display name is `BLEngine` / `BLEngine Workbench` (`productName`); bundle ids stay
`dev.blengine.*`, host tools derive `<productName>.app` from `tauri.conf.json`, and an iOS re-init
needs `pixi run just tauri::ios-project` (CoreBluetooth framework + usage strings). Three iOS
  scenes have paid an extra 9-23 min
  (`link-facts` 1407 s, `ccc-enable-reject` 1168 s, `devices-kinds` 553 s) while the same plan
  standalone runs in 13-36 s. The shape is measured: one press costs `press≈120.6 s` while
  `hittable≈0.1 s`, and `setText` spends ~61 s inside a single element query — XCTest's 60 s units,
  i.e. the device's automation channel degrading and recovering, with no code-level cause found.
  Mitigations: `tap` records `hittable=`/`press=`, a slow phase keeps XCTest's own console tail,
  the iPhone display is checked before any lease (a sleeping screen accepts every command and
  answers none — measured as a device screenshot with luminance 0 while `lockState` said unlocked),
  and no plan waits on a transient state it can prove another way. The `auto-connect` scene also
  states that an *immediate* adoption of the resumed advertisement is its expected answer; the
  fixture used to refuse it, which made the scene a race against the App's own retry timer.
  Those iOS rounds caught six real
  defects: the software keyboard stayed up after `setText` and covered pinned controls
  (`pull-notification` at y≈622 under a keyboard spanning y 578–926) — the title is now the
  App's tap-to-dismiss surface and the driver retires the keyboard after every text entry;
  `linkEnd` still said `operator` while the package's own vocabulary is `requested`; the Apple
  backend decoded a CCCD's value only as `Data` although CoreBluetooth delivers an `NSNumber`;
  a direct CCCD write made CoreBluetooth *assert and abort* — it is now a typed `NotSupported`
  at the dispatch boundary, published as `descriptorWrite=unsupported`; `failureIdentity` let a
  platform detail without a code (`[Android/not reported …]`) beat `domain/code` and discarded
  the only assertable word; and the App matched one full `not_supported` code although the
  supervisor composes it per boundary. Both are now one rule each — `isNotSupported` in the App
  and `is_not_supported` in the host, on the code's terminal segment — and every ledger
  derivation accepts a refusal at either boundary (submission or operation terminal), because
  that is one answer, not a broken record (reports
  `docs/testing/reports/2026-11-26-ios-seven-scenes.md` and
  `docs/testing/reports/2026-11-26-adapter-control-scene.md`). The Android side of the
  scenes whose plans or App behaviour changed was re-run the same day (`disconnect`,
  `descriptor-io`, `auto-connect`, `adapter-control`). Appium (driver, toolchain,
  helper APKs, HANS policy and every recipe) was deleted on 2026-11-23: nothing is kept as a
  fallback diagnostic. Maestro was removed
  2026-11-22; Detox is source feasibility only. HANS (this ROM's process classifier) **is
  enabled** on the lab phone, and the stall recorded against it belonged to the deleted Appium
  UiA2 helper UID — the in-process lane has no such process and the evidence layer refuses a
  HANS receipt. The one process a scene depends on runs a `connectedDevice` foreground service
  exactly while it is backgrounded (measured), which is outside the AOSP freezer's cached band,
  and `background` passes in that state. If the App is ever observed hung, diagnose in this
  order: HANS props → foreground service present in the away window → trace has `notify:resumed`
  → only then an explicitly authorized classification read. Never whitelist a helper or toggle
  HANS globally (report `docs/testing/reports/2026-11-26-hans-rescope.md`).
- ABI is unfrozen and review readiness is not release/Phase exit. Stress remains deferred until a
  functionally converged, human-reviewed, release-shaped candidate exists. The 2026-11-28 closed
  loop ran 17 of 18 steps on one candidate (Android 20/20, four native lanes, the contract test and
  all six artifact consumers); the iOS sequence never admitted a scene because the phone refused to
  enable XCTest automation mode with every readable host switch unattended and the display lit, and
  that state is cleared only by a human reboot + unlock. So the loop is not green and the freeze is
  not earned — report
  `docs/testing/reports/2026-11-28-freeze-loop-second-pass.md`.

## Architecture guardrails

- `crates/blehub` owns canonical `BleHub`, commands/DTOs/events/errors, foreign traits and direct
  ingress; it owns no runtime, worker, timer, mailbox or canonical BLE state.
- `crates/blehub-uniffi` and `crates/bleng-uniffi` each own one final Stable UniFFI image for their
  package line. Never add a duplicate API/image for a test.
- **Tiers.** `crates/` is the library tier: every member is `publish = false`, and the subset with a
  reviewed snapshot (`blehub`, `bleng`, `bleng-supervisor`, the two UniFFI images) is the **freeze
  tier**. Non-frozen libraries may live there too (`bleng-host` = assemble one owner for a Rust
  host, `bleng-protocol` = the serde/TypeScript projection, `bleng-server` = the local single-client
  session, `blehub-backend` = the infrastructure every backend implementation shares); they must own
  no contract and add no snapshot. `integrations/` is the adapter tier and
  may depend on `crates/` but never on `examples/`; a library shared by two adapters belongs in
  `crates/`, never in `integrations/`. `frontends/` is the UI-package tier: React + TypeScript +
  Astryx is the standard for every interface there, and a package may depend on `crates/` and
  `integrations/` but never on `examples/` or `tests/consumers/`. `examples/` holds runnable
  samples and is never released; `tests/consumers/` holds self-contained test hosts that consume
  packages only and never depend on `examples/`. `testkits/` is the test-double tier
  (`blehub-testkit`): neither a product library nor a lane, reachable **only** from
  `[dev-dependencies]`, and itself allowed to depend on `crates/` only. No package tier reaches
  into `tests/`; `tools/tests/test_layering.py` enforces all of it from the declared Cargo edges.
- `bleng-protocol` is the single source of the client protocol schema: `cargo test -p bleng-protocol -- --ignored`
  regenerates `crates/bleng-protocol/ts/`, and the ordinary test run fails when the checked-in files are
  stale. Consumers import the generated files; nobody hand-maintains a second copy of the wire.
- Commands are fire-and-forget. BLeng `begin_*` is a separate bounded submission boundary with async
  wait and independent cancel.
- Backends own native handles, callback correlation, bounded serialized I/O and watchdogs. Native
  submission is not remote delivery; platform cancellation is not rollback; process death is not resource-zero.
- Logging: library, platform and adapter crates emit `tracing` records and install **no** subscriber;
  an application (the CLI, the quickstart, the workbench) installs `tracing-subscriber`. `eprintln!`
  is for CLI output and verbatim evidence/receipt lines (the `bleng: ` receipt prefix host tooling
  greps), never for diagnostics.
- Production backends live under `platforms/`; reusable Rust support under
  `testkits/blehub-testkit`; FFI/artifact consumers stay separate from UI/RF scenarios. Apple
  uses CoreBluetooth directly; Android uses Framework BLE APIs.

### API snapshots are the freeze's mechanical stand-in

The nine reviewed snapshots (`api-snapshots/{rust,kotlin,swift}.txt` for BleHub,
`bleng-*.txt`, `supervisor-*.txt`) are generated from the canonical images and compared in CI by
`binding snapshot-check` / `binding bleng-snapshot-check`. They are not documentation: they are the
thing that fails when a public shape drifts.

Updating them is a **reviewed act**, never a repair:

- allowed: a deliberate public-API change whose DTO/handle/error shape was reviewed, compiled by all
  consumers, and recorded in a report under `docs/testing/reports/`;
- never: running `snapshot-update` to make a red gate green, to land a refactor's incidental output,
  or because a generated file was easier to regenerate than to read;
- the update lands with the change that causes it, so the diff of the snapshots is part of that
  review, and re-adding a removed symbol later is an unfreeze, not a fix.

After the freeze, scenes may still be added (a scene is not ABI); any DTO, handle, error or
snapshot change goes through that review again.

## Research, safety and change discipline

- Use `rg` (ripgrep), not `grep`, for content searches.
- Inspect local source, tests and indexed codegraph first. Label conclusions as verified, inferred or
  unverified. Keep scenario policy above generic helpers.
- Change code in its owning repository. Before adding a helper/entry, check owners, imports, Just
  recipes and discovery; do not create duplicate codecs, registries or runners for symmetry.
- Preserve identity, lease, deadline, permission, error, watchdog, rollback, cleanup and sealed-failure
  contracts. Do not weaken them to make tests pass.
- Do not adopt unknown sessions, kill/restart foreign ADB daemons, flash/reset firmware, toggle DUT
  radio or close unknown Apps. Destructive mobile/RF actions require explicit scope and a fresh lease.
- Use `pixi run just <recipe>`. Ordinary runs do not install tools, accept licenses, request passwords
  or replace SDK/Xcode. Signing, keychain unlock, `sudo` and developer authorization are human-only.

## Git, validation and documentation

- Inspect the worktree first. Preserve unrelated changes; do not stash/reset/clean, commit, push or
  create branches unless explicitly requested.
- Keep one architecture plan. Put durable responsibilities in `docs/research/`, candidate facts in
  `docs/testing/reports/`, and consumer ownership in `tests/consumers/README.md`.
- Start with targeted checks, then relevant combined checks. Report exact commands and results; do not
  infer current passes from old reports, package builds or synthetic tests.
- For tooling/docs run `pixi run just fmt` and `pixi run just lint`; for Markdown run
  `pixi run just docs-check-mermaid` when applicable. Authored Markdown must be UTF-8, fenced,
  conflict-free and free of trailing whitespace.

## Evidence entry points

- Plan: [`.plan/PLAN.md`](.plan/PLAN.md)
- Responsibilities: [`docs/research/cross-cutting/testing-layer-responsibilities.md`](docs/research/cross-cutting/testing-layer-responsibilities.md)
- FFI/backend seams, what the Swift Apple backend still costs and the ordered retirement list: [`docs/research/cross-cutting/backend-ffi-seams.md`](docs/research/cross-cutting/backend-ffi-seams.md)
- ABI freeze readiness (mechanical gates, human review items, what is explicitly not a freeze condition): [`docs/research/cross-cutting/abi-freeze-readiness.md`](docs/research/cross-cutting/abi-freeze-readiness.md)
- Apple gates: [`docs/testing/apple.md`](docs/testing/apple.md)
- Mobile scene lanes (what each lane proves, the order to run after attaching a phone or simulator, and what is explicitly unrun): [`docs/testing/mobile-scene-lanes.md`](docs/testing/mobile-scene-lanes.md)
- RN host ownership: [`docs/research/react-native/react-native-host-tooling-architecture.md`](docs/research/react-native/react-native-host-tooling-architecture.md). Test layering, conventions and guards: [`docs/research/react-native/host-tooling-test-architecture.md`](docs/research/react-native/host-tooling-test-architecture.md). Async/await convenience layer over `begin*`/`wait`/`cancel`: [`docs/research/react-native/pending-operation-layer.md`](docs/research/react-native/pending-operation-layer.md). Background/foreground `background` scene and its declared dwell window: [`docs/research/react-native/background-connection-scene.md`](docs/research/react-native/background-connection-scene.md). Generated signature-level TypeDoc site (derived from specs, never hand-edited): [`docs/research/react-native/typedoc-site.md`](docs/research/react-native/typedoc-site.md). The former RF-lab protocol doc is historical: [`docs/research/archive/react-native-rf-lab-test-architecture.md`](docs/research/archive/react-native-rf-lab-test-architecture.md)
- Functional convergence: [`docs/testing/reports/2026-10-25-core-functional-convergence.md`](docs/testing/reports/2026-10-25-core-functional-convergence.md)
- Historical Appium diagnosis (lane removed 2026-11-23): [`docs/testing/reports/2026-11-10-formal-android-appium-root-cause-diagnosis.md`](docs/testing/reports/2026-11-10-formal-android-appium-root-cause-diagnosis.md)
- Android in-process scene lane (first device pass, root causes): [`docs/testing/reports/2026-11-23-android-native-scene-lane.md`](docs/testing/reports/2026-11-23-android-native-scene-lane.md)
- Historical Appium upstream review (lane removed 2026-11-23): [`docs/testing/reports/2026-11-10-formal-android-appium-upstream-review.md`](docs/testing/reports/2026-11-10-formal-android-appium-upstream-review.md)
- Consumer ownership: [`tests/consumers/README.md`](tests/consumers/README.md). What lives under `tests/` (hosts vs the two data roots vs harnesses): [`tests/README.md`](tests/README.md)
- Package shape and `dist/` delivery: [`docs/research/integrations/packaging.md`](docs/research/integrations/packaging.md). Native (XCFramework/AAR) channel options and recommendation: [`docs/research/integrations/native-package-channels.md`](docs/research/integrations/native-package-channels.md). Package-coordinate naming (the one decision to settle before the first publish): [`docs/research/integrations/package-naming.md`](docs/research/integrations/package-naming.md)

Detailed candidate reports remain under `docs/testing/reports/`; do not duplicate their timelines here.
