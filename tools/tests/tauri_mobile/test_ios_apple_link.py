"""The iOS Apple-link patch: anchors are required, application is idempotent."""

from __future__ import annotations

import unittest

from tools.tauri_mobile import ios_apple_link

SPEC = """name: bleng-mobile
options:
  bundleIdPrefix: dev.blengine.workbench
  deploymentTarget:
    iOS: 15.0
targets:
  bleng-mobile_iOS:
    type: application
    info:
      path: bleng-mobile_iOS/Info.plist
      properties:
        LSRequiresIPhoneOS: true
        UISupportedInterfaceOrientations:
          - UIInterfaceOrientationPortrait
    dependencies:
      - framework: libapp.a
        embed: false
      - sdk: UIKit.framework
"""


class IosAppleLinkTests(unittest.TestCase):
    def test_apply_adds_all_four_pieces(self) -> None:
        patched = ios_apple_link.apply(SPEC)
        self.assertEqual(ios_apple_link.missing(patched), [])
        self.assertIn(
            "      - package: BlengAppleLauncher\n        product: BlengAppleLauncher\n",
            patched,
        )
        self.assertIn(
            "        NSBluetoothAlwaysUsageDescription: Bleng needs Bluetooth",
            patched,
        )
        self.assertIn(
            f"packages:\n  BlengAppleLauncher:\n    path: {ios_apple_link.PACKAGE_PATH}\n",
            patched,
        )
        self.assertIn("\n    iOS: 16.0\n", patched)

    def test_apply_is_idempotent(self) -> None:
        once = ios_apple_link.apply(SPEC)
        self.assertEqual(ios_apple_link.apply(once), once)

    def test_missing_anchor_fails_instead_of_half_patching(self) -> None:
        with self.assertRaises(ios_apple_link.PatchError):
            ios_apple_link.apply(SPEC.replace("      - framework: libapp.a\n", ""))
        with self.assertRaises(ios_apple_link.PatchError):
            ios_apple_link.apply(SPEC.replace("        LSRequiresIPhoneOS: true\n", ""))
        with self.assertRaises(ios_apple_link.PatchError):
            ios_apple_link.apply(SPEC.replace("    iOS: 15.0\n", ""))

    def test_a_newer_deployment_target_is_left_alone(self) -> None:
        newer = SPEC.replace("    iOS: 15.0\n", "    iOS: 17.0\n")
        patched = ios_apple_link.apply(newer)
        self.assertIn("\n    iOS: 17.0\n", patched)
        self.assertNotIn("deployment-target", ios_apple_link.missing(newer))

    def test_a_stale_package_path_is_detected_and_rewritten(self) -> None:
        stale = (
            SPEC.rstrip("\n")
            + "\n\npackages:\n  BlengAppleLauncher:\n"
            + "    path: ../../../../crates/bleng-host/apple-launcher\n"
        )
        self.assertIn("packages", ios_apple_link.missing(stale))
        patched = ios_apple_link.apply(stale)
        self.assertEqual(ios_apple_link.missing(patched), [])
        self.assertIn(f"    path: {ios_apple_link.PACKAGE_PATH}\n", patched)
        self.assertEqual(patched.count("BlengAppleLauncher:\n    path:"), 1)

    def test_check_reports_missing_parts(self) -> None:
        self.assertEqual(
            ios_apple_link.missing(SPEC),
            ["packages", "dependency", "bluetooth-usage", "deployment-target"],
        )


if __name__ == "__main__":
    unittest.main()
