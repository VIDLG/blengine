# Peripheral fixture ownership

[中文](peripheral-provider-ownership.zh-CN.md) · [Fixture guide](../../../tests/peripherals/nrf52840/README.md) · [Architecture plan](../../../.plan/PLAN.md)

## Where to make a change

| Source | Responsibility |
|---|---|
| Zephyr fork, `tests/bluetooth/tester` and the Bluetooth host | Board handlers, ATT fault handling, resource lifetimes and BTP response layouts. Test the actual handler table. |
| `nrftest/host/nrftest_fixture/` | Sole source for the pure-Python direct BTP driver, protocol codecs (including read-only notification observation `QUERY 0x23`), native physical lock, unified 15-capability A/B image declarations, profiles, and active contracts. Zero AutoPTS, `socat`, or legacy v1/branded compatibility shims. |
| `nrftest/host/nrftest/` | Direct-BTP host CLI (`attestation`, `notification-observation`, `doctor`, `clean-profile`), USB port selection, J-Link target reset, telemetry, and foreign-process lease broker over `nrftest_fixture`. |
| `nrftest/tools/` and `nrftest/upstream.lock.toml` | Source and toolchain pins, firmware builds, contract export, authorized provisioning and debugger recovery. |
| BLEngine [test peripherals](../../../tests/peripherals/), [RF tools](../../../tools/rf/), [scenes](../../../tests/scenes/) and [test hosts](../../../tests/consumers/) | Pin the test dependency, freeze profiles, contracts and session requests, coordinate Central actions and verify observations, cleanup and final evidence. |

## One lock and one transport per board

The direct driver acquires or validates a native `DeviceLease` in the fixture process. The lock key uses the canonical J-Link or nRF USB serial. The driver rechecks the USB identity after locking and checks the requested port and resource identity before opening the serial port. A busy device or an identity mismatch stops startup.

The driver keeps one BTP session through live image attestation, GATT setup, advertising, fault resolution, late event draining and cleanup. BLEngine's [DirectFixture subclass](../../../tests/peripherals/nrf52840/direct_fixture.py) adds the test hosts' file handoffs. Standalone `nrftest` host CLI probes run directly over `nrftest_fixture` under the same physical lock (AutoPTS and `socat` have been retired). Never open a second transport on a leased DK or take over an unknown peer.

## Refresh and verify the test dependency

Edit `nrftest/host/nrftest_fixture/` and run the commands from the `nrftest` root. Both require `<zip>`. Use the absolute path to BLEngine's `tests/peripherals/nrftest-fixture.zip` to avoid ambiguity.

```text
pixi run --frozen --no-install just fixture-runtime-export <zip>
pixi run --frozen --no-install just fixture-runtime-check <zip>
```

Export replaces the ZIP and `nrftest-fixture.zip.sha256`. Check rebuilds the archive in memory and verifies both files against the Python and JSON sources without writing. Run check alone to audit an existing pin.

From BLEngine, run `pixi run just peripheral::profiles-check`. The [checker](../../../tools/rf/check_profiles.py) compares the frozen A/B profiles and contracts byte for byte with the ZIP. It also checks distinct profile IDs, advertised names and service UUIDs, and matching GATT semantics. The [test loader](../../../tests/peripherals/__init__.py) verifies the digest before importing the package. Production packages have no fixture dependency.

With `toolchains.nrftest_root` or `BLENG_NRFTEST_ROOT` configured, `pixi run just test::tools-fixture` includes [cross-repository checks](../../../tests/peripherals/nrf52840/tests/test_resource_lease.py) for the export, USB aliases, lock contention and the builder's interpretation of each profile. Without a checkout, those comparisons are skipped.

## Firmware and live evidence

`nrftest/upstream.lock.toml` pins only the Zephyr fork and Zephyr SDK 1.0.1; AutoPTS has been retired. The Zephyr fork uses neutral `FIXTURE` naming (`CONFIG_BTTESTER_FIXTURE_*`, `btp_fixture_attestation.c`, `FIXTURE_ATTESTATION_SHA256_SLOT_V1`) and ships the unified 15-capability fault firmware on both DK-A and DK-B: growing `ARM_WRITE`, custom `RESOLVE(REJECT)` ATT error codes (`att-reject-error-v1`), `244` B fault value max (`att-fault-value-244`), `40` s hold max (`att-fault-hold-timeout-40000`), raised GATT server limits, and notification TX observation (`notification-tx-observation-v1`).

After a cold boot on either DK, `nrftest`'s read-only `host-notification-observation` probe (direct BTP over `nrftest_fixture`) matches the boot nonces from `GET_LIMITS` and `QUERY 0x23`, reporting `supported` with observation `disabled` while leaving GAP and GATT unregistered. Never probe or fall back to `0x20`. It sets advertising policy and `01` enables persistent advertising.

Use `multifunction-rf-v2-{a,b}.json` in `nrftest/host/nrftest_fixture/firmware/contracts/` for live RF. Legacy v1/branded contracts and `installed-v2.json` compatibility shims have been removed.

Future builds require clean, pinned sources. Programming requires explicit authorization for the selected DK and a fresh lease. Verify the installed image over BTP under that lease. Ordinary checks and RF runs never flash or reset a board.

[Earlier provider proposal](nrf52840-provider-independence.md) · [RF evidence](../../testing/reports/README.md)
