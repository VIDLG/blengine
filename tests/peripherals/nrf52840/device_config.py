"""Resolve local DK settings without importing a fixture SDK or opening a device."""

from __future__ import annotations

import os
from dataclasses import dataclass
from pathlib import Path

import tomllib

from tools.local_config import LOCAL_CONFIG_PATH


@dataclass(frozen=True)
class ConfiguredDevice:
    """One device entry from the machine-local peripheral configuration."""

    name: str
    probe_serial: str
    port: str | None
    profile: str | None


@dataclass(frozen=True)
class LiveDevice:
    """Machine-local identity and profile selection for one physical DK."""

    name: str
    probe_serial: str
    port: str
    profile: Path


def _device_field(name: str, field: str, configured: object) -> str | None:
    variable = f"BLENG_NRF52840_{name.upper()}_{field.upper()}"
    if variable in os.environ:
        value = os.environ[variable].strip()
        if not value:
            raise ValueError(f"{variable} must be a non-empty string")
        return value
    if configured is None:
        return None
    if not isinstance(configured, str):
        raise TypeError(f"peripheral_nrf52840.devices.{name}.{field} must be a string")
    return configured if field == "probe_serial" else configured.strip()


def read_device_settings(
    path: Path = LOCAL_CONFIG_PATH,
) -> tuple[ConfiguredDevice, ...]:
    """Load device identities without assuming names or a fixed device count."""
    if not path.is_file():
        raise ValueError(f"missing local configuration: {path}")
    with path.open("rb") as stream:
        document = tomllib.load(stream)
    peripheral = document.get("peripheral_nrf52840", {})
    if not isinstance(peripheral, dict):
        raise TypeError("peripheral_nrf52840 must be a TOML table")
    devices = peripheral.get("devices", {})
    if not isinstance(devices, dict) or not devices:
        raise ValueError("peripheral_nrf52840.devices must contain at least one device")

    result: list[ConfiguredDevice] = []
    for name, raw in sorted(devices.items()):
        if not isinstance(name, str) or not name.strip():
            raise ValueError("configured device names must be non-empty strings")
        if not isinstance(raw, dict):
            raise TypeError(f"peripheral_nrf52840.devices.{name} must be a TOML table")
        serial = _device_field(name, "probe_serial", raw.get("probe_serial"))
        if serial is None:
            raise ValueError(
                f"peripheral_nrf52840.devices.{name}.probe_serial is required"
            )
        port = _device_field(name, "port", raw.get("port"))
        profile = _device_field(name, "profile", raw.get("profile"))
        result.append(ConfiguredDevice(name, serial, port, profile))
    return tuple(result)


def select_devices(
    devices: tuple[ConfiguredDevice, ...], *, names: tuple[str, ...], project_root: Path
) -> tuple[LiveDevice, ...]:
    """Select complete endpoints. The active SDK owns physical identity checks."""
    configured = {device.name: device for device in devices}
    result: list[LiveDevice] = []
    for name in names:
        key = f"peripheral_nrf52840.devices.{name}"
        device = configured.get(name)
        if device is None:
            raise ValueError(f"{key} is required for this gate")
        if not device.port:
            raise ValueError(f"{key}.port must be a non-empty string")
        if not device.profile:
            raise ValueError(f"{key}.profile must be a non-empty string")
        profile = (project_root / Path(device.profile).expanduser()).resolve()
        if not profile.is_file():
            raise ValueError(f"{key} profile does not exist: {profile}")
        result.append(LiveDevice(name, device.probe_serial, device.port, profile))
    return tuple(result)
