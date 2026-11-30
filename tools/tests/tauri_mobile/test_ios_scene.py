"""The iOS scene driver: launch contract and receipt summary."""

from __future__ import annotations

import json
import os
import tempfile
import unittest
from pathlib import Path

from tools.tauri_mobile import ios_scene


class IosSceneTests(unittest.TestCase):
    def test_the_launch_contract_is_the_simctl_child_names(self) -> None:
        environment = ios_scene.launch_environment("fake")
        self.assertEqual(
            environment["SIMCTL_CHILD_BLENG_SCENE_PLAN"], "Documents/bleng-scene.json"
        )
        self.assertEqual(environment["SIMCTL_CHILD_BLENG_SCENE_BACKEND"], "fake")
        self.assertEqual(
            environment["SIMCTL_CHILD_BLENG_BOOTSTRAP_RECEIPT"],
            "Documents/bleng-bootstrap.txt",
        )

    def test_a_passed_receipt_summarizes(self) -> None:
        verdict, steps, failure = ios_scene.summarize(
            {
                "verdict": "passed",
                "steps": [{"ok": True}, {"ok": True}],
                "failure": None,
            }
        )
        self.assertEqual((verdict, steps, failure), ("passed", 2, None))

    def test_a_failed_receipt_keeps_the_detail(self) -> None:
        verdict, steps, failure = ios_scene.summarize(
            {
                "verdict": "failed",
                "steps": [{"ok": False}],
                "failure": "phase never became connected",
            }
        )
        self.assertEqual(
            (verdict, steps, failure), ("failed", 1, "phase never became connected")
        )

    def test_an_unreadable_receipt_is_not_a_pass(self) -> None:
        with self.assertRaises(ios_scene.SceneMissing):
            ios_scene.summarize({"steps": []})

    def test_a_receipt_with_a_verdict_is_read(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / ios_scene.RECEIPT_NAME
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(
                json.dumps({"scene": "scan", "verdict": "passed", "steps": []}),
                encoding="utf-8",
            )
            self.assertEqual(
                ios_scene._wait_for_receipt(path, 1.0)["verdict"], "passed"
            )

    def test_no_receipt_times_out_instead_of_inventing_one(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / ios_scene.RECEIPT_NAME
            with self.assertRaises(ios_scene.SceneMissing):
                ios_scene._wait_for_receipt(path, 0.05)

    def test_a_dashboard_newer_than_the_app_is_a_stale_build(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            app = root / "BleHub.app"
            dist = root / "dist"
            app.mkdir()
            dist.mkdir()
            index = dist / "index.html"
            index.write_text("<html></html>", encoding="utf-8")
            os.utime(app, (1_000, 1_000))
            os.utime(index, (2_000, 2_000))
            self.assertIsNotNone(ios_scene.stale_reason(app, dist))

    def test_a_fresh_app_is_not_stale(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            app = root / "BleHub.app"
            dist = root / "dist"
            app.mkdir()
            dist.mkdir()
            index = dist / "index.html"
            index.write_text("<html></html>", encoding="utf-8")
            os.utime(app, (2_000, 2_000))
            os.utime(index, (1_000, 1_000))
            self.assertIsNone(ios_scene.stale_reason(app, dist))


if __name__ == "__main__":
    unittest.main()
