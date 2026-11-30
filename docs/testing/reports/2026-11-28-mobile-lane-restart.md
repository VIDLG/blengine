# Mobile lane restarted on the current tree (2026-11-28)

> **Later that day:** `examples/tauri-mobile` was merged with `examples/desktop/tauri` into the one
> `examples/tauri` crate (desktop window + iOS + Android), and the iOS bootstrap was wired and
> measured. See [`2026-11-28-tauri-ios-bootstrap.md`](2026-11-28-tauri-ios-bootstrap.md); paths in
> this report are the state at the time it was written.

Context: the desktop macOS lane closed its last human/device gate today (window launch, real-RF
scenes, two peer-decided write faults) and the retired Tauri line was deleted. By user decision the
project is **macOS-only** — desktop Windows/Linux is deferred indefinitely — and the mobile lane is
now the active one.

This is the first mobile run since wire v5, the dev-fake split and `bleng::PendingOperation`. None of
those touches the mobile image (the trait carries no UniFFI attribute; wire v5 is the desktop schema),
so the expected answer is "unchanged", but the lane had not been re-executed.

## Environment

| Fact | Value |
|---|---|
| Xcode | 27.2 (27B48) |
| Android SDK | present (`ANDROID_HOME` set); Gradle wrapper 9.4.1 |
| Phone | OnePlus PHB110, Android 16, serial `3ac5cc09` (the lab phone; HANS policy unchanged) |
| Peer | nRF52840 DK-A, `jlink:1050252028`, port `/dev/cu.usbmodem0010502520281` |
| Fixture contract/profile | `multifunction-rf-v2-a` (attested image already on the DK) |
| Install/authorization | explicit flags only: `--authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root`; nothing was flashed, reset or uninstalled |

## Gates that ran

| Gate | Result |
|---|---|
| `react-native::formal-host-check` | typecheck + RN autolinking (the formal host resolves `@blengine/react-native-bleng`, no transitional internal dependency) |
| `react-native::formal-host-test` | **18 suites / 179 tests passed** |
| `react-native::bleng-android-unit-test` | Gradle `testDebugUnitTest --offline`, passed |
| `react-native::quickstart-typecheck` | passed |
| `react-native::quickstart-compile` | passed (3 files, 1 component actually transformed by React Compiler) |
| `react-native::api-site-check` | TypeDoc with `--treatWarningsAsErrors`, passed |
| `react-native::formal-host-android-build` | `:app:assembleDebug :app:assembleDebugAndroidTest` passed; APK `64f5ea21…`, test APK `3feb4bb1…` |
| `react-native::formal-host-android-native-test 3ac5cc09` | `android_instrumentation=passed` (`HybridBlengCentralInstrumentedTest` on the physical phone) |
| `react-native::formal-host-android-managed-scan …` | `formal_android_managed_scene=passed scene=scan` (12 s) |

## A real defect the restart found: the autolinking cache pins absolute paths

The first Android build failed at configuration:

```text
Configuring project ':react-native-safe-area-context' without an existing directory is not allowed.
The configured projectDirectory
'/Users/vision/projects/blehub/tests/consumers/react-native-bleng/node_modules/react-native-safe-area-context/android'
does not exist, can't be written to or is not a directory.
```

The repository directory is `…/blengine`; `…/blehub` is the previous name. The stale absolute path
came from a **generated** file, `tests/consumers/react-native-bleng/android/build/generated/autolinking/autolinking.json`,
which survives a directory move and is what Gradle configures the autolinked projects from. Nothing
in the source tree pointed at the old path (the only other hits were iOS build outputs and
`ios/Podfile.lock`).

Fix, and the hardening: `tools/react_native/autolinking_cache.py` reads that cache, names every
absolute path that leaves the checkout, and removes the generated directory so the next build
regenerates it — wired as the first step of `react-native::formal-host-android-build`
(`rn_autolinking_cache=absent|fresh|stale|cleared`). `--check-only` refuses instead of clearing when
a pure gate is wanted. Seven unit tests pin it, including the two shapes that a naive check gets
wrong:

- the boundary is the **repository root**, not the consumer directory — `node_modules/@blengine/react-native-bleng`
  is a symlink into `integrations/`, so checking only the consumer directory reports a false stale
  (the first version of this guard did exactly that against the real cache);
- the comparison is **lexical** (`Path::relative_to`), so a symlinked package is judged by the path
  Gradle consumes rather than by where it resolves.

