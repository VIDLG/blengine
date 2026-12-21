# nRF52840 Multifunction Fault v2 fixture

[English](README.md) · [简体中文](README.zh-CN.md) · [Fixture ownership](../../../docs/research/peripheral/peripheral-provider-ownership.md) · [Test package updates](../README.md)

One v2 image family supports normal RF, nonblocking reads held for cancellation tests, response-write faults and managed CCC faults. The fixture is test-only. [v1 declarations](firmware/images/README.md) remain solely for historical evidence.

```mermaid
flowchart TD
    Scene[BLEngine scene handoffs] --> Driver[nrfix direct driver and physical lock]
    Driver -->|Serial BTP| Board[nRF52840 DK A or B]
    Board <-->|BLE RF| Central[Phone or Mac Central]
```

## Frozen A/B inputs

`nrfix` (`src/nrfix/`, `firmware/`, `profiles/`) is the sole source for the direct driver, native `DeviceLease`, codecs, and static firmware inputs (exposed via `nrfix.resources`). BLEngine pins the packaged `nrfix` wheel in `pixi.toml` / `pixi.lock`. Both DKs were flashed with the final two-pass builds from Zephyr `d3e0d6716ef8`. Immediate BTP readback matched each contract, including the neutral profile ID, advertised name and ordered capabilities.

| Input | A (`dk_a`) | B (`dk_b`) |
|---|---|---|
| Runtime profile | [Profile A](firmware/profiles/multifunction-rf-v2-a.json) | [Profile B](firmware/profiles/multifunction-rf-v2-b.json) |
| Expected image identity | [Contract A](firmware/contracts/multifunction-rf-v2-a.json) | [Contract B](firmware/contracts/multifunction-rf-v2-b.json) |
| Advertised name | `RF-Test-A` | `RF-Test-B` |
| Capabilities | Unified 15 ordered entries (including `att-fault-hold-timeout-40000`, `att-fault-value-244`, `att-reject-error-v1`, `notification-tx-observation-v1`) | Identical unified 15 ordered entries |
| Primary service UUID | `fd600000-0000-4000-8000-000000000000` | `fd700000-0000-4000-8000-000000000000` |

Run `pixi run just peripheral::profiles-check` in BLEngine. It compares both profiles and both contracts byte for byte with the installed `nrfix` wheel via `nrfix.resources`, checks distinct identities and requires matching GATT semantics.

The host supplies advertising data, GATT values and descriptors over BTP from the frozen profile. Both slots advertise manufacturer ID `0x0059` with different payloads. The `read-only` value `READ_1` and the `updates` description `Events` distinguish the two read targets. Select the `0x2902` descriptor under the target characteristic. The first CCC in the database can belong to another route.

`nrfix/firmware/contracts/multifunction-rf-v2-{a,b}.json` (accessed via `nrfix.resources.contract_path`) are the only active contracts. Legacy v1/branded contracts and `installed-v2.json` compatibility shims have been retired; both `prepare_session()` and `attest_session()` require the canonical neutral v2 identity and unified 15-capability set.

## Starting a session safely

1. Map each DK's full USB serial, BTP port and profile in the ignored `blengine.local.toml` under `peripheral_nrf52840.devices`. See the [example](../../../blengine.local.example.toml). A dual-link run needs two distinct boards, each with its own frozen request and live proof.
2. The driver locks the canonical USB identity, rechecks the port and matches the request before serial open. The Python driver and the independent Rust CLI share the same physical lock. Never start a second transport on a leased DK.
3. The driver reads the installed image over BTP and requires an idle fault engine with no existing peer before GATT setup or advertising. Refuse unknown sessions. Keep the same transport and lease through ticket settlement, late event draining and cleanup.
4. Declare the [advertising policy](advertising-policy.md) for each session. Firmware defaults to `one-shot`. The desktop helper defaults to `persistent`. The [Tauri recovery and indication scenes](../../../docs/testing/desktop.md) each request a fresh `one-shot` session on `dk_a`.

On cold boot, `nrfix`'s direct-BTP `host-notification-observation` probe verifies the installed attestation and matches the boot nonce in `GET_LIMITS` and `QUERY 0x23`, reporting `supported` with observation `disabled` (`enabled=false`) while keeping GAP and GATT unregistered. Both DK-A and DK-B declare `notification-tx-observation-v1` in the unified 15-capability firmware image (if an image omits the capability, the probe stops at attestation with `unsupported`, CLI exit `2`). Never probe or fall back to `0x20`. It sets advertising policy and `01` enables persistent advertising.

