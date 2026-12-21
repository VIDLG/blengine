# BLEngine test peripherals

[English](README.md) · [简体中文](README.zh-CN.md) · [Fixture ownership](../../docs/research/peripheral/peripheral-provider-ownership.md)

The [nRF52840 Multifunction Fault v2 fixture](nrf52840/README.md) is the active RF peripheral. A Mac coordinates physical DKs with Android and iPhone Centrals running React Native, Flutter or Tauri, and with macOS CoreBluetooth Centrals. The fixture is test-only. BLEngine ships no Peripheral API.

## What lives here

- `pixi.toml` and `pixi.lock` pin a reviewed, test-only `nrfix` wheel under `tests/peripherals/wheels/<sha256>/`. A standalone checkout needs no sibling repository or `sys.path` changes.
- [Profiles](nrf52840/firmware/profiles/) and [contracts](nrf52840/firmware/contracts/) are frozen A/B inputs. Each live session needs fresh proof of the installed image.
- BLEngine's [DirectFixture subclass](nrf52840/direct_fixture.py) handles scene file handoffs. BLEngine coordinates test hosts and verifies [RF evidence](../../tools/rf/evidence.py). [Tests](nrf52840/tests/) run without hardware. Generic BTP/fault emulators and synthetic fixture resources live in `nrfix.testing`; local [support files](nrf52840/support/) keep only BLEngine-specific scene helpers.

`nrfix` (`src/nrfix/`, `firmware/`, `profiles/`) is the sole source for the pure-Python direct BTP driver, protocol codecs, native physical lock, A/B declarations and installed-image bindings (AutoPTS and `socat` have been retired). Never open a second transport on a leased DK.

Run `python -m tools.rf` and `python -m tools.rf.evidence` in fresh processes. Before SDK import, [`rf_runtime()`](../../tools/fixture_runtime.py) rejects preloaded `nrfix` or `nrftest` modules and checks the installed version, file list and bytes (including assets) against the wheel. Its temporary bytecode cache isolates even lazy imports during fault replay. `-B` alone still reads old caches. Later `runtime_identity()` checks reject a changed pin.

## Offline candidate replay

[`tools.rf.candidate_replay`](../../tools/rf/candidate_replay.py) accepts a reviewed `nrfix` host bundle and an independently retained SHA-256 of its `manifest.json`. The bundle contains executable code. Only run bundles from a trusted source on a compatible host. Supply the slot and protocol explicitly.

```sh
pixi run python -m tools.rf.candidate_replay /path/to/frozen-host --pin HOST_PIN --slot a --protocol candidate
```

The verifier checks the pinned SDK, both bundled Profiles, the selected slot and each input before launching the private copy. The reviewed manifest determines the report schema. Historical bundles without `schema_version` produce v1 only. Subsequent bundles specify `schema_version` 2 through 8. A report cannot change its own verification requirements.

- `candidate` verifies four simulated ATT rejections, including the ticket and terminal status digests, and session cleanup. Schema 2 also checks the image and Profile observed in each HELLO, two held reads released on the same connection, and nine updates. The verifier compares the handles, database epochs, ATT bytes and readbacks, including silence after disabling the CCC and the separate indication confirmation.
- Schema 3 adds a separate `persistence` run. It checks the advertising and scan-response bytes against the pinned slot, ten consecutive reconnects with retained characteristic values and cleared subscriptions, and a final restart followed by passive shutdown. Restart counters, generations and ATT reads are checked individually.
- Schema 4 adds `service_changed` on an independent simulated connection. The verifier checks the Service Changed indications and confirmations for adding and removing the fixture test service, discovery results, invalidation of the retired handle, three CCC values and the original challenge readback. The real Android probe still needs its own evidence of cache invalidation and rediscovery.
- Schema 5 keeps the schema 4 scenarios and requires the pinned `nrfix` wheel and `nrfix` version key. Schemas 1–4 use the archived `nrftest` wheel with its original digest. The two packages share version `0.2.0` and cannot be interchanged.
- Schema 6 adds `notification_tx` and pins the `candidate_wire.py` decoder. The verifier checks the last eight of twelve updates, the original notification bytes, four evictions, ten controller completions and one delayed completion. It requires the unobserved Zephyr TX callback counters to remain zero. Controller accounting alone cannot establish application delivery.
- Schema 7 adds `gatt_reset`. In ten cycles on one persistent session, the simulator modifies the table, disconnects, explicitly clears it and restores the frozen Profile. The verifier checks generations, database epochs, the 9- and 23-attribute counts, advertising state, restart counts and shutdown. It derives the expected baseline from the pinned Profile and checks that three CCCs are zero, the write-only value rejects reads and the temporary service handle is invalid.
- Schema 8 pins `dk_access.py`, which owns UART access and startup checks. Offline `candidate` runs its idle check on the simulator and records `idle_probe` as generation, mode and four capability bytes. The `zephyr-v2` replay has `idle_probe` set to null. Offline replay never opens USB.
- Use the negotiated GAP byte to interpret the 16-byte control owner. GAP `5` and `7` use the supplied identity unchanged. GAP `15` or `31` requires `open_fresh()` and binds the first four bytes to the little-endian opening generation. The remaining twelve bytes cannot all be zero. Keep the scene UUID for Apple handoffs. Check the prefix on the first advertisement and keep the same owner across persistent reconnects. GAP `7`, `15` and `31` support persistent advertising. GAP `31` adds `END_LINK` for a witnessed, fixture-initiated disconnect.
- `zephyr-v2` uses the bundled SDK emulator and checks that the candidate refuses the old query. Its publication, reconnect, Service Changed, notification history and GATT reset fields are null when present.