A rebuild after the guard cleared the cache produced byte-identical APKs (`64f5ea21…`,
`3feb4bb1…`), so clearing a generated cache costs time, not reproducibility.

**Still open in the same family:** `tests/consumers/react-native-bleng/ios/Podfile.lock` is tracked
and pins `:path: "/Users/vision/projects/blehub/.work/staged/apple-bleng-react-native/…"` — the same
rename, in a committed file. The iOS lane needs either a relative `:path` in the Podfile (so the lock
is checkout-independent) or an explicit pods refresh; see the follow-up below.

## Managed scan receipt

```text
formal_rn scenario=scan marker=idle
formal_rn scenario=scan marker=started
formal_rn scenario=scan marker=scan:running
formal_rn scenario=scan marker=scan:advertisement-matched
formal_rn scenario=scan marker=scan:stopped
formal_rn scenario=scan marker=closed
formal_rn scenario=scan phase=scene status=passed phase_elapsed=12s kind=scan
```
```text
formal_android_managed_scene=passed scene=scan scope=formal-android-managed-scan
host_gate=pending rf=scan-ui-observation
```

`result.json` for the run (`1798bfab-fea5-4972-bee8-b9646177b4e9`): `status=passed`,
`scenario_status=passed`, `fixture_status=passed`, `phone_status=passed`, `session_status=passed`,
`cleanup_errors=[]`, `cleanup_order` complete through `cleanup.complete`, and the fixture's own close
proof `proof_method=btp-gap-controller-info-advertising-bit-clear` with
`advertising_inactive=true`, `resources_closed=true`, `resource_identity=jlink:1050252028`.
`host_gate=pending` is the tool's honest statement that a single scene is one observation, not the
whole host convergence gate.

## The 20-scene Android sequence

Run on the same phone and peer after the scan scene, output `.work/android-native-sequence/2026-11-28-e`:

```text
scene_sequence=passed scenes=scan,notification,indication,background,io,link-facts,disconnect,
descriptor-io,devices-query,devices-kinds,adapter-control,connect-failure,auto-connect,
cancellation,write-reject,ccc-enable-reject,ccc-disable-reject,passive-disconnect,recovery,recovery-ten
```

**20/20 passed in 724 s (12.1 min)**, every scene `status=passed` with `scenario_status=passed`,
`fixture_status=passed`, `phone_status=passed`, `cleanup_errors=[]`, and the fixture's own close
proof `btp-gap-controller-info-advertising-bit-clear` / `advertising_inactive=true`.

| Scene | s | Scene | s |
|---|---|---|---|
| scan | 21.7 | devices-kinds | 22.5 |
| notification | 27.7 | adapter-control | 20.1 |
| indication | 26.7 | connect-failure | 60.5 |
| background | 63.2 | auto-connect | 25.6 |
| io | 29.4 | cancellation | 30.8 |
| link-facts | 26.1 | write-reject | 31.2 |
| disconnect | 34.0 | ccc-enable-reject | 31.6 |
| descriptor-io | 30.2 | ccc-disable-reject | 43.7 |
| devices-query | 23.5 | passive-disconnect | 33.8 |
| recovery | 42.7 | recovery-ten | 99.4 |

## iOS lane: the tracked Podfile.lock, and two defects behind it

The Android restart left one iOS defect of the same family: the tracked
`tests/consumers/react-native-bleng/ios/Podfile.lock` pinned
`:path: "/Users/vision/projects/blehub/.work/staged/apple-bleng-react-native/…"` — the pre-rename
checkout. Three fixes, in the order they were needed:

1. **The lock is checkout-independent now.** The Podfile's staged root default is a relative string
   (`../../../../.work/staged/apple-bleng-react-native`) and the consumer tool passes
   `STAGING_ROOT_FOR_PODS = os.path.relpath(RN_STAGED_ROOT, IOS_ROOT)` for `pod install`. CocoaPods
   records an external `:path` verbatim, so the tracked lock now contains only relative paths
   (`rg '/Users/' ios/Podfile.lock` is empty). Unit tests pin the pods environment.
2. **`ios/.xcode.env.local` was stale too.** It is git-ignored and RN-generated, and it pinned
   `/Users/vision/projects/blehub/.pixi/envs/apple-ci/bin/node`; every Pods script phase then failed
   with `…/node: No such file or directory`. The consumer tool now writes it from the node it
   resolved (`_write_xcode_node_binary`), with two unit tests. Note the ordering: the file is part
   of the Pods-preparation receipt, so writing it after a refresh invalidates the receipt — the
   write happens before `_prepare_pods`.
