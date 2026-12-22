"""Unit tests for the bundled-window scene runner (no app, no radio, no LaunchServices)."""

from __future__ import annotations

import json
import subprocess
import tempfile
import unittest
from pathlib import Path

from tools.desktop import bundle_window as runner


def receipt(
    *oks: bool,
    verdict: str = "passed",
    failure: str | None = None,
    resources: dict | None = None,
) -> dict:
    return {
        "scene": "radio-ready",
        "verdict": verdict,
        "failure": failure,
        "resources": (
            {
                "callbacks": 0,
                "connections": 0,
                "pending_io": 0,
                "peripherals": 0,
            }
            if resources is None
            else resources
        ),
        "steps": [
            {"index": index, "op": "wait", "ok": ok, "observed": {}}
            for index, ok in enumerate(oks)
        ],
    }


class ValidateTests(unittest.TestCase):
    def test_every_passing_step_is_a_pass(self) -> None:
        self.assertEqual(runner.validate(receipt(True, True)), [])

    def test_one_failing_step_fails_the_scene(self) -> None:
        failures = runner.validate(receipt(True, False))
        self.assertEqual(len(failures), 1)
        self.assertIn("step 1 (wait)", failures[0])

    def test_a_receipt_without_steps_is_not_a_pass(self) -> None:
        self.assertIn("the receipt carries no steps", runner.validate({}))
        self.assertIn("the receipt carries no steps", runner.validate({"steps": []}))

    def test_failed_verdict_nonzero_resources_and_truncated_steps_fail(self) -> None:
        self.assertTrue(runner.validate(receipt(True, verdict="failed")))
        self.assertTrue(runner.validate(receipt(True, failure="shutdown failed")))
        self.assertTrue(
            runner.validate(
                receipt(
                    True,
                    resources={
                        "callbacks": 0,
                        "connections": 1,
                        "pending_io": 0,
                        "peripherals": 0,
                    },
                )
            )
        )
        self.assertTrue(runner.validate(receipt(True), expected_steps=2))
        self.assertTrue(runner.validate(receipt(True), expected_scene="other-scene"))

    def test_a_non_object_receipt_is_not_a_pass(self) -> None:
        self.assertEqual(
            runner.validate(["nope"]), ["the receipt is not a JSON object"]
        )


class RunTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(tempfile.mkdtemp())
        self.app = self.root / "App.app"
        self.app.mkdir()
        self.scene = self.root / "radio-ready.json"
        self.scene.write_text(
            json.dumps({"scene": "radio-ready", "steps": [{"op": "wait"}]}),
            encoding="utf-8",
        )
        self.receipt = self.root / "receipt.json"

    def test_a_missing_app_bundle_is_named(self) -> None:
        with self.assertRaises(runner.BundleSceneError) as raised:
            runner.run(self.root / "absent.app", self.scene, self.receipt)
        self.assertIn("app bundle does not exist", str(raised.exception))

    def test_a_missing_plan_is_named(self) -> None:
        with self.assertRaises(runner.BundleSceneError) as raised:
            runner.run(self.app, self.root / "absent.json", self.receipt)
        self.assertIn("scene plan does not exist", str(raised.exception))

    def test_the_launch_is_quiet_and_waits_for_a_new_instance(self) -> None:
        calls: list[list[str]] = []

        def open_app(command: list[str], **_kwargs: object) -> None:
            calls.append(command)
            self.receipt.write_text(json.dumps(receipt(True)), encoding="utf-8")

        runner.run(self.app, self.scene, self.receipt, runner=open_app)
        self.assertEqual(len(calls), 1)
        command = calls[0]
        self.assertEqual(
            command[:5], ["open", "-g", "-W", "-n", str(self.app.resolve())]
        )
        self.assertEqual(
            command[5:],
            [
                "--args",
                "--scene",
                str(self.scene.resolve()),
                "--scene-out",
                str(self.receipt.resolve()),
            ],
        )

    def test_a_timeout_names_the_consent_dialog(self) -> None:
        def slow(command: list[str], **kwargs: object) -> None:
            raise subprocess.TimeoutExpired(command, kwargs["timeout"])

        with self.assertRaises(runner.BundleSceneError) as raised:
            runner.run(self.app, self.scene, self.receipt, timeout=1.0, runner=slow)
        self.assertIn("Bluetooth consent dialog", str(raised.exception))

    def test_an_exit_without_a_receipt_is_not_a_pass(self) -> None:
        def open_and_quit(command: list[str], **_kwargs: object) -> None:
            return None

        with self.assertRaises(runner.BundleSceneError) as raised:
            runner.run(self.app, self.scene, self.receipt, runner=open_and_quit)
        self.assertIn("without writing a receipt", str(raised.exception))

    def test_a_failing_step_in_the_written_receipt_is_reported(self) -> None:
        self.scene.write_text(
            json.dumps(
                {"scene": "radio-ready", "steps": [{"op": "wait"}, {"op": "wait"}]}
            ),
            encoding="utf-8",
        )

        def open_app(command: list[str], **_kwargs: object) -> None:
            self.receipt.write_text(json.dumps(receipt(True, False)), encoding="utf-8")

        with self.assertRaises(runner.BundleSceneError) as raised:
            runner.run(self.app, self.scene, self.receipt, runner=open_app)
        self.assertIn("did not pass", str(raised.exception))


if __name__ == "__main__":
    unittest.main()
