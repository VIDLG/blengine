"""Tests for the desktop radio session helper: config resolution, no device access."""

from __future__ import annotations

import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tests.peripherals.nrf52840 import desktop_session

CONFIG = """
[peripheral_nrf52840.devices.dk_a]
probe_serial = "001000000101"
port = "/dev/cu.usbmodem0010000001011"
profile = "tests/peripherals/nrf52840/firmware/profiles/multifunction-rf-v2-a.json"

[peripheral_nrf52840.devices.dk_b]
probe_serial = "001000000100"
port = "/dev/cu.usbmodem0010000001001"
profile = "tests/peripherals/nrf52840/firmware/profiles/multifunction-rf-v2-b.json"
"""


@patch.dict(os.environ, {}, clear=True)
class DesktopSessionTests(unittest.TestCase):
    def config(self, text: str = CONFIG) -> Path:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        path = Path(temporary.name) / "blengine.local.toml"
        path.write_text(text, encoding="utf-8")
        return path

    def test_each_slot_resolves_its_own_contract_profile_port_and_service(self) -> None:
        config = self.config()
        a = desktop_session.resolve_inputs(config, "a")
        b = desktop_session.resolve_inputs(config, "b")
        self.assertEqual(a.contract.name, "multifunction-rf-v2-a.json")
        self.assertEqual(b.contract.name, "multifunction-rf-v2-b.json")
        self.assertEqual(a.port, "/dev/cu.usbmodem0010000001011")
        self.assertEqual(b.port, "/dev/cu.usbmodem0010000001001")
        self.assertEqual(a.probe_serial, "001000000101")
        self.assertEqual(b.probe_serial, "001000000100")
        self.assertEqual(a.service_uuid, "fd600000-0000-4000-8000-000000000000")
        self.assertEqual(b.service_uuid, "fd700000-0000-4000-8000-000000000000")
        self.assertNotEqual(a.service_uuid, b.service_uuid)

    def test_slot_overrides_select_profile_and_port_without_changing_contract(
        self,
    ) -> None:
        config = self.config()
        profile = config.with_name("override.json")
        profile.write_text('{"services": [{"uuid": "override"}]}', encoding="utf-8")
        with patch.dict(
            os.environ,
            {
                "BLENG_NRF52840_DK_A_PORT": "/dev/cu.override",
                "BLENG_NRF52840_DK_A_PROFILE": str(profile),
            },
        ):
            a = desktop_session.resolve_inputs(config, "a")
            b = desktop_session.resolve_inputs(config, "b")
        self.assertEqual(a.port, "/dev/cu.override")
        self.assertEqual(a.profile, profile.resolve())
        self.assertEqual(a.service_uuid, "override")
        self.assertEqual(a.contract.name, "multifunction-rf-v2-a.json")
        self.assertEqual(b.port, "/dev/cu.usbmodem0010000001001")
        self.assertEqual(b.profile.name, "multifunction-rf-v2-b.json")

    def test_single_slot_rejects_duplicate_physical_serial_and_empty_override(
        self,
    ) -> None:
        config = self.config()
        for variable, value in (
            ("BLENG_NRF52840_DK_B_PROBE_SERIAL", "1000000101"),
            ("BLENG_NRF52840_DK_A_PROFILE", " "),
        ):
            with (
                self.subTest(variable=variable),
                patch.dict(os.environ, {variable: value}),
                self.assertRaises(desktop_session.DesktopSessionError),
            ):
                desktop_session.resolve_inputs(config, "a")

    def test_only_selected_slot_needs_live_inputs(self) -> None:
        config = self.config(CONFIG.split('port = "/dev/cu.usbmodem0010000001001"')[0])
        self.assertEqual(desktop_session.resolve_inputs(config, "a").slot, "a")
        with self.assertRaisesRegex(desktop_session.DesktopSessionError, r"dk_b\.port"):
            desktop_session.resolve_inputs(config, "b")
        with (
            patch.dict(os.environ, {"BLENG_NRF52840_DK_B_PORT": "/dev/cu.b"}),
            self.assertRaisesRegex(
                desktop_session.DesktopSessionError, r"dk_b\.profile"
            ),
        ):
            desktop_session.resolve_inputs(config, "b")

    def test_unknown_slot_and_missing_device_fail_closed(self) -> None:
        config = self.config()
        with self.assertRaisesRegex(
            desktop_session.DesktopSessionError, "slot must be"
        ):
            desktop_session.resolve_inputs(config, "c")
        with (
            tempfile.TemporaryDirectory() as directory,
            patch(
                "nrfix.fixture.session.identity_for_port",
                return_value="jlink:1000000101",
            ),
        ):
            empty = Path(directory) / "blengine.local.toml"
            empty.write_text("[peripheral_nrf52840]\n", encoding="utf-8")
            with self.assertRaisesRegex(desktop_session.DesktopSessionError, "dk_a"):
                desktop_session.resolve_inputs(empty, "a")

    def test_cli_refuses_an_invalid_policy_and_prints_the_request_path(self) -> None:
        config = self.config()
        with (
            tempfile.TemporaryDirectory() as directory,
            patch(
                "nrfix.fixture.session.identity_for_port",
                return_value="jlink:1000000101",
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