3. **A real backend crash, found by the simulator tests.** `ApplePlatformSession` always passed
   `restoreIdentifier: defaultRestoreIdentifier` to `CBCentralManager`, and CoreBluetooth raises
   `NSInternalInconsistencyException` ("State restoration … only allowed for applications that have
   specified the bluetooth-central background mode") when the process bundle does not declare that
   mode — which is exactly a logic-test bundle. Two native tests crashed and the runner restarted.
   The session now asks the bundle (`restoreIdentifier(backgroundModes:)`), so a host without the
   mode keeps working without restoration instead of crashing; the App's `Info.plist` already
   declares `bluetooth-central`, so the product keeps it. A native unit test pins the decision.

### Simulator native contract test

```text
formal-host-ios-native-test 633606C2-89B2-4707-9CF7-2FEF326D7100
Executed 48 tests, with 3 failures (0 unexpected)
```

45 pass, including the new restore-identifier test, and the two CBCentralManager crashes are gone.
The remaining failures are **not** from today's changes and are open:

| Test | Assertion |
|---|---|
| `testRCTHostReloadPreservesOldCleanupFailureAndRejectsNewJSStartup` | `"start-resolved"` ≠ `"start-rejected"` — with a failing old cleanup the replacement JS start should be rejected, but it resolves |
| `testRenderedHostReloadDisplaysOldCleanupFailureWithoutStartingNewBackend` | `Fabric subtree did not expose rendered status: failed`, then the same `start-resolved` mismatch |

The harness loads a bundled `BlengHostReload.jsbundle` (not Metro), so this is a native gating
question, not a missing packager. It needs its own diagnosis; nothing was relaxed to make it green.

## Tauri mobile lane: prepared, and now building

`examples/tauri-mobile` already carried the app-side sample and the deferred-owner contract
(`install_owner` / `deliver_backend`), and the plugin's `mobile.rs` is the only platform-specific
piece. What can be checked without a generated platform project is green on the host toolchain:

```text
cargo check --manifest-path examples/tauri-mobile/Cargo.toml --lib --bins
cargo check … --target aarch64-apple-ios        --lib
cargo check … --target x86_64-apple-ios         --lib
cargo check … --target aarch64-linux-android    --lib
cargo check … --target x86_64-linux-android     --lib
pixi run just desktop::mobile-test              # 3 tests, mock runtime, fake backend
```

These run **outside** `pixi run`: the pixi toolchain has no std for the mobile targets, which is why
`desktop::mobile-app-check` fails closed there (its message says so; it is not a red gate).

### The CLI, and what `init` produced

```text
cargo install tauri-cli --version '^2' --locked --root .work/tools/tauri-cli   # v2.12.6, 1m46s
ln -sf <repo>/.work/tools/tauri-cli/bin/cargo-tauri /opt/homebrew/bin/cargo-tauri
```

The symlink is not cosmetic: `tauri ios build` generates an Xcode phase that shells out to
`cargo tauri ios xcode-script`, so the binary must be on the PATH Xcode inherits. It points at a
repo-local install; delete the link to undo. (`cargo install`'s default root would be
`~/.cargo/bin`, which does not exist on this machine — cargo comes from Homebrew rustup.)

```text
cargo tauri ios init --ci --skip-targets-install      # → gen/apple/bleng-mobile.xcodeproj
cargo tauri android init --ci --skip-targets-install  # → gen/android/bleng_mobile
```

Three things the CLI does not document, found by running it:

1. **`beforeBuildCommand` does not run in the app directory.** A hook that printed `pwd` wrote
   `/Users/vision/projects/blengine/examples` — the app's *parent*. `pnpm --dir ../desktop/ui` —
   although correct relative to the config file, where `frontendDist` resolves — failed. The config
   now tries both candidates (`cd ../desktop/ui 2>/dev/null || cd desktop/ui`).
2. **Android refuses version `0.0.0`** (“must be at least `0.0.1`”); the sample moved to `0.0.1`.
3. **Gradle 9.6.1 is not downloadable here.** The wrapper's URL redirects to `github.com`, which this
   sandbox cannot reach (20 s timeout, also for plain `curl`). The same artifact came from a
   reachable mirror and was placed in the wrapper's own cache directory; no checksum is configured
   in the generated wrapper, so this is a distribution fetch, not a substitution of the build.

### Builds and launches

| Platform | Artifact | Run |
|---|---|---|
| iOS simulator (arm64, debug, unsigned) | `examples/tauri-mobile/gen/apple/build/arm64-sim/Bleng.app` | `simctl install` + `launch dev.bleng.mobile` → pid, no error lines; WebView created |
| Android (universal debug APK) | `gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk` | `tools.android.install_apk` (the RN lane's push → `pm install -r` as root → cleanup path), `am start -n dev.bleng.mobile/.MainActivity` → pid 28762, Chromium/WebView process started |

Screenshots (not evidence of BLE, and not inspected programmatically):
`.work/evidence/tauri-mobile-{ios,android}-launch.png`.

Both builds pass `--config '{"build":{"beforeBuildCommand":"true"}}'` because the dashboard was
built beforehand by `desktop::web`; the sample's own hook stays in the config for dev and for a
complete-toolchain build.

### What this does and does not prove

Proves: the generated Xcode/Gradle projects, the Rust app crate and `tauri-plugin-bleng` compile and
link for iOS and Android, and both start without crashing.

Does **not** prove: any BLE behaviour. `install_owner` still has no caller, so the plugin holds its
empty state and every command waits — the documented deferred contract, visible as “no radio” in
the UI. The missing piece is the platform bootstrap that builds the app's own
`AppleBleBackend`/Android backend and delivers it:

1. iOS needs a **mobile** Apple launcher — `crates/bleng-host/apple-launcher` is `.macOS(.v13)` and
   cannot serve iOS;
2. Android needs the app's Kotlin side to construct the UniFFI foreign backend and hand it to Rust
   (the same image the RN adapter uses).

That FFI seam is the lane's next real work; the RN lane's device results do not transfer to it.

## Not run here

- The **iOS 20-scene / device** lanes. The simulator consumer built and its native contract test ran
  (45/48, see above); no iPhone lane, no iOS managed scene, no iOS RF.
- `react-native::formal-host-ios-ui-test` (the Release UI gate).
- Companion lanes (`companion-presence`, `companion-association`, `companion-peer-leaves`): the last
  one is explicitly human-in-the-loop (carry the DK out of range).
- Any soak/stress property.
- Any Tauri mobile **BLE** behaviour: the platform projects build and the apps launch, but
  `install_owner` still has no caller, so no command has ever reached a radio through the plugin.

## Commands

```text
pixi run just react-native::formal-host-check
pixi run just react-native::formal-host-test
pixi run just react-native::bleng-android-unit-test
pixi run just react-native::quickstart-typecheck
pixi run just react-native::quickstart-compile
pixi run just react-native::api-site-check
pixi run just react-native::formal-host-android-build
pixi run just react-native::formal-host-android-native-test 3ac5cc09
pixi run just react-native::formal-host-android-managed-scan \
  --device 3ac5cc09 --app-id com.blehubblenghost --activity com.blehubblenghost.MainActivity \
  --apk …/app-debug.apk --apk-sha256 64f5ea21… \
  --test-apk …/app-debug-androidTest.apk --test-apk-sha256 3feb4bb1… \
  --fixture-contract …/contracts/multifunction-rf-v2-a.json \
  --fixture-profile …/profiles/multifunction-rf-v2-a.json \
  --fixture-port /dev/cu.usbmodem0010502520281 --fixture-resource-identity jlink:1050252028 \
  --output .work/rn-android-managed/2026-11-28-scan \
  --authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root
pixi run just react-native::formal-host-android-managed-sequence \
  --output .work/android-native-sequence/2026-11-28-e --device 3ac5cc09 \
  --app-id com.blehubblenghost --activity com.blehubblenghost.MainActivity \
  --apk …/app-debug.apk --apk-sha256 64f5ea21… \
  --test-apk …/app-debug-androidTest.apk --test-apk-sha256 3feb4bb1… \
  --fixture-contract …/contracts/multifunction-rf-v2-a.json \
  --fixture-profile …/profiles/multifunction-rf-v2-a.json \
  --fixture-port /dev/cu.usbmodem0010502520281 --fixture-resource-identity jlink:1050252028 \
  --authorize-install --authorize-fixture-start --authorize-bluetooth-permissions --use-root
```