## Scene handoffs and evidence

BLEngine's [DirectFixture subclass](direct_fixture.py) extends the packaged `DirectFixture` imported as `FixtureSessionDriver`. It adds file handoffs for test hosts. The [provider](provider.py) manages launch, readiness and owned shutdown. The App runs production BLE commands and reports observations. UART stays on the Mac. Switching views in the RN workbench must preserve the active run.

For fault injection, connect and discover the exact route first. The host checks the peer, handle and pre-state, then waits for `ARMED` before the App dispatches. Only a matching `HELD` receipt proves capture. The packaged `nrfix.btp.fault` implements vendor service/index `0xff/0xff`, protocol v2, opcodes `0x10–0x16`. The three operations share one slot. Write Commands and prepared or long writes cannot claim it.

| Scene | Required evidence |
|---|---|
| `cancellation` | Hold the first read, cancel the queued read, then resolve the first read and verify recovery. A successful read records `NORMAL_NO_COMMIT`. |
| `write-reject` | Match the response write, reject without invoking the callback, verify App failure and read back the original bytes. |
| `ccc-enable-reject` and `ccc-disable-reject` | Match the CCC descriptor and direction. Prove the enabled pre-state for disable. Verify the retained configuration and App subscription behavior separately. |
| `recovery` and `recovery-ten` | Verify a peripheral-initiated disconnect and recovery for one or ten cycles under the same Central owner. |

Firmware reports its live bounds in `GET_LIMITS`: **10 s for ARM**, **40 s for HELD**, **2 s for resolution**, **5 s for retirement**, and **244 B max fault value**. STATUS never extends a deadline. Apple and Android share a [30 s production I/O watchdog](../../../crates/bleng-backend-kit/src/lib.rs), which the 40 s HELD ceiling directly covers without shortening the test watchdog.

COMMIT follows normal permissions, authorization and callbacks. REJECT returns ATT Unlikely Error (`0x0E`) by default or a caller-specified valid ATT error code (`0x01–0x13`, `0x80–0x9F`, `0xE0–0xFF`) without invoking the target callback; a held ABORT or hold expiry returns `0x0E`. Record callback results, committed bytes, response ordering and TX completion separately. Only the Central can establish App delivery.

After disconnect, use the exact ticket to read retained STATUS. Old tickets cannot RESOLVE or ABORT a retired connection. Before rearming, require `RETIRED`, `REARMABLE`, no infrastructure failure and zero connection references, bearer pins, response buffers, resolver work, pending TX and pending evidence. Quarantine remains a failure after late cleanup. Verify native resource counts, isolation from old events and owned cleanup independently. Process exit alone proves none of these.

The desktop [write](desktop_fault.py) and [CCC](desktop_ccc_fault.py) checks decode retained STATUS and verify the session nonce, ticket, operation, target, peer, payload, decision, stored bytes and cleanup. The CCC executor checks the requested direction before opening the fixture and again at dispatch. BLEngine combines these receipts with App observations and cleanup evidence for the final verdict.

## Rust DK readiness

For two DKs already running Rust firmware, use the [native launcher](native_readiness.py). It reads the `dk_a` and `dk_b` mappings and Profile files using the Python standard library, verifies a private copy of the CLI and passes both device selections on stdin. Only the Rust host opens the serial ports. Use independently reviewed SHA-256 values for the program and each build manifest.

```sh
pixi run just peripheral::nrf52840-multi-readiness \
  --native CLI CLI_SHA256 --image BUILD_A MANIFEST_SHA256_A \
  --b-image BUILD_B MANIFEST_SHA256_B --authorize-advertising
```

Run with no Central attempting to connect. Each DK advertises for about two seconds. A positive `overlap_ms_min` proves overlapping board-reported windows. Phone reception requires a separate RF scene. A failure requires checking both boards before another attempt. There is no reset, flashing or protocol fallback. Without Pixi, use Python 3.11+ from the repository root with `python -BS -m tests.peripherals.nrf52840.native_readiness` and the same arguments. See the [validation report](../../../docs/testing/reports/2026-12/2026-12-20-native-readiness.md).

## Running the fixture

Start one board with `pixi run just peripheral::nrf52840-direct-start <fixture-request>` using a frozen v2 request. Use `peripheral::nrf52840-status` and `peripheral::nrf52840-stop` for the recorded owner. `python -m tests.peripherals.nrf52840.provider direct-start --help` lists the modes. All except `notification` require a coordination directory.

