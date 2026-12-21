"""Mechanical guardrails for the Rust fixture production cutover.

These tests do not run RF or open a device. They keep the production entrypoints explicit while
allowing the reviewed Python DirectFixture implementation to remain available for reference and
historical replay.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

NATIVE_DESKTOP = (
    "tools/desktop/native_basic.py",
    "tools/desktop/native_faults.py",
    "tools/desktop/native_peer_loss.py",
    "tools/desktop/native_recovery.py",
    "tools/desktop/native_subscription.py",
    "tools/desktop/native_two_peers.py",
)

NATIVE_RECIPE_WIRING = {
    "just/desktop/mod.just": (
        ("apple-native-basic-scenes *args", "tools.desktop.native_basic"),
        ("apple-faults *args", "tools.desktop.native_faults"),
        ("apple-native-recovery *args", "tools.desktop.native_recovery"),
        ("apple-two-peers *args", "tools.desktop.native_two_peers"),
    ),
    "just/tauri/radio.just": (
        ("apple-native-basic-scenes *args", "tools.desktop.native_basic"),
        ("radio-indication *args", "tools.desktop.native_subscription"),
        ("radio-notification *args", "tools.desktop.native_subscription"),
        ("radio-recovery *args", "tools.desktop.native_recovery"),
        ("apple-two-peers *args", "tools.desktop.native_two_peers"),
        ("apple-native-peer-loss *args", "tools.desktop.native_peer_loss"),
        ("apple-radio-faults *args", "tools.desktop.native_faults"),
        ("apple-radio-write-reject *args", "tools.desktop.native_faults"),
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

    def test_native_routing_is_explicit_and_has_no_implicit_fixture_backend(
        self,
    ) -> None:
        source = (ROOT / "tools/rf/cli.py").read_text(encoding="utf-8")
        self.assertIn('choices=("zephyr-v2", "native")', source)
        self.assertIn("--reference-only", source)
        self.assertIn("scene and sequence require explicit --fixture-backend", source)
        self.assertIn('if args.fixture_backend == ["native"]:', source)
        self.assertIn("from tools.rf.managed_native import run_cli", source)

    def test_closed_loop_device_steps_are_native(self) -> None:
        from tools.abi import freeze_closed_loop

        for key in ("android-sequence", "ios-sequence"):
            step = next(item for item in freeze_closed_loop.STEPS if item.key == key)
            with self.subTest(step=key):
                self.assertEqual(
                    step.base[step.base.index("--fixture-backend") + 1], "native"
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


if __name__ == "__main__":
    unittest.main()
