"""The Tauri Android receipt and the fixture notification handshake."""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from tools.tauri_mobile import android_scene


class AndroidSceneTests(unittest.TestCase):
    def test_an_installed_bootstrap_is_a_verdict(self) -> None:
        self.assertEqual(
            android_scene.verdict("bleng: bootstrap=installed\n"), "installed"
        )

    def test_a_bootstrap_failure_keeps_the_platform_detail(self) -> None:
        receipt = "bleng: bootstrap=error unknown handoff ticket 7\n"
        self.assertEqual(
            android_scene.verdict(receipt), "error unknown handoff ticket 7"
        )

    def test_no_line_is_not_a_quiet_pass(self) -> None:
        with self.assertRaises(android_scene.ReceiptMissing):
            android_scene.verdict("")

    def test_the_last_adapter_state_wins(self) -> None:
        receipt = (
            "bleng: bootstrap=installed\n"
            "bleng: adapter=unknown\n"
            "bleng: adapter=powered_on\n"
        )
        self.assertEqual(android_scene.adapter_state(receipt), "powered_on")

    def test_no_adapter_line_is_reported_as_absent(self) -> None:
        self.assertIsNone(android_scene.adapter_state("bleng: bootstrap=installed\n"))

    def test_a_scene_line_carries_the_verdict_and_exit_code(self) -> None:
        receipt = "bleng: bootstrap=installed\nbleng: scene=passed code=0\n"
        self.assertEqual(android_scene.scene_result(receipt), ("passed", 0))

    def test_a_scene_that_never_ran_is_absent(self) -> None:
        self.assertIsNone(android_scene.scene_result("bleng: bootstrap=installed\n"))

    def test_the_fake_backend_must_say_so_in_its_own_receipt(self) -> None:
        # Only the in-memory path writes this line, so its absence is the platform's controller.
        self.assertEqual(
            android_scene.backend_state(
                "bleng: backend=fake\nbleng: bootstrap=installed\n"
            ),
            "fake",
        )
        self.assertIsNone(android_scene.backend_state("bleng: bootstrap=installed\n"))

    def test_the_fake_backend_is_opt_in(self) -> None:
        # Defaulting to `real` is the safety property: a lane that forgets the flag must not
        # silently install a fake radio and report a radio run.
        self.assertEqual(android_scene.parse_args(["--serial", "x"]).backend, "real")
        self.assertEqual(
            android_scene.parse_args(["--serial", "x", "--backend", "fake"]).backend,
            "fake",
        )

    def test_an_unknown_backend_is_refused(self) -> None:
        with self.assertRaises(SystemExit):
            android_scene.parse_args(["--serial", "x", "--backend", "simulator"])

    def test_the_subscription_marker_is_written(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "coordination"
            android_scene._enable_subscription(path)
            self.assertTrue((path / "subscription-enabled").is_file())

    def test_the_fixture_ack_is_reported_and_the_disable_written(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            self.assertEqual(android_scene._finish_coordination(path), "unknown")
            self.assertTrue((path / "subscription-disabled").is_file())
            (path / "value-applied").write_text("ready\n", encoding="ascii")
            self.assertEqual(android_scene._finish_coordination(path), "applied")


if __name__ == "__main__":
    unittest.main()
