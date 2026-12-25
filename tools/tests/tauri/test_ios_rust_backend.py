"""The Tauri iOS project patch for the Rust CoreBluetooth backend."""

from __future__ import annotations

import unittest

from tools.tauri_mobile import ios_rust_backend

TEMPLATE = """\
targets:
  app:
    dependencies:
      - framework: libapp.a
        embed: false
      - sdk: Security.framework
    info:
      properties:
        LSRequiresIPhoneOS: true
"""


class PatchTests(unittest.TestCase):
    def test_a_plain_template_lacks_both_facts(self) -> None:
        self.assertEqual(
            ios_rust_backend.missing(TEMPLATE),
            ["CoreBluetooth.framework", "usage strings", "background modes"],
        )

    def test_apply_adds_the_framework_and_the_usage_strings(self) -> None:
        patched = ios_rust_backend.apply(TEMPLATE)
        self.assertEqual(ios_rust_backend.missing(patched), [])
        self.assertIn("      - sdk: CoreBluetooth.framework\n", patched)
        self.assertIn("NSBluetoothAlwaysUsageDescription", patched)
        self.assertIn("NSBluetoothPeripheralUsageDescription", patched)
        self.assertIn("UIBackgroundModes:", patched)
        self.assertIn("- bluetooth-central", patched)

    def test_apply_is_idempotent(self) -> None:
        once = ios_rust_backend.apply(TEMPLATE)
        self.assertEqual(ios_rust_backend.apply(once), once)

    def test_a_moved_framework_anchor_is_named(self) -> None:
        with self.assertRaises(ios_rust_backend.PatchError):
            ios_rust_backend.apply(
                TEMPLATE.replace("Security.framework", "Other.framework")
            )

    def test_a_moved_info_anchor_is_named(self) -> None:
        with self.assertRaises(ios_rust_backend.PatchError):
            ios_rust_backend.apply(TEMPLATE.replace("LSRequiresIPhoneOS", "Other"))

    def test_spaced_product_name_is_reported_missing_and_patched(self) -> None:
        already_wired = ios_rust_backend.apply(TEMPLATE) + (
            "    settings:\n      PRODUCT_NAME: BLEngine Workbench\n"
        )
        self.assertEqual(
            ios_rust_backend.missing(already_wired), ["product name (no spaces)"]
        )
        patched = ios_rust_backend.apply(already_wired)
        self.assertEqual(ios_rust_backend.missing(patched), [])
        self.assertIn("      PRODUCT_NAME: BLEngineWorkbench\n", patched)


if __name__ == "__main__":
    unittest.main()
