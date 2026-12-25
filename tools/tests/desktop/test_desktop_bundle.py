"""Unit tests for the offline desktop bundle invariants."""

from __future__ import annotations

import hashlib
import json
import plistlib
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Any

from tools.desktop import bundle


def write_json(path: Path, document: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(document), encoding="utf-8")


def write_plist(path: Path, document: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("wb") as stream:
        plistlib.dump(document, stream)


class BundleInspectTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temporary = TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.root = Path(self._temporary.name) / "tauri"
        self.ui_root = Path(self._temporary.name) / "ui"
        self.config: dict[str, Any] = {
            "productName": "BLEngine",
            "version": "0.0.0",
            "identifier": "dev.blengine.quickstart",
            "build": {"frontendDist": "../ui/dist"},
            "app": {"security": {"csp": "default-src 'self'; script-src 'self'"}},
            "bundle": {
                "active": True,
                "targets": ["app"],
                "icon": ["icons/icon.icns"],
                "macOS": {
                    "minimumSystemVersion": "13.0",
                    "entitlements": "Entitlements.plist",
                },
            },
        }
        self.publish()

    def publish(self) -> None:
        write_json(self.root / "tauri.conf.json", self.config)
        (self.root / "Cargo.toml").write_text(
            '[package]\nname = "bleng-desktop-window"\nversion = "0.0.0"\n',
            encoding="utf-8",
        )
        png = b"\x89PNG\r\n\x1a\nfake"
        (self.root / "icons").mkdir(parents=True, exist_ok=True)
        (self.root / "icons" / "icon.png").write_bytes(png)
        (self.root / "icons" / "icon.icns").write_bytes(b"icns fake")
        (self.root / "icons" / "icon.icns.sha256").write_text(
            hashlib.sha256(png).hexdigest() + "\n", encoding="ascii"
        )
        write_plist(
            self.root / "Entitlements.plist",
            {"com.apple.security.device.bluetooth": True},
        )
        write_plist(
            self.root / "Info.plist",
            {"NSBluetoothAlwaysUsageDescription": "BLEngine uses Bluetooth."},
        )
        write_json(self.ui_root / "package.json", {"version": "0.0.0"})
        (self.ui_root / "dist").mkdir(parents=True, exist_ok=True)
        (self.ui_root / "dist" / "index.html").write_text(
            "<html></html>", encoding="utf-8"
        )

    def failed(self) -> set[str]:
        app = bundle.App(
            name="test",
            root=self.root,
            identifier="dev.blengine.quickstart",
            product="BLEngine",
        )
        return {
            check.name for check in bundle.inspect(app, self.ui_root) if not check.ok
        }

    def test_a_complete_bundle_config_passes(self) -> None:
        self.assertEqual(self.failed(), set())

    def test_bundling_must_be_enabled_and_target_an_app(self) -> None:
        self.config["bundle"]["active"] = False
        self.publish()
        self.assertEqual(self.failed(), {"bundle.active"})
        self.config["bundle"]["active"] = True
        self.config["bundle"]["targets"] = ["dmg"]
        self.publish()
        self.assertEqual(self.failed(), {"bundle.targets"})

    def test_the_version_must_agree_across_the_three_files(self) -> None:
        write_json(self.ui_root / "package.json", {"version": "1.2.3"})
        self.assertEqual(self.failed(), {"version"})

    def test_a_stale_icns_conversion_is_refused(self) -> None:
        (self.root / "icons" / "icon.png").write_bytes(b"different picture")
        self.assertEqual(self.failed(), {"icon.icns.fresh"})

    def test_bluetooth_permission_material_must_be_present(self) -> None:
        write_plist(
            self.root / "Entitlements.plist", {"com.apple.security.app-sandbox": True}
        )
        self.assertEqual(self.failed(), {"entitlements"})
        write_plist(
            self.root / "Entitlements.plist",
            {"com.apple.security.device.bluetooth": True},
        )
        self.assertEqual(self.failed(), set())
        # A blank string is not a description: the user would get an empty permission prompt.
        write_plist(
            self.root / "Info.plist", {"NSBluetoothAlwaysUsageDescription": "  "}
        )
        self.assertEqual(self.failed(), {"Info.plist"})

    def test_an_empty_frontend_or_inline_script_csp_is_refused(self) -> None:
        for entry in (self.ui_root / "dist").iterdir():
            entry.unlink()
        self.assertEqual(self.failed(), {"frontendDist"})
        # A non-empty dist directory that lacks index.html is still unusable.
        (self.ui_root / "dist" / "placeholder.txt").write_text("x", encoding="utf-8")
        self.assertEqual(self.failed(), {"frontendDist"})
        (self.ui_root / "dist" / "placeholder.txt").unlink()
        (self.ui_root / "dist" / "index.html").write_text(
            "<html></html>", encoding="utf-8"
        )
        # Missing or empty frontendDist must not silently resolve to `root` itself.
        self.config["build"]["frontendDist"] = ""
        self.publish()
        self.assertIn("frontendDist", self.failed())
        self.config["build"]["frontendDist"] = "../ui/dist"
        self.config["app"]["security"]["csp"] = "script-src 'self' 'unsafe-inline'"
        self.publish()
        self.assertEqual(self.failed(), {"csp"})

    def test_an_unknown_identifier_is_refused(self) -> None:
        self.config["identifier"] = "com.example.other"
        self.publish()
        self.assertEqual(self.failed(), {"identifier"})

    def test_a_moved_product_name_is_refused(self) -> None:
        self.config["productName"] = "SomethingElse"
        self.publish()
        self.assertEqual(self.failed(), {"productName"})


class AppRegistryTests(unittest.TestCase):
    """The registry is what puts an app under `just tauri::bundle-check`."""

    def test_every_registered_app_names_its_own_config(self) -> None:
        for name, app in bundle.APPS.items():
            with self.subTest(app=name):
                self.assertEqual(app.name, name)
                self.assertTrue((app.root / "tauri.conf.json").is_file())

    def test_the_cli_refuses_an_unregistered_app(self) -> None:
        with self.assertRaises(SystemExit):
            bundle.main(["check", "not-an-app"])


if __name__ == "__main__":
    unittest.main()
