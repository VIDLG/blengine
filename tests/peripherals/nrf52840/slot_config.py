"""Resolve configured nRF52840 DK slot inputs (`dk_a` / `dk_b`) from machine-local config."""

from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path

from tools.local_config import PROJECT_ROOT

from .inventory import load_live_devices

SLOTS = ("a", "b")


class SlotConfigError(RuntimeError):
    """Raised when a DK slot cannot be resolved from machine-local config."""


@dataclass(frozen=True)
class SlotInputs:
    """Resolved local inputs for one DK slot; all paths are absolute."""

    slot: str
    profile: Path
    port: str
    probe_serial: str
    service_uuid: str


def resolve_inputs(config_path: Path, slot: str) -> SlotInputs:
    """Read one configured DK slot; no device interaction, no inference from USB."""
    if slot not in SLOTS:
        raise SlotConfigError("slot must be one of " + ", ".join(SLOTS))
    try:
        (device,) = load_live_devices(
            config_path, names=(f"dk_{slot}",), project_root=PROJECT_ROOT
        )
    except (OSError, TypeError, ValueError) as error:
        raise SlotConfigError(
            f"cannot read peripheral_nrf52840.devices.dk_{slot} from {config_path}: {error}"
        ) from error

    try:
        service_uuid = json.loads(device.profile.read_bytes())["services"][0]["uuid"]
    except (OSError, KeyError, TypeError, ValueError) as error:
        raise SlotConfigError(
            f"dk_{slot} profile has no first service UUID: {error}"
        ) from error
    return SlotInputs(
        slot=slot,
        profile=device.profile,
        port=device.port,
        probe_serial=device.probe_serial,
        service_uuid=str(service_uuid),
    )
