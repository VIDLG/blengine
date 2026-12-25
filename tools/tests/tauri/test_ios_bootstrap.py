"""The Tauri iOS bootstrap receipt: parsing and the one fact it is allowed to claim."""

from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from tools.tauri_mobile import ios_bootstrap


class IosBootstrapTests(unittest.TestCase):
    def test_an_installed_owner_is_a_verdict(self) -> None:
        self.assertEqual(
            ios_bootstrap.verdict("bleng: bootstrap=installed\n"), "installed"
        )

    def test_a_failure_keeps_the_platform_detail(self) -> None:
        receipt = "bleng: bootstrap=error cannot build the Apple backend: not linked\n"
        self.assertEqual(
            ios_bootstrap.verdict(receipt),
            "error cannot build the Apple backend: not linked",
        )

    def test_no_line_is_not_a_quiet_pass(self) -> None:
        with self.assertRaises(ios_bootstrap.ReceiptMissing):
            ios_bootstrap.verdict("")

    def test_the_last_adapter_state_is_the_answer(self) -> None:
        receipt = (
            "bleng: bootstrap=installed\n"
            "bleng: adapter=unknown\n"
            "bleng: adapter=powered_on\n"
        )
        self.assertEqual(ios_bootstrap.adapter_state(receipt), "powered_on")

    def test_no_adapter_line_is_reported_as_absent(self) -> None:
        self.assertIsNone(ios_bootstrap.adapter_state("bleng: bootstrap=installed\n"))

    def test_the_app_identifier_comes_from_the_sample(self) -> None:
        self.assertEqual(ios_bootstrap.app_identifier(), "dev.blengine.workbench")

    def test_the_app_path_is_named_by_the_config(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            conf = Path(temporary) / "tauri.conf.json"
            conf.write_text(
                json.dumps({"productName": "Synthetic App"}), encoding="utf-8"
            )
            self.assertEqual(ios_bootstrap.app_path(conf).name, "Synthetic App.app")

    def test_the_app_path_prefers_patched_compact_bundle_over_stale_spaced_bundle(
        self,
    ) -> None:
        from unittest.mock import patch

        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            conf = root / "tauri.conf.json"
            conf.write_text(
                json.dumps({"productName": "BLEngine Workbench"}), encoding="utf-8"
            )
            (root / "BLEngine Workbench.app").mkdir()
            (root / "BLEngineWorkbench.app").mkdir()
            with patch.object(ios_bootstrap, "APP_ROOT", root):
                self.assertEqual(
                    ios_bootstrap.app_path(conf).name, "BLEngineWorkbench.app"
                )


if __name__ == "__main__":
    unittest.main()
