"""The plugin declares exactly the runtime permissions the seam gates on at API 31+.

`BLUETOOTH_SCAN` / `BLUETOOTH_CONNECT` are the runtime gate from API 31 (Android 12) on, and both
adapters' floor is 31, so that pair is the whole permission model: the seam names it once, the
manifests declare it, and the plugins need no permission code of their own (Tauri derives
`checkPermissions` / `requestPermissions` from the `@Permission` declaration).

A manifest entry alone authorizes nothing for a dangerous permission — something has to request
it — and these files are edited apart, so the sets are compared here. A permission the seam gates
on but the plugin never requests is invisible: a scan that starts and delivers nothing, which looks
like a radio fault. That is exactly what happened once, when the below-31 branch asked for nothing.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path
from xml.etree import ElementTree

ROOT = Path(__file__).resolve().parents[3]

SEAM = (
    ROOT
    / "backends"
    / "android"
    / "java"
    / "dev"
    / "blengine"
    / "bleng"
    / "rust"
    / "BlengSeam.java"
)
ANDROID = ROOT / "integrations" / "tauri-plugin-bleng" / "android"
PLUGIN = (
    ANDROID / "src" / "main" / "java" / "dev" / "blengine" / "bleng" / "BlengPlugin.kt"
)
MANIFEST = ANDROID / "src" / "main" / "AndroidManifest.xml"
GRADLE = ANDROID / "build.gradle.kts"

PERMISSION = re.compile(r"Manifest\.permission\.(\w+)")

#: The runtime gate from API 31 on. Below it the seam maps onto a different permission, which this
#: package does not carry because it does not run there.
MODERN = {"BLUETOOTH_SCAN", "BLUETOOTH_CONNECT"}


def permissions(path: Path) -> set[str]:
    return set(PERMISSION.findall(path.read_text(encoding="utf-8")))


def manifest_permissions() -> dict[str, str | None]:
    """The manifest's permissions, with `usesPermissionFlags` where it sets one."""
    document = ElementTree.parse(MANIFEST).getroot()
    android = "{http://schemas.android.com/apk/res/android}"
    return {
        node.get(f"{android}name", "").removeprefix("android.permission."): node.get(
            f"{android}usesPermissionFlags"
        )
        for node in document.findall("uses-permission")
    }


class PermissionDeclarationTests(unittest.TestCase):
    def test_the_plugin_declares_the_modern_pair(self) -> None:
        self.assertEqual(permissions(PLUGIN), MODERN)

    def test_the_manifest_declares_the_same_pair(self) -> None:
        manifest = manifest_permissions()
        self.assertEqual(set(manifest), MODERN)
        # Without this flag on SCAN, Android 12+ filters scan results away: the scanner starts and
        # delivers nothing, which looks like a radio fault rather than a permission one.
        self.assertEqual(manifest["BLUETOOTH_SCAN"], "neverForLocation")

    def test_the_seam_still_names_what_the_plugin_requests(self) -> None:
        # One pair, named once in the shared seam: both adapters' floor is API 31.
        self.assertLessEqual(MODERN, permissions(SEAM))

    def test_the_plugin_floor_is_the_permission_model(self) -> None:
        # The two facts stand or fall together: this declaration is only complete because the app
        # cannot run below API 31.
        self.assertIn("minSdk = 31", GRADLE.read_text(encoding="utf-8"))

    def test_the_plugin_has_no_permission_code_of_its_own(self) -> None:
        # Tauri derives both commands from the annotation; a hand-written command or callback here
        # would be a second, unaligned surface.
        text = PLUGIN.read_text(encoding="utf-8")
        self.assertNotIn("@PermissionCallback", text)
        self.assertNotIn("requestPermissionForAlias", text)


if __name__ == "__main__":
    unittest.main()
