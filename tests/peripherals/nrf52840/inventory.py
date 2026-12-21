"""Read-only inventory of configured nRF52840 DK J-Link identities."""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any

import tomllib
from nrfix.btp.jlink_probe import (
    EnumeratedProbe,
    ProbeDetectionError,
    canonical_probe_serial,
    enumerate_probes,
)

from tools.local_config import LOCAL_CONFIG_PATH

from .device_config import (
    ConfiguredDevice,
    LiveDevice,
    read_device_settings,
    select_devices,
)


def _canonical_serial(value: str) -> str:
    try:
        return canonical_probe_serial(value)
    except ValueError as error:
        raise ValueError("probe_serial must be a positive decimal string") from error


def load_configured_devices(
    path: Path = LOCAL_CONFIG_PATH,
) -> tuple[ConfiguredDevice, ...]:
    """Load device identities without assuming names or a fixed device count."""
    devices = read_device_settings(path)
    serials: set[str] = set()
    for device in devices:
        serial = device.probe_serial
        # J-Link canonicalizes leading zeros. CDC verification needs the exact USB spelling.
        canonical_serial = _canonical_serial(serial)
        if canonical_serial in serials:
            raise ValueError(f"duplicate configured probe_serial: {serial}")
        serials.add(canonical_serial)
    return devices


def load_live_devices(
    path: Path, *, names: tuple[str, ...], project_root: Path
) -> tuple[LiveDevice, ...]:
    """Check physical identities globally and require live inputs for selected slots."""
    return select_devices(
        load_configured_devices(path), names=names, project_root=project_root
    )


def _configured_sniffer_port(path: Path) -> str | None:
    with path.open("rb") as stream:
        document = tomllib.load(stream)
    peripheral = document.get("peripheral_nrf52840", {})
    if not isinstance(peripheral, dict):
        raise TypeError("peripheral_nrf52840 must be a TOML table")
    value = peripheral.get("sniffer_port")
    if value is not None and (not isinstance(value, str) or not value.strip()):
        raise ValueError("peripheral_nrf52840.sniffer_port must be a non-empty string")
    return value.strip() if isinstance(value, str) else None


def _probe_document(probe: EnumeratedProbe) -> dict[str, Any]:
    return {
        "probe_serial": probe.serial_number,
        "pid": probe.pid,
        "location": probe.location,
        "ports": list(probe.ports),
    }


def inspect(path: Path = LOCAL_CONFIG_PATH) -> dict[str, Any]:
    """Return the configured-to-observed J-Link relationship."""
    configured = load_configured_devices(path)
    observed = enumerate_probes()
    by_serial = {probe.serial_number: probe for probe in observed}
    expected_serials = {_canonical_serial(device.probe_serial) for device in configured}
    devices: list[dict[str, Any]] = []
    for device in configured:
        serial = _canonical_serial(device.probe_serial)
        probe = by_serial.get(serial)
        devices.append(
            {
                "name": device.name,
                "expected_probe_serial": device.probe_serial,
                "configured_port": device.port,
                "profile": device.profile,
                "connected": probe is not None,
                "observed": None if probe is None else _probe_document(probe),
                "configured_port_status": (
                    "missing-device"
                    if probe is None
                    else "match"
                    if device.port in probe.ports
                    else "drift"
                ),
            }
        )
    unconfigured = [
        _probe_document(probe)
        for probe in observed
        if probe.serial_number not in expected_serials
    ]
    sniffer_port = _configured_sniffer_port(path)
    sniffer_observed = None
    sniffer_status = "not-configured"
    if sniffer_port is not None:
        from tools.rf.sniffer import enumerate_ports

        sniffer_observed = next(
            (port for port in enumerate_ports() if port["device"] == sniffer_port), None
        )
        if sniffer_observed is None:
            sniffer_status = "missing"
        elif "sniffer" not in str(sniffer_observed.get("description", "")).lower():
            sniffer_status = "wrong-device"
        else:
            sniffer_status = "match"
    connected = all(device["connected"] for device in devices)
    port_drift = any(device["configured_port_status"] == "drift" for device in devices)
    topology_ready = connected and sniffer_status in {"match", "not-configured"}
    return {
        "schema_version": 1,
        "config_path": str(path),
        "status": (
            "passed-port-drift"
            if topology_ready and port_drift
            else "passed"
            if topology_ready
            else "failed"
        ),
        "configured_device_count": len(devices),
        "observed_probe_count": len(observed),
        "devices": devices,
        "unconfigured_probes": unconfigured,
        "sniffer": {
            "configured_port": sniffer_port,
            "status": sniffer_status,
            "observed": sniffer_observed,
        },
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, default=LOCAL_CONFIG_PATH)
    args = parser.parse_args(argv)
    try:
        document = inspect(args.config)
    except (
        OSError,
        ProbeDetectionError,
        TypeError,
        ValueError,
        tomllib.TOMLDecodeError,
    ) as error:
        print(f"nrf52840_inventory=failed error={error}", file=sys.stderr)
        return 2
    print(json.dumps(document, indent=2, sort_keys=True))
    return 0 if document["status"] in {"passed", "passed-port-drift"} else 2


if __name__ == "__main__":
    raise SystemExit(main())