[Multi-board runs](multi_fixture.py) require a fresh frozen request for every selected DK. Before starting any child, the controller checks each port, physical identity and profile. It verifies the live receipt before accepting readiness. For two boards already running Zephyr v2, `pixi run just peripheral::nrf52840-zephyr-readiness` prepares one-shot requests and checks both child exits. Detached pairs record a launch ID, PID, process group and log per board. Only signal groups with matching identities.

The shared `COORDINATION_MODES` also support `persistent-peer-loss` on the multi-board path. `pixi run just tauri::apple-peer-loss 0` runs the short macOS dual-link check. An unconfirmed disconnect, failed advertising stop or failed local cleanup fails the run. Use a new request for a retry.

The [mobile RF guide](../../../docs/testing/mobile-scene-lanes.md) covers the managed hosts. See [host tooling](../../../docs/research/react-native/react-native-host-tooling-architecture.md) for workbench behavior.

```sh
pixi run just react-native::formal-host-android-managed-sequence --help
pixi run just react-native::formal-host-ios-managed-sequence --help
pixi run just flutter::consumer-android-managed-sequence --help
pixi run just flutter::consumer-ios-managed-sequence --help
pixi run just tauri::android-managed-sequence --help
pixi run just tauri::ios-managed-sequence --help
```

For hardware-free checks, choose `pixi run just test::nrf52840` for the fixture or `pixi run just test::tools-fixture` for the combined suite. [Local tests](tests/) cover handoffs, admission, rollback and cleanup. Generic emulators and synthetic fixture resources live in `nrfix.testing`; [local support helpers](support/) cover BLEngine-specific scene receipts and stay out of live code. Generic driver and protocol regressions live in `nrfix/tests/{btp,core,fixture,testing}/`.

## Building and provisioning firmware

Run the firmware recipes in `nrfix` with its configured toolchain. Select the matching declaration under `firmware/images/` and profile under `profiles/`. Use the manifest printed by that build under `build_dir/images/<image_id>/nrfix-build-manifest.json`.

```text
pixi run just firmware-build-dk-image <declaration.json> <profile.json>
pixi run just firmware-export-contract <build-manifest.json> <declaration.json> <profile.json> <new-contract.json>
pixi run just firmware-check-contract <build-manifest.json> <declaration.json> <profile.json> <tracked-contract.json>
```

The manifest binds input snapshots, actual sources, configuration and the two-pass normalized digest. Export refuses to overwrite a contract. Check verifies an existing contract without writing. Neither proves installation.

**Programming requires explicit authorization for the selected DK and a fresh physical lease.** Confirm the manifest's raw HEX SHA-256. The normalized image digest cannot authorize programming.

```text
pixi run just firmware-provision-dk <build-manifest.json> <raw-hex-sha256> <contract.json> <new-installed-attestation.json>
```

Provision holds the lease through programming and live BTP verification. `firmware-flash-dk` alone supplies no installed-image proof. After authorized installation and live verification, update the current contract in `nrfix`, preserve historical bindings and refresh the test package and reviewed snapshots. Ordinary builds, checks and RF runs never flash or reset a board, install tools, accept licenses or retry destructive steps.

## Historical evidence

Attestation TLV and standalone JSON use schema 1. Live session receipts use schema 2 to preserve capability order; schema 1 receipts and retired legacy contracts are rejected.

For retired profiles, [read_historical_scan_bundle()](../../../tools/rf/evidence.py) verifies the sealed inventory and hashes and returns the original result with `current_policy_verified=False`. `verify_scan_bundle()` checks current slot, GATT and descriptor rules. Preserve the original files.

The [DK-B recovery and phone results](../../../docs/testing/reports/2026-10/2026-10-18-v2-dk-b-mobile-full-suite.md) apply only to that candidate. The [real Central preflight](../../../docs/testing/reports/2026-10/2026-10-18-real-central-rf-preflight.md) records the scope of each platform. Phone RF, Mac HIL and Linux/BabbleSim each need their own evidence. Linux/BabbleSim is optional for starting phone RF.

Earlier reports cover [iPhone pending ATT](../../../docs/testing/reports/2026-09/2026-09-27-react-native-ios-dk-pending-att-maintained.md), [normal RN RF](../../../docs/testing/reports/2026-10/2026-10-13-normal-attested-rn-rf-lab.md), [native watchdog RF](../../../docs/testing/reports/2026-10/2026-10-13-rn-native-watchdog-rf.md) and [multifunction A/B RF](../../../docs/testing/reports/2026-10/2026-10-14-multifunction-nrf-rn-rf.md). None authorizes a new session.
