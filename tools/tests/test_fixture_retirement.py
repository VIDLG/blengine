"""Mechanical guardrails for the Rust fixture production cutover and Zephyr retirement.

These tests do not run RF or open a device. They enforce that active CLI and Just entrypoints
route exclusively to the pinned Rust/Embassy native fixture backend and never re-expose retired
Zephyr/DirectFixture lanes.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

NATIVE_DESKTOP = ("tools/desktop/native_basic.py",)

NATIVE_RECIPE_WIRING = {
    "just/desktop/mod.just": (
        ("apple-native-basic-scenes *args", "tools.desktop.native_basic"),
    ),
    "just/tauri/radio.just": (
        ("apple-native-basic-scenes *args", "tools.desktop.native_basic"),
    ),
    "just/rf/mod.just": (
        ("scene surface platform name +args", "--fixture-backend native"),
        ("sequence surface platform *args", "--fixture-backend native"),
    ),
}

RETIRED_RECIPES = {
    "just/desktop/mod.just": (
        "apple-fixture",
        "apple-faults",
        "apple-native-faults",
        "apple-native-recovery",
        "apple-native-two-peers",
        "apple-two-peers",
    ),
    "just/tauri/radio.just": (
        "radio-fixture",
        "radio-fixtures",
        "radio-fixtures-status",
        "radio-fixtures-stop",
        "apple-radio-scenes",
        "apple-scene-coordinated",
        "apple-peer-loss",
        "radio-indication",
        "radio-notification",
        "radio-recovery",
        "apple-two-peers",
        "apple-native-peer-loss",
        "apple-radio-faults",
        "apple-radio-write-reject",
    ),
    "just/peripheral/mod.just": (
        "nrf52840-zephyr-readiness",
        "nrf52840-direct-start",
        "nrf52840-direct-serve",
        "nrf52840-doctor",
        "nrf52840-ready",
        "nrf52840-status",
        "nrf52840-stop",
        "nrf52840-desktop-session",
    ),
    "just/dev/mod.just": (
        "mutagen-sync-create",
        "mutagen-sync-status",
        "mutagen-sync-flush",
        "mutagen-sync-terminate",
    ),
}


class FixtureRetirementTests(unittest.TestCase):
    def test_native_desktop_owners_do_not_import_the_legacy_live_provider(self) -> None:
        forbidden = re.compile(
            r"(?:nrfix\.fixture\.direct|tests\.peripherals\.nrf52840\.provider|multi_fixture)"
        )
        for relative in NATIVE_DESKTOP:
            with self.subTest(path=relative):
                source = (ROOT / relative).read_text(encoding="utf-8")
                self.assertIn("NativeGattOwner", source)
                self.assertIsNone(forbidden.search(source))

    def test_rf_cli_routes_exclusively_to_native_and_retires_zephyr(self) -> None:
        source = (ROOT / "tools/rf/cli.py").read_text(encoding="utf-8")
        self.assertIn('choices=("native",)', source)
        self.assertNotIn("--reference-only", source)
        self.assertNotIn('choices=("zephyr-v2"', source)
        self.assertIn(
            "scene and sequence require explicit --fixture-backend native", source
        )
        self.assertIn("from tools.rf.managed_native import run_cli", source)

    def test_closed_loop_device_steps_are_native(self) -> None:
        from tools.abi import freeze_closed_loop

        rf_just = (ROOT / "just/rf/mod.just").read_text(encoding="utf-8")
        self.assertIn("--fixture-backend native", rf_just)
        self.assertNotIn("zephyr-v2", rf_just)
        for key, platform in (("android-sequence", "android"), ("ios-sequence", "ios")):
            step = next(item for item in freeze_closed_loop.STEPS if item.key == key)
            with self.subTest(step=key):
                self.assertEqual(
                    step.base,
                    ("pixi", "run", "just", "rf", "sequence", "rn", platform),
                )
                self.assertNotIn("zephyr-v2", step.base)

    def test_mobile_production_docs_do_not_route_gates_to_zephyr(self) -> None:
        for relative in (
            "docs/testing/mobile-scene-lanes.md",
            "docs/testing/mobile-scene-lanes.zh-CN.md",
        ):
            source = (ROOT / relative).read_text(encoding="utf-8")
            self.assertNotIn("--fixture-backend zephyr-v2", source, relative)
            command_lines = [
                line
                for line in source.splitlines()
                if line.lstrip().startswith("--fixture-backend")
            ]
            self.assertTrue(command_lines, relative)
            self.assertTrue(
                all("--fixture-backend native" in line for line in command_lines),
                relative,
            )

    def test_public_native_recipes_do_not_regress_to_direct_fixture(self) -> None:
        for relative, entries in NATIVE_RECIPE_WIRING.items():
            source = (ROOT / relative).read_text(encoding="utf-8")
            for recipe, owner in entries:
                with self.subTest(recipe=recipe):
                    start = source.find(recipe)
                    self.assertGreaterEqual(start, 0, f"missing recipe {recipe}")
                    next_recipe = source.find("\n[", start + 1)
                    body = source[start : next_recipe if next_recipe >= 0 else None]
                    self.assertIn(owner, body)

    def test_retired_zephyr_recipes_are_absent_from_active_justfiles(self) -> None:
        for relative, retired_names in RETIRED_RECIPES.items():
            source = (ROOT / relative).read_text(encoding="utf-8")
            for name in retired_names:
                with self.subTest(file=relative, recipe=name):
                    pattern = re.compile(rf"^{re.escape(name)}\b", re.MULTILINE)
                    self.assertIsNone(pattern.search(source))

    def test_legacy_desktop_direct_fixture_runners_are_removed(self) -> None:
        for retired in (
            "tools/desktop/faults.py",
            "tools/desktop/peer_loss.py",
            "tools/desktop/native_fixture.py",
            "tools/desktop/native_faults.py",
            "tools/desktop/native_subscription.py",
            "tools/desktop/native_recovery.py",
            "tools/desktop/native_two_peers.py",
            "tools/desktop/native_peer_loss.py",
            "tools/rf/android_runner.py",
            "tools/rf/scan_ble.py",
            "tools/rf/verify_fixture.py",
            "backends/apple/tests/rf_gatt.rs",
            "backends/apple/tests/rf_scan.rs",
            "backends/apple/tests/rf_timeout.rs",
        ):
            with self.subTest(retired=retired):
                self.assertFalse((ROOT / retired).exists())
        self.assertTrue((ROOT / "tools/desktop/native_basic.py").is_file())
        self.assertTrue((ROOT / "tools/desktop/scene_host.py").is_file())
        self.assertTrue((ROOT / "tests/rf-rust/Cargo.toml").is_file())


if __name__ == "__main__":
    unittest.main()
