# Peripheral fixture ownership

[中文](peripheral-provider-ownership.zh-CN.md) · [Fixture guide](../../../tests/peripherals/nrf52840/README.md) · [Architecture plan](../../../.plan/PLAN.md)

## Where to make a change

| Source | Responsibility |
|---|---|
| Zephyr fork, `tests/bluetooth/tester` and the Bluetooth host | Board handlers, ATT fault handling, resource lifetimes and BTP response layouts. Test the actual handler table. |
| `nrfix/src/nrfix/` (`domain/`, `device/`, `btp/`, `fixture/`, `testing/`, `resources.py`, `profile.py`, `resource_lease.py`) | Sole source for the packaged PEP 517 Python wheel (`nrfix`): pure-Python direct BTP driver, protocol codecs (including read-only notification observation `QUERY 0x23`), native physical lock, public asset API (`nrfix.resources`), synthetic test kit (`nrfix.testing`), and active v2 contract/attestation verification. Zero AutoPTS, `socat`, or legacy v1/branded compatibility shims. |
| `nrfix/src/nrfix/cli/`, `firmware/`, `setup/`, `tooling/` and `nrfix/toolchains.lock.toml` | Unified Typer host/firmware/setup CLI (`nrfix host {attestation,notification-observation,doctor,clean-profile}`), pinned Zephyr/toolchain versions, firmware builds, contract export, authorized provisioning and debugger recovery. |
| `nrfix/firmware/{boards,images,contracts}/` and `nrfix/profiles/` | Unified static firmware assets (board configs, DFU packaging config, unified 15-capability A/B image declarations, active contracts, and profiles), bundled into `nrfix/_bundled/` in the wheel and accessed via `nrfix.resources`. |
| BLEngine [test peripherals](../../../tests/peripherals/), [RF tools](../../../tools/rf/), [scenes](../../../tests/scenes/) and [test hosts](../../../tests/consumers/) | Pin the packaged `nrfix` wheel in `pixi.toml` / `pixi.lock`, freeze profiles, contracts and session requests, coordinate Central actions and verify observations, cleanup and final evidence. |

## One lock and one transport per board

The direct driver acquires or validates a native `DeviceLease` in the fixture process. The lock key uses the canonical J-Link or nRF USB serial. The driver rechecks the USB identity after locking and checks the requested port and resource identity before opening the serial port. A busy device or an identity mismatch stops startup.

The driver keeps one BTP session through live image attestation, GATT setup, advertising, fault resolution, late event draining and cleanup. BLEngine's [DirectFixture subclass](../../../tests/peripherals/nrf52840/direct_fixture.py) adds the test hosts' file handoffs. Standalone `nrfix` host CLI probes run directly over `nrfix.btp` / `nrfix.fixture` under the same physical lock (AutoPTS and `socat` have been retired). Never open a second transport on a leased DK or take over an unknown peer.

BLEngine derives every scene target from `FixtureSession.profile_plan`. Disk checks verify the frozen bytes. The provider owns the command channel, peer tracking, boot checks, pairing window and teardown. BLEngine chooses the scene order, obtains consent, drives the apps and verifies the resulting evidence. A cancellation scene uses `PeerHold` in process.

## Refresh and verify the test dependency

Edit `nrfix` (`src/nrfix/`, `firmware/`, `profiles/`), then verify and build the wheel from the `nrfix` root:

```text
pixi run --frozen just verify dist-check
```

`dist-check` builds `dist/nrfix-<version>-py3-none-any.whl` and smoke-tests it outside the source checkout to verify all bundled assets (`nrfix.resources.{profile_path,contract_path,image_path,board_path}`), `nrfix.testing`, and CLI entrypoints.

Follow [the dependency update procedure](../../../tests/peripherals/README.md). BLEngine pins the reviewed wheel by SHA-256 in `tests/peripherals/wheels/`. Verify the bytes before installation with `python -m tools.fixture_runtime`, then run `pixi run just peripheral::profiles-check` to verify the installed SDK. The [checker](../../../tools/rf/check_profiles.py) compares BLEngine's frozen A/B profiles and contracts byte for byte with the installed wheel via `nrfix.resources`. It also checks distinct profile IDs, advertised names and service UUIDs, and matching GATT semantics. Production packages have no fixture dependency.

Run `pixi run just test::tools-fixture` (or `pixi run just test::nrf52840`) to exercise [interop and lease checks](../../../tests/peripherals/nrf52840/tests/test_resource_lease.py) directly against the installed `nrfix` wheel—no external checkout path or `sys.path` hook is required.

## Firmware and live evidence

`nrfix/toolchains.lock.toml` pins the Zephyr fork, Zephyr SDK 1.0.1, host tools, and Nordic packaging tools; AutoPTS has been retired. The Zephyr fork uses neutral `FIXTURE` naming (`CONFIG_BTTESTER_FIXTURE_*`, `btp_fixture_attestation.c`, `FIXTURE_ATTESTATION_SHA256_SLOT_V1`) and ships the unified 15-capability fault firmware on both DK-A and DK-B: growing `ARM_WRITE`, custom `RESOLVE(REJECT)` ATT error codes (`att-reject-error-v1`), `244` B fault value max (`att-fault-value-244`), `40` s hold max (`att-fault-hold-timeout-40000`), raised GATT server limits, and notification TX observation (`notification-tx-observation-v1`).

After a cold boot on either DK, `nrfix`'s read-only `host-notification-observation` probe (`nrfix host notification-observation` over `nrfix.btp` / `nrfix.fixture`) matches the boot nonces from `GET_LIMITS` and `QUERY 0x23`, reporting `supported` with observation `disabled` while leaving GAP and GATT unregistered. Never probe or fall back to `0x20`. It sets advertising policy and `01` enables persistent advertising.

Use `multifunction-rf-v2-{a,b}.json` in `nrfix/firmware/contracts/` (accessed in Python via `nrfix.resources.contract_path`) for live RF. Legacy v1/branded contracts and `installed-v2.json` compatibility shims have been removed.

Future builds require clean, pinned sources. Programming requires explicit authorization for the selected DK and a fresh lease. Verify the installed image over BTP under that lease. Ordinary checks and RF runs never flash or reset a board.

[Earlier provider proposal](nrf52840-provider-independence.md) · [RF evidence](../../testing/reports/README.md)
