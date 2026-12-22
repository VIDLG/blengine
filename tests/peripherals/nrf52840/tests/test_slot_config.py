"""Tests for the DK slot config resolver: pure local config resolution, no device access."""

from __future__ import annotations

import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tests.peripherals.nrf52840 import slot_config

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
class SlotConfigTests(unittest.TestCase):
    def config(self, text: str = CONFIG) -> Path:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        path = Path(temporary.name) / "blengine.local.toml"
        path.write_text(text, encoding="utf-8")
        return path

    def test_each_slot_resolves_its_own_profile_port_serial_and_service(self) -> None:
        config = self.config()
        a = slot_config.resolve_inputs(config, "a")
        b = slot_config.resolve_inputs(config, "b")
        self.assertEqual(a.profile.name, "multifunction-rf-v2-a.json")
        self.assertEqual(b.profile.name, "multifunction-rf-v2-b.json")
        self.assertEqual(a.port, "/dev/cu.usbmodem0010000001011")
        self.assertEqual(b.port, "/dev/cu.usbmodem0010000001001")
        self.assertEqual(a.probe_serial, "001000000101")
        self.assertEqual(b.probe_serial, "001000000100")
        self.assertEqual(a.service_uuid, "fd600000-0000-4000-8000-000000000000")
        self.assertEqual(b.service_uuid, "fd700000-0000-4000-8000-000000000000")
        self.assertNotEqual(a.service_uuid, b.service_uuid)

    def test_slot_overrides_select_profile_and_port(self) -> None:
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
            a = slot_config.resolve_inputs(config, "a")
            b = slot_config.resolve_inputs(config, "b")
        self.assertEqual(a.port, "/dev/cu.override")
        self.assertEqual(a.profile, profile.resolve())
        self.assertEqual(a.service_uuid, "override")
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
                self.assertRaises(slot_config.SlotConfigError),
            ):
                slot_config.resolve_inputs(config, "a")

    def test_only_selected_slot_needs_live_inputs(self) -> None:
        config = self.config(CONFIG.split('port = "/dev/cu.usbmodem0010000001001"')[0])
        self.assertEqual(slot_config.resolve_inputs(config, "a").slot, "a")
        with self.assertRaisesRegex(slot_config.SlotConfigError, r"dk_b\.port"):
            slot_config.resolve_inputs(config, "b")
        with (
            patch.dict(os.environ, {"BLENG_NRF52840_DK_B_PORT": "/dev/cu.b"}),
            self.assertRaisesRegex(slot_config.SlotConfigError, r"dk_b\.profile"),
        ):
            slot_config.resolve_inputs(config, "b")

    def test_unknown_slot_and_missing_device_fail_closed(self) -> None:
        with self.assertRaisesRegex(slot_config.SlotConfigError, "slot must be"):
            slot_config.resolve_inputs(self.config(), "c")
        with tempfile.TemporaryDirectory() as directory:
            empty = Path(directory) / "blengine.local.toml"
            empty.write_text("[peripheral_nrf52840]\n", encoding="utf-8")
            with self.assertRaisesRegex(slot_config.SlotConfigError, "dk_a"):
                slot_config.resolve_inputs(empty, "a")


if __name__ == "__main__":
    unittest.main()
