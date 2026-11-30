"""Mint an immutable nRF52840 fixture session for the desktop radio lane.

The session is the same frozen input the RN lanes use (contract + profile snapshots,
USB identity pin, live attestation on start). It adds the two things this lane needs:

* the device slot is resolved from the machine-local config (`dk_a` / `dk_b`), so an
  A/B pair can be addressed without editing profiles;
* the advertising policy is declared here — `persistent` by default, because a desktop
  scene that reconnects needs the peer to be discoverable again after a link ends.

This never opens a device, flashes, resets or advertises. Starting and stopping the
fixture stays with `peripheral::nrf52840-direct-start` / `nrf52840-stop`.
"""

from __future__ import annotations

import argparse
import json
from collections.abc import Sequence
from dataclasses import dataclass
from datetime import UTC, datetime
from pathlib import Path

import tomllib

from .fixture_session import ADVERTISING_POLICIES, FixtureSession, prepare_session

PROJECT_ROOT = Path(__file__).resolve().parents[3]
CONFIG_NAME = "blehub.local.toml"
SLOTS = ("a", "b")
CONTRACT_TEMPLATE = (
    "tests/peripherals/nrf52840/firmware/contracts/multifunction-rf-v2-{slot}.json"
)


class DesktopSessionError(RuntimeError):
    """Raised when a desktop fixture session cannot be frozen from machine config."""


@dataclass(frozen=True)
class DeviceInputs:
    """Resolved inputs for one DK slot; all paths are absolute."""

    slot: str
    contract: Path
    profile: Path
    port: str
    service_uuid: str


def resolve_inputs(config_path: Path, slot: str) -> DeviceInputs:
    """Read one configured device slot; no device interaction, no inference from USB."""
    if slot not in SLOTS:
        raise DesktopSessionError("slot must be one of " + ", ".join(SLOTS))
    try:
        document = tomllib.loads(config_path.read_text(encoding="utf-8"))
        device = document["peripheral_nrf52840"]["devices"][f"dk_{slot}"]
        profile = device["profile"]
        port = device["port"]
    except (OSError, KeyError, TypeError, tomllib.TOMLDecodeError) as error:
        raise DesktopSessionError(
            f"cannot read peripheral_nrf52840.devices.dk_{slot} from {config_path}: {error}"
        ) from error
    if not isinstance(profile, str) or not isinstance(port, str) or not port.strip():
        raise DesktopSessionError(f"dk_{slot} needs a profile path and a serial port")
    profile_path = PROJECT_ROOT / profile
    if not profile_path.is_file():
        raise DesktopSessionError(f"dk_{slot} profile does not exist: {profile_path}")
    contract_path = PROJECT_ROOT / CONTRACT_TEMPLATE.format(slot=slot)
    if not contract_path.is_file():
        raise DesktopSessionError(f"dk_{slot} contract does not exist: {contract_path}")
    try:
        service_uuid = json.loads(profile_path.read_bytes())["services"][0]["uuid"]
    except (OSError, KeyError, TypeError, ValueError) as error:
        raise DesktopSessionError(
            f"dk_{slot} profile has no first service UUID: {error}"
        ) from error
    return DeviceInputs(slot, contract_path, profile_path, port, str(service_uuid))


def mint(
    inputs: DeviceInputs, *, root: Path, advertising_policy: str
) -> FixtureSession:
    """Freeze one attempt directory under `root`; never reuses an existing attempt."""
    stamp = datetime.now(UTC).strftime("%Y%m%dT%H%M%SZ")
    directory = root / f"session-{inputs.slot}-{stamp}"
    if directory.exists():
        raise DesktopSessionError(f"refusing to reuse {directory}")
    return prepare_session(
        inputs.contract,
        inputs.profile,
        directory,
        port=inputs.port,
        service_uuid=inputs.service_uuid,
        advertising_policy=advertising_policy,
    )


def main(argv: Sequence[str] | None = None) -> int:
    """CLI: print the frozen request path for one DK slot."""
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    _ = parser.add_argument("--slot", choices=SLOTS, required=True)
    _ = parser.add_argument(
        "--policy",
        choices=ADVERTISING_POLICIES,
        default="persistent",
        help="advertising policy to declare for this session (default: persistent)",
    )
    _ = parser.add_argument(
        "--root",
        type=Path,
        default=PROJECT_ROOT / ".work" / "desktop-radio",
        help="attempt root (default: .work/desktop-radio)",
    )
    _ = parser.add_argument("--config", type=Path, default=PROJECT_ROOT / CONFIG_NAME)
    arguments = parser.parse_args(argv)
    try:
        inputs = resolve_inputs(arguments.config, arguments.slot)
        plan = mint(
            inputs, root=arguments.root.resolve(), advertising_policy=arguments.policy
        )
    except DesktopSessionError as error:
        print(f"desktop_session: {error}")
        return 2
    print(f"desktop_session: {plan.advertising_policy} {plan.session_id}")
    print(plan.request_path)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
