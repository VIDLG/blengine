"""Tests for the desktop radio session helper: config resolution, no device access."""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tests.peripherals.nrf52840 import desktop_session

CONFIG = """
[peripheral_nrf52840.devices.dk_a]
probe_serial = "001050252028"
port = "/dev/cu.usbmodem0010502520281"
profile = "tests/peripherals/nrf52840/firmware/profiles/multifunction-rf-v2-a.json"

[peripheral_nrf52840.devices.dk_b]
probe_serial = "001050251479"
port = "/dev/cu.usbmodem0010502514791"
profile = "tests/peripherals/nrf52840/firmware/profiles/multifunction-rf-v2-b.json"
"""


class DesktopSessionTests(unittest.TestCase):
    def config(self, text: str = CONFIG) -> Path:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        path = Path(temporary.name) / "blehub.local.toml"
        path.write_text(text, encoding="utf-8")
        return path

    def test_each_slot_resolves_its_own_contract_profile_port_and_service(self) -> None:
        config = self.config()
        a = desktop_session.resolve_inputs(config, "a")
        b = desktop_session.resolve_inputs(config, "b")
        self.assertEqual(a.contract.name, "multifunction-rf-v2-a.json")
        self.assertEqual(b.contract.name, "multifunction-rf-v2-b.json")
        self.assertEqual(a.port, "/dev/cu.usbmodem0010502520281")
        self.assertEqual(b.port, "/dev/cu.usbmodem0010502514791")
        self.assertEqual(a.service_uuid, "fd600000-0000-4000-8000-000000000000")
        self.assertEqual(b.service_uuid, "fd700000-0000-4000-8000-000000000000")
        self.assertNotEqual(a.service_uuid, b.service_uuid)

    def test_unknown_slot_and_missing_device_fail_closed(self) -> None:
        config = self.config()
        with self.assertRaisesRegex(
            desktop_session.DesktopSessionError, "slot must be"
        ):
            desktop_session.resolve_inputs(config, "c")
        with (
            tempfile.TemporaryDirectory() as directory,
            patch(
                "tests.peripherals.nrf52840.fixture_session.identity_for_port",
                return_value="jlink:1050252028",
            ),
        ):
            empty = Path(directory) / "blehub.local.toml"
            empty.write_text("[peripheral_nrf52840]\n", encoding="utf-8")
            with self.assertRaisesRegex(desktop_session.DesktopSessionError, "dk_a"):
                desktop_session.resolve_inputs(empty, "a")

    def test_cli_refuses_an_invalid_policy_and_prints_the_request_path(self) -> None:
        config = self.config()
        with (
            tempfile.TemporaryDirectory() as directory,
            patch(
                "tests.peripherals.nrf52840.fixture_session.identity_for_port",
                return_value="jlink:1050252028",
            ),
        ):
            root = Path(directory)
            self.assertEqual(
                desktop_session.main(
                    [
                        "--slot",
                        "a",
                        "--root",
                        str(root),
                        "--config",
                        str(config),
                        "--policy",
                        "one-shot",
                    ]
                ),
                0,
            )
            requests = list(root.glob("session-a-*/fixture-request.json"))
            self.assertEqual(len(requests), 1)
            self.assertIn(b'"advertising_policy": "one-shot"', requests[0].read_bytes())
            with self.assertRaises(SystemExit):
                desktop_session.main(
                    [
                        "--slot",
                        "a",
                        "--root",
                        str(root),
                        "--config",
                        str(config),
                        "--policy",
                        "sometimes",
                    ]
                )


if __name__ == "__main__":
    unittest.main()