The `nrfix-offline-replay` output is scoped to local simulation. Installed firmware, live RF, Central cancellation and application delivery require independent evidence. No additional wheel is installed and the active RF path is unchanged.

## Physical Apple comparison

[`tools.rf.candidate_apple`](../../tools/rf/candidate_apple.py) runs one authorized macOS RF scene on an already installed DK. It opens the configured serial port, advertises and exercises the GATT server. It never flashes, resets or tries another protocol. Choose `candidate` for the Rust image or `zephyr-v2` for the reference image. Use the same slot, reviewed schema 8 host bundle, independent manifest pin, Profile and Apple test build on both runs. The SDK is checked by `rf_runtime()` against the pinned wheel. Both paths load the DK adapter from a verified private copy. Only the Rust path loads the candidate client. Keep the raw logs and device bindings in a new, private `.work/` directory for each run.

```sh
pixi run python -B -m tools.rf.candidate_apple /path/to/frozen-host --pin HOST_PIN --slot a --protocol candidate --scene gatt --output .work/comparison/rust-gatt
```

- `gatt` checks read, write with response, readback, independent notification and indication receipts, and ATT `0x0e` for read, write, CCC enable and CCC disable. The four retained fault records can occupy the candidate's slots for 60 seconds. A busy response fails the attempt. Allow the retention period to pass before starting another fault scene.
- `cancellation` holds a real read, cancels the queued second read, releases the original, then reads again. Both scenes check one firmware restart after disconnect, Central disposal and passive fixture shutdown. Use the same protocol as the installed image and a fresh directory for every scene. Switching images is a separately authorized `nrfix` operation.

Keep each successful `passed.json` SHA-256 outside its evidence directory. After the matching `zephyr-v2` run, compare the two local receipts offline. The comparison checks the accompanying logs, handoffs, closures, physical identity, distinct sessions and boots, host manifest, Apple executable, Profile and operation facts. It does not replay physical radio traffic. Only the final summary omits local device identities.

```sh
pixi run python -B -m tools.rf.candidate_compare --candidate .work/comparison/rust-gatt RUST_PASS_PIN --reference .work/comparison/zephyr-gatt ZEPHYR_PASS_PIN --host-manifest /path/to/frozen-host/manifest.json
```

### Managed scenes with the Rust CLI

For an explicitly authorized Rust DK A, use `--fixture-backend native` with `scene` or `sequence`. The backend flag is mandatory: use `zephyr-v2` only for the reviewed reference path and never rely on an implicit default. Do not mix the two sets of inputs. Use the verified CLI, SWD worker, matching build and frozen host, a fresh idle snapshot, and the current private `rust-idle-v1` binding created by [`nrfix dk bind`](../../../nrfix/crates/nrfix/README.md#原生-dk-交付). The binding proves the physical DK and boot without opening a second live transport; it is not an Apple RF reference. Historical evidence may still use the Python `candidate_apple` binding when its verifier explicitly requires it. The Rust CLI owns every live DK transport. No flashing or reset is requested.

```sh
pixi run python -B -m tools.rf sequence --surface flutter --platform ios \
  --fixture-backend native --tier full --device DEVICE --app APP --app-tree-sha256 APP_PIN \
  --dk-a-identity DK_A_ID --native CLI CLI_PIN --frozen-host HOST HOST_PIN \
  --image BUILD MANIFEST_PIN --snapshot IDLE_PIN --worker WORKER WORKER_PIN \
  --binding-kind rust-idle-v1 --binding PRIVATE_BINDING BINDING_PIN --output NEW_ROOT \
  --authorize-install --authorize-fixture-start --authorize-verify-flash
```

For daily development feedback replace `--tier full` with `--tier quick`; it runs `io`, `disconnect` and `write-reject` only and is not a gate. For one scene replace `sequence` and the tier with `scene` and `--scene io`. For Android replace the platform and App arguments with `--platform android --apk APK --apk-sha256 APK_PIN --authorize-bluetooth-permissions --use-root`. Use `--release-before-install` on iOS only for the authorized development host. Never open a second transport during the batch. A verification failure requires checking the actual DK state before starting a fresh attempt.

```sh
pixi run python -B -m tools.rf.verify_native_mobile NEW_ROOT --managed --pin INDEX_SHA256 \
  --source HOST --binary CLI --image BUILD --binding-kind rust-idle-v1 \
  --binding PRIVATE_BINDING BINDING_PIN
```

Keep the signed App, session, per-scene manifests and boundary files together. Keep `NEW_ROOT.private` local. This directory may contain raw witnesses. A single child or a standalone probe cannot prove release of a managed session. The [speed report](../../docs/testing/reports/2026-12/2026-12-20-managed-speed.md) records the six-host quick and full runs. The [full matrix replay](../../docs/testing/reports/2026-12/2026-12-20-managed-speed.md) checks six pinned `index.json` files in physical order.

### Mobile probes with the Rust CLI

The [native mobile probe](../../tools/rf/native_mobile.py) runs one scene on DK A. The supported scenes are listed in the [mobile guide](../../docs/testing/mobile-scene-lanes.md#6-standalone-mobile-rf-probes). Select `rn`, `flutter` or `tauri` with `--surface`. Use a regular candidate image, its matching frozen host, a separately verified CLI, a pinned App and a current idle snapshot. The Rust CLI holds the DK lock and UART. BLEngine manages the phone, validates App receipts and checks the native terminal or publication. The reviewed Python coordinator still runs in its own environment.

```sh
pixi run python -B -m tools.rf probe --probe native --surface flutter --platform ios --scene notification --device DEVICE --app APP --app-tree-sha256 APP_PIN --dk-a-identity IDENTITY --native CLI CLI_PIN --frozen-host HOST HOST_PIN --image BUILD BUILD_PIN --snapshot IDLE_PIN --authorize-install --authorize-fixture-start --output NEW_DIR
pixi run python -B -m tools.rf.verify_native_mobile NEW_DIR --pin MANIFEST_PIN --source HOST --image BUILD --binary CLI --binding PYTHON_RUN PYTHON_PIN --swd BEFORE BEFORE_PIN AFTER AFTER_PIN WORKER_PIN
```

On Android replace `--platform ios --app APP --app-tree-sha256 APP_PIN` with `--platform android --apk APK --apk-sha256 APK_PIN --authorize-bluetooth-permissions --use-root`. On iOS use `--release-before-install` only with permission to terminate the identified development host in the target installation. All phone sessions use a fresh lease. Use an App supporting the current identity handshake. Leave unknown Apps running.

Pin `manifest.json` independently. The live result awaits offline verification. Match a frozen Python reference on the same boot and full SWD checks immediately before and after the probe. Keep the whole output private on the original machine. The [original matrix](../../docs/testing/reports/2026-12/2026-12-18-native-mobile.md) covers 18 probes. The [second matrix](../../docs/testing/reports/2026-12/2026-12-19-native-mobile-rejections.md) covers 36 consecutive probes with the same six App binaries. The [I/O, advertising and reconnect report](../../docs/testing/reports/2026-12/2026-12-19-native-mobile-reconnect.md) covers the 66, 78 and 96 probe matrices. The [candidate 19 matrix](../../docs/testing/reports/2026-12/2026-12-19-native-mobile-recovery.md) adds fixture-initiated link ends. These standalone probes leave `host_gate_status` pending.

A scan or withdrawal uses a ten-second witnessed advertising window. For `cancel-connect`, `auto-connect` and `inventory-adopt`, the coordinator starts a second CLI owner only after verifying the first owner's retirement and an unchanged idle snapshot. The expected number of connections is zero, one and two respectively. Use new output paths and keep the sibling `NEW_DIR.private` with raw witness files local. Allow the entire scene to complete before the independent post-run readback. Never reopen the same endpoint while a window is active.

For `recovery` and `recovery-ten`, use a CLI with `end-link` and firmware with GAP `31`. Keep the same App session throughout. After a read, the `drop` handoff authorizes one end for the connected generation. Only a successful idle inspection can supply the opening snapshot for the next `resume`. Each cycle must report an unrequested App disconnect. A failed handoff stops the series. Never authorize another end from the same notice.

The CLI prepares a reject decision before the App submits its request. The coordinator waits for the App handoff and the captured ticket, then submits `release` once. A rejected write must leave the old value intact. The App issues a separate successful write and reads back its value. A rejected CCC enable must permit a new subscription and a matching notification. A rejected disable leaves the peripheral CCC enabled. Replay reports `after_rejected_disable` as `delivered` only if the App observed the second value. The `unverified` branch requires the failed observation, unchanged count and successful final disable. Neither branch is selected from the platform name.

### Two native DKs

For a short peer-free preflight, use [Rust DK readiness](nrf52840/README.md#rust-dk-readiness). The standalone CLI and two sealed images are sufficient. The mobile probes below additionally require the pinned test SDK, frozen hosts and App evidence.

Use `--probe native-pair` or `--probe native-overlap` with the native CLI and A inputs above. Omit `--scene`. Pass both canonical device identities and all three additional B inputs together.

```sh
--dk-b-identity DK_B_ID --b-frozen-host HOST_B HOST_B_PIN --b-image BUILD_B BUILD_B_PIN --b-snapshot B_IDLE_SHA256
```

Verify the installed images first. Each board needs its own approved Profile, image, frozen host and fresh idle snapshot. The two builds share a source snapshot, toolchain inputs and CLI. Each CLI process owns one lease and UART. `native-overlap` observes one B `HELD` event, then requires the App to read A before releasing the same ticket on B. A missing or uncertain handoff ends the attempt. Recheck both boards before running again.

For individual replay add `--b-source HOST_B --b-image BUILD_B --b-binding PYTHON_RUN_B PIN_B --b-swd BEFORE_B PIN_B0 AFTER_B PIN_B1 WORKER_PIN`. For a [full dual matrix](../../docs/testing/reports/2026-12/2026-12-20-native-mobile-dual-rust.md) use `--index` with both boundary lists and omit both `--swd` options. Each board needs a separate same-boot reference. Require `close_context_verified=true` for new v3 runs. The v2 format is limited to explicit historical matrix replay. A failed close retains the pending stage and available per-board evidence. Keep the raw receipts private.

### Mixed dual-link probes

Use `--probe native-pair` or `--probe native-overlap` with the native probe arguments above. Omit `--scene` and add `--dk-b-identity` with the canonical identity of the Zephyr reference. Select different physical boards. A uses the pinned CLI and Rust image, B uses the reviewed wheel and Zephyr v2. Confirm both ports are idle and use a fresh evidence directory per attempt. RN and Flutter need a build that accepts the current `dualProbe` target. Tauri uses the Dashboard plan. The probes do not change firmware or revoke permissions.

`native-pair` checks that B can still be read after A disconnects. `native-overlap` checks the same B ticket on both sides of a completed A read before allowing B to finish. A failed or uncertain handoff ends the attempt. Preserve its evidence, check each board separately and wait for any outstanding lease to expire before a fresh attempt. Never treat CLI exit as proof that the board is idle.

Use the normal `--swd` replay with A's same-boot binding and two adjacent readbacks. The [mixed matrix](../../docs/testing/reports/2026-12/2026-12-19-native-mobile-dual.md) also checks the B startup, original read ticket, passive close, session uniqueness and continuous physical identities across six hosts. Keep raw receipts and identifiers private.

### Compare a native matrix with Zephyr

Use the same DK A, phones, App binaries and Profile. Run the full managed Zephyr sequence once per host under `REFERENCE/<surface>-<platform>/`. Keep its `session/` and all 18 scene directories together. Inventory the six hosts with `pixi run python -B -m tools.rf.verify_native_mobile --zephyr REFERENCE` and record the fingerprint separately after review. This command only inventories the files.

For a comparison, add `--zephyr REFERENCE FINGERPRINT` to the [v6 matrix replay](../../docs/testing/reports/2026-12/2026-12-19-native-mobile-recovery.md). The [comparator](../../tools/rf/mobile_compare.py) verifies both sets of receipts and compares observations, including write limits, fault decisions and delivery after a refused disable. A difference returns a nonzero exit code. Standalone probes keep the host gate pending.

### Compare native and Python hosts on one DK boot

For an authorized DK with the Rust candidate already installed, run `candidate_apple --protocol candidate` as above, then run [native_apple](../../tools/rf/native_apple.py) on the same slot and boot. Leave at least the full 60-second receipt retention period after a fault scene. Use fresh private directories for each run. Obtain reviewed copies of the native executable, DK build manifest and schema 8 host bundle, with their independent SHA-256 pins. The native process alone owns the DK lease and UART. BLEngine runs the same Apple test and coordinates the application handoffs.

```sh
pixi run python -B -m tools.rf.native_apple HOST_DIR --pin HOST_PIN --slot a --scene gatt --native NATIVE_BIN NATIVE_PIN --candidate-manifest DK_MANIFEST DK_PIN --output .work/comparison/native-gatt
pixi run python -B -m tools.rf.native_compare --native .work/comparison/native-gatt NATIVE_PASS_PIN --python .work/comparison/rust-gatt PYTHON_PASS_PIN --source HOST_DIR --binary NATIVE_BIN --manifest DK_MANIFEST --central APPLE_TEST_BIN
```

For `cancellation`, change both scene selections and evidence directories. Keep the `rf_timeout` executable for this pair and `rf_gatt` for the GATT pair. The [offline checker](../../tools/rf/native_compare.py) reads the original executables as data, checks the two pinned `passed.json` files, and recomputes the native connection binding from the private Python record. It validates distinct sessions, handoffs, terminal outcomes, publication evidence and passive closure. It accepts native v2 receipts. Earlier runs lack the required binding. Keep the raw evidence private. See the [physical comparison report](../../docs/testing/reports/2026-12/2026-12-18-apple-native-gatt.md).

### Candidate stream batches on macOS

Use [candidate_stream](../../tools/rf/candidate_stream.py) on an authorized DK running the Rust candidate. Supply the verified schema 8 host bundle for the installed image, its independently retained manifest digest, and a new evidence directory. The runner checks the pinned SDK and Profile, leases the selected DK, and launches the Rust Apple GATT test. It has no flash or reset step.

```sh
pixi run python -B -m tools.rf.candidate_stream run /path/to/frozen-host --pin HOST_PIN --slot a --mode notification --size 100 --batches 10 --output .work/streams/notifications
```

Choose `notification` or `indication` for sequential delivery. `read-first` and `publish-first` also submit a read on the independent read-only characteristic. They control submission order and record which callback reached the test first. Each batch has 1–100 values and its own connection, subscription and session. A run accepts 1–10 batches. The 20-byte values contain the session UUID and a run-wide counter. The fixture must report the matching publication and either a per-value HCI completion or a confirmed indication. After unsubscribe the runner verifies a store-only update and a 300 ms quiet window. Failure stops the run and leaves partial evidence in place. A returned `FailedAfterStore` or `Unknown` terminal is saved in `failed-publication.json` before cleanup. Inspect the evidence before starting a new attempt. See the [DK A results](../../docs/testing/reports/2026-12/2026-12-17-apple-candidate-stream.md).

Retain the printed SHA-256 of `passed.json` independently. Verify the complete run offline with the same manifest. Verification reads local files only. Keep `binding.json`, `host.log` and the other raw evidence private.

```sh
pixi run python -B -m tools.rf.candidate_stream verify .work/streams/notifications --pin PASS_PIN --host-manifest /path/to/frozen-host/manifest.json
```

### Apple scenes with the PyO3 candidate

[The PyO3 runner](../../tools/rf/pyo3_apple.py) checks the reviewed native wheel against its own external digest, the complete RustBuild, frozen host, Apple test and previous idle snapshot. Use a separate macOS arm64 CPython 3.13 process with the GIL enabled. The coordinator keeps its pinned pure Python wheel. The isolated worker loads only the reviewed candidate package files with `-IBS` and owns the only DK transport. Never install this same-name candidate into the coordinator environment.

```sh
pixi run cargo test --locked --offline -p bleng-backend-apple --test rf_gatt --no-run --target-dir .work/cargo-target/p5-wheel
pixi run python -B -m tools.rf.pyo3_apple run HOST_DIR --pin HOST_PIN --slot a --image DK_DIR DK_PIN --wheel NATIVE_WHEEL WHEEL_PIN --central APPLE_BIN APPLE_PIN --snapshot IDLE_SHA256 --output NEW_DIR
pixi run python -B -m tools.rf.pyo3_apple verify NEW_DIR --pin PASS_PIN --source HOST_DIR --image DK_DIR --wheel NATIVE_WHEEL --central APPLE_BIN --binding PYTHON_RUN PYTHON_PASS_PIN
```

The default `--scene read-once` reads the frozen read-only value, disconnects and verifies disposal. For a wheel with `GattChannel`, choose `--scene gatt` for reads, writes, four rejections, notification and indication, or `--scene cancellation` for the held read and cancellation of the queued read. Build `rf_timeout` in the same isolated target directory for cancellation. Each run needs a fresh output directory and current idle snapshot. Leave 60 seconds after a four-ticket batch.

The worker checks one restart, passive closure and a subsequent independent idle inspection. Use `verify --binding` with a same-boot Python candidate record. For GATT and cancellation the reference must use the matching scene and Apple binary. See the [single-read evidence](../../docs/testing/reports/2026-12/2026-12-18-apple-pyo3.md) and [GATT and cancellation comparisons](../../docs/testing/reports/2026-12/2026-12-18-apple-pyo3-gatt.md).

<a name="cancellation-and-timeout-during-a-held-read"></a>

### Cancellation and timeout during a held operation

Use the PyO3 commands above with `--scene held-cancel` or `--scene held-timeout`. Select the operation separately with `--target`. The [isolated worker](../../tools/rf/pyo3_worker.py) cancels the host token after `held` or waits for the SDK deadline. It sends no release. The SDK call must fail with the corresponding exception. Apple checks the original command for ATT `0x0e` after a 2000 ms hold, then checks the same connection and GATT session before disconnecting.

| Target | Apple test binary | Same-link check |
|---|---|---|
| `read` (default) | [rf_timeout](../../backends/apple/tests/rf_timeout.rs) | Read the frozen value again. |
| `write` | [rf_gatt](../../backends/apple/tests/common/held.rs) | Read the initial value before the response write and again after rejection. |
| `enable` | `rf_gatt` | CCC stays `0000`. Enable with a fresh subscription ID and then disable. |
| `disable` | `rf_gatt` | Enable before ARM. CCC stays `0100` at expiry. Disable with a fresh command on the original subscription. |

`enable` and `disable` default to `--ccc-role updates`. Use `--ccc-role indications` to exercise the indication-only characteristic instead. Its enabled CCC value is `0200` in little-endian byte order. The Apple test checks the actual subscription mode. A CCC role is invalid with `read` or `write`.

```sh
pixi run cargo test --locked --offline -p bleng-backend-apple --test rf_gatt --test rf_timeout --no-run --target-dir .work/cargo-target/p5-held-operations
pixi run python -B -m tools.rf.pyo3_apple run HOST_DIR --pin HOST_PIN --slot a --scene held-cancel --target write --image DK_DIR DK_PIN --wheel NATIVE_WHEEL WHEEL_PIN --central APPLE_BIN APPLE_PIN --snapshot IDLE_SHA256 --output NEW_DIR
```

Allow more than two minutes per run. New runs require `DeviceLease.verify_hold_expiry`. After Apple disposal the worker uses the same lease and the delivered ticket digest for a single read-only check. The v3 scene requires the `nrfix-held-expiry-v2` receipt. Check the exact target, operation, pre-operation value and requested bytes. Require `hold-expiry`, no application callback, unchanged bytes, completed transmission and no remaining references. Keep the original SDK exception. The worker checks `NotIdle`, retains the physical lock during a 122-second quiet period and compares the final idle inspection with a fresh lease.

If `failed.json` records `stage=held-admission`, check the SDK diagnostic before investigating Apple discovery. `Rejected` with status `6` means the board reported Busy. This can happen even on an idle board when it cannot accept another owner. Keep the failure, stop the sequence and verify the installation and idle snapshot under a fresh lease. A managed reset needs separate authorization and a fresh Python reference for the new boot. The runner never initiates one.

Add `--binding PYTHON_RUN PYTHON_PASS_PIN` to `verify` to bind the original operation to the independent physical boot. Add `--swd BEFORE_JSON BEFORE_PIN AFTER_JSON AFTER_PIN WORKER_PIN` for both idle snapshots and full image readback. Use the two independent `nrfix dk verify` receipts immediately surrounding the run. A complete check returns `binding_scope=operation+idle-boundaries`. The [earlier v1 runs](../../docs/testing/reports/2026-12/2026-12-18-apple-native-retirement.md) require both options for physical correlation and cover only `idle-boundaries`. Use separate directories for each run. See the [v2 hardware results and replay commands](../../docs/testing/reports/2026-12/2026-12-18-apple-pyo3-hold-expiry.md).

For the complete set use `verify-matrix` with a separately pinned [index](../../docs/testing/reports/2026-12/2026-12-18-apple-held-operations.json). List the 12 directories and pass digests in acquisition order, followed by the 13 SWD digests. Store the readback files as `swd-<generation>.json`. The verifier replays each scene, then checks unique sessions, unique ticket and status digests, exact coverage and continuity across adjacent runs. See the [hardware report and command](../../docs/testing/reports/2026-12/2026-12-18-apple-held-operations.md#offline-verification).

### Missing RESOLVE reply on DK A

[This experiment](../../tools/rf/native_ack.py) uses a separately reviewed nrfix **test executable** with the ignored `session::live_ack::observe_missing_resolve_reply` test. The Rust transport verifies one complete five-byte ACK and withholds it from the SDK. The board and Central perform an actual read or response write. Use the same Apple binaries as the reference run. Select `rf_timeout` for `read` and `rf_gatt` for `write`. Pin the host archive, build, test executable and Apple binary separately. Check the installed bytes immediately before and after the experiment. Keep the sibling `NEW_DIR.private` with the unfiltered logs on the original machine.

```sh
pixi run python -B -m tools.rf.native_ack run HOST_DIR --pin HOST_PIN --target write --snapshot IDLE_SHA256 --image DK_DIR DK_PIN --native SDK_TEST SDK_TEST_PIN --central APPLE_BIN APPLE_PIN --output NEW_DIR
pixi run python -B -m tools.rf.native_ack verify NEW_DIR --pin PASS_PIN --source HOST_DIR --image DK_DIR --native SDK_TEST --central APPLE_BIN --binding PYTHON_RUN PYTHON_PIN --swd BEFORE_JSON BEFORE_PIN AFTER_JSON AFTER_PIN WORKER_PIN
```

The SDK error stays `Unconfirmed`. The observer queries the original operation after peer departure. Verify one ARM, one RESOLVE, zero CLOSE, the original ticket, completed transmission and the actual value on the same link. Allow over two minutes for the original board lease to expire. The run covers simulated ACK loss at the host boundary. Physical UART failure needs a separate test. See the [candidate 17 results and offline verification commands](../../docs/testing/reports/2026-12/2026-12-18-apple-native-ack.md).

### PyO3 resolution after a silent UART reply

Use the separate DK A lab image whose pinned manifest records `--cfg=nrfix_ack_lab` in `inputs.rustflags`. The lab firmware omits the first successful sequence-one commit ACK for each of read and response write in a boot. Establish a same-boot frozen Python `gatt` reference first. Its four explicit rejections leave both omissions available. Allow the four receipt slots to expire before running the next operation. Use the normal PyO3 wheel, `rf_gatt` for write or `rf_timeout` for read, and verified idle snapshots on both sides.

```sh
pixi run python -B -m tools.rf.pyo3_apple run LAB_HOST --pin HOST_PIN --slot a --scene resolve-timeout --target write --image LAB_DIR LAB_PIN --wheel WHEEL WHEEL_PIN --central CENTRAL CENTRAL_PIN --snapshot IDLE_SHA256 --output NEW_DIR
pixi run python -B -m tools.rf.pyo3_apple verify NEW_DIR --pin PASS_PIN --source LAB_HOST --image LAB_DIR --wheel WHEEL --central CENTRAL --binding PYTHON_GATT PYTHON_PIN --swd BEFORE_JSON BEFORE_PIN AFTER_JSON AFTER_PIN WORKER_PIN
```

The worker sends one release. It preserves `UnconfirmedError` and the `TimeoutError` cause, then calls `verify_resolution` after Central disposal. The second diagnostic must fail with `FaultError`. Verify the original operation, both idle boundaries, 122 seconds of quiet and reacquisition separately. Keep the first failure even when the diagnostic succeeds. Restore the reviewed normal image through the authorized delivery workflow. See [measured reply deadlines](../../docs/testing/reports/2026-12/2026-12-18-apple-pyo3-resolution.md).

### Native owner exit during an Apple connection

[Run this scenario](../../tools/rf/native_retirement.py) only on the authorized DK with a verified installation, an idle snapshot and no other transport. Use an isolated build of `rf_gatt` with the owner exit handshake. The Apple reader waits after verifying the frozen value. The runner checks the matching Connected witness before terminating its own CLI child. Apple then disconnects and verifies disposal. A new read-only process waits for the original board lease to expire. Allow over two minutes.

```sh
pixi run cargo test --locked --offline -p bleng-backend-apple --test rf_gatt --no-run --target-dir .work/cargo-target/p5-retirement
pixi run python -B -m tools.rf.native_retirement run HOST_DIR --pin HOST_PIN --slot a --snapshot IDLE_SHA256 --native NATIVE_BIN NATIVE_PIN --candidate-manifest DK_MANIFEST DK_PIN --central APPLE_BIN APPLE_PIN --output NEW_DIR
pixi run python -B -m tools.rf.native_retirement verify NEW_DIR --pin PASS_PIN --source HOST_DIR --binary NATIVE_BIN --manifest DK_MANIFEST --central APPLE_BIN --binding PYTHON_RUN PYTHON_PASS_PIN
```

Use a fresh directory each time. Keep `NEW_DIR.private` local, including the witness and unfiltered logs. Only share the redacted `NEW_DIR`. `verify --binding` additionally checks the physical boot against a separate pinned Python session. By default the Central leaves first. Require one disconnect, one confirmed advertising restart, lease expiry and two matching final inspections. Add `--wait-expiry` to `run` to leave the link open until the board terminates it. This branch requires a disconnect without a local command, a matching 120–135 second observation window and an expired Idle report on the first owner query. The Apple event must report Disconnected or the specific CoreBluetooth `CBErrorDomain/7` peripheral disconnect. Connection timeouts and unrelated errors fail the run. It advances one generation with zero restarts. Both branches reject a live peer at verification time or a change of owner.

### Service Changed on one Apple connection

[The native scene](../../tools/rf/native_change.py) first replays the pinned schema 8 host on its simulator to discover the Service Changed value handle. CoreBluetooth hides that ATT number. The physical board checks the handle and current CCC. The [Apple test](../../backends/apple/tests/common/service_changed.rs) requires an invalidation, rejection of a stale read, rediscovery and successful reading on a fresh GATT session after each addition and removal. Keep the connection open throughout.

```sh
pixi run cargo test --locked --offline -p bleng-backend-apple --test rf_gatt --no-run --target-dir .work/cargo-target/p4-change
pixi run python -B -m tools.rf.native_change run HOST_DIR --pin HOST_PIN --slot a --snapshot IDLE_SHA256 --native NATIVE_BIN NATIVE_PIN --candidate-manifest DK_MANIFEST DK_PIN --central APPLE_TEST_BIN APPLE_PIN --output .work/comparison/native-change
pixi run python -B -m tools.rf.native_change verify .work/comparison/native-change --pin PASS_PIN --source HOST_DIR --binary NATIVE_BIN --manifest DK_MANIFEST --central APPLE_TEST_BIN --binding PYTHON_RUN PYTHON_PASS_PIN
```

Use the executable printed by the isolated build and its independently recorded SHA-256. The initial snapshot comes from the last verified idle inspection or close. Offline `--binding` checks the physical correlation against a same-boot Python candidate run. See [physical results](../../docs/testing/reports/2026-12/2026-12-18-apple-native-change.md).

### Stream batches with a native owner

[Native streams](../../tools/rf/native_stream.py) use the same four modes, Apple test, packet ordering and post-disable checks. Start with a reviewed idle `snapshot_sha256` from `nrfix inspect` or a successful prior close. The native CLI checks the frozen `profile.bin` and requires the supplied idle snapshot under the fresh lease before advertising. Each subsequent batch uses the preceding close snapshot. In `publish-first`, the Central starts the read after the board acknowledges `PUBLISH`, before the coordinator waits for completion.

```sh
pixi run python -B -m tools.rf.native_stream run HOST_DIR --pin HOST_PIN --slot a --native NATIVE_BIN NATIVE_PIN --candidate-manifest DK_MANIFEST DK_PIN --snapshot IDLE_SHA256 --mode notification --size 100 --batches 10 --output .work/streams/native-notification
pixi run python -B -m tools.rf.native_stream verify .work/streams/native-notification --pin PASS_PIN --source HOST_DIR --binary NATIVE_BIN --manifest DK_MANIFEST --central APPLE_TEST_BIN --binding PYTHON_RUN PYTHON_PASS_PIN
```

The optional `--binding` uses a pinned `candidate_apple --protocol candidate` run from the same boot to verify the device and boot of every batch. Without this independent record the summary reports `binding_verified=false`. Keep the original artifacts, receipts and logs private. Stop on any mismatch and inspect the device before starting a new sequence. See [native stream evidence](../../docs/testing/reports/2026-12/2026-12-18-apple-native-stream.md).

## Updating the `nrfix` package

Before Pixi setup, run `python -m tools.fixture_runtime` (Python 3.11+) to verify the path in `pixi.toml` and the wheel's SHA-256 against its directory name.

For an upgrade, use a published wheel verified against the matching release checksum or build a candidate in `nrfix`.

```text
pixi run --frozen just verify dist-check
```

Copy the reviewed wheel into a directory named by its full lowercase SHA-256. Update the `nrfix` path in `pixi.toml` even for a same-version rebuild. Retain the original `nrftest` wheel as a test input for historical replay. Only `nrfix` is installed by Pixi. In BLEngine run the following checks.

```sh
python -m tools.fixture_runtime
pixi lock
pixi install --locked
pixi run --locked just peripheral::profiles-check test::tools-fixture
```

Review the wheel, manifest, lockfile and any intentional profile changes together. `peripheral::profiles-check` verifies the installed SDK and compares the bundled A/B profiles and contracts byte for byte with the frozen inputs, without hardware. See the [mobile scene guide](../../docs/testing/mobile-scene-lanes.md) for replay and historical records.

The [v1 declarations](nrf52840/firmware/images/README.md) and [reports](../../docs/testing/reports/README.md) for retired Android Peripheral, BLESS and QEMU setups are historical only.
