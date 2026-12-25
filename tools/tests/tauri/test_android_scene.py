"""The Tauri Android receipt and the fixture notification handshake."""

from __future__ import annotations

import json
import unittest
from unittest import mock

from tools.platform.android import app_ipc as android_scene
from tools.scenes import receipts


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

    def test_the_verdict_is_the_json_document(self) -> None:
        report = android_scene.scene_result(
            {"verdict": "passed", "steps": [], "failure": None}
        )
        self.assertIsNotNone(report)
        assert report is not None
        self.assertEqual(report.verdict, "passed")
        self.assertTrue(report.passed)

    def test_a_refused_plan_is_a_verdict_not_an_absence(self) -> None:
        # The App rejects a plan it cannot parse before running it: the same document carries the
        # verdict and the reason. An absent document must stay distinguishable from this.
        report = android_scene.scene_result(
            {
                "verdict": "plan-error",
                "steps": [],
                "failure": 'step 4: `handoff` action "peer-withdraw" is not in the vocabulary',
            }
        )
        self.assertIsNotNone(report)
        assert report is not None
        self.assertEqual(report.verdict, "plan-error")
        self.assertIn("not in the vocabulary", report.detail)
        self.assertFalse(report.passed)

    def test_an_undeclared_verdict_is_not_a_verdict(self) -> None:
        self.assertIsNone(
            android_scene.scene_result({"verdict": "skipped", "steps": []})
        )
        self.assertIsNone(android_scene.scene_result(None))
        self.assertIsNone(android_scene.scene_result({"steps": []}))

    def test_a_plan_with_no_verdict_is_a_failure(self) -> None:
        # Fail-closed: the same launch writes `bootstrap=installed adapter=…` before it reads the
        # plan, so silence after a push means the scene never ran — not that nothing was asked.
        self.assertEqual(
            android_scene.outcome(bootstrap="installed", report=None, plan_given=True),
            1,
        )
        self.assertEqual(
            android_scene.outcome(bootstrap="installed", report=None, plan_given=False),
            0,
        )
        self.assertEqual(
            android_scene.outcome(
                bootstrap="installed",
                report=android_scene.SceneReport("failed", ""),
                plan_given=True,
            ),
            1,
        )
        self.assertEqual(
            android_scene.outcome(
                bootstrap="installed",
                report=android_scene.SceneReport("passed", ""),
                plan_given=True,
            ),
            0,
        )

    def test_the_fake_backend_is_opt_in(self) -> None:
        # Defaulting to `real` is the safety property: a lane that forgets the flag must not
        # silently install a fake radio and report a radio run.
        self.assertEqual(android_scene.parse_args(["--serial", "x"]).backend, "real")
        self.assertEqual(
            android_scene.parse_args(["--serial", "x", "--backend", "fake"]).backend,
            "fake",
        )

    def test_the_rust_backend_is_the_only_real_one(self) -> None:
        # The Kotlin backend is gone: `real` means the phone's controller through
        # `backends/android`, so there is nothing to choose and no marker to write.
        self.assertEqual(
            (android_scene.REAL_BACKEND, android_scene.FAKE_BACKEND),
            ("real", "fake"),
        )
        self.assertFalse(hasattr(android_scene, "RUST_BACKEND"))

    def test_an_unknown_backend_is_refused(self) -> None:
        with self.assertRaises(SystemExit):
            android_scene.parse_args(["--serial", "x", "--backend", "simulator"])

    def test_the_lane_names_come_from_the_contract(self) -> None:
        self.assertEqual(android_scene.PLAN_NAME, receipts.TAURI.plan_name)
        self.assertEqual(android_scene.SCENE_RECEIPT, receipts.TAURI.scene_receipt)
        self.assertEqual(android_scene.BOOTSTRAP_RECEIPT, receipts.TAURI.bootstrap_name)
        self.assertEqual(android_scene.BACKEND_MARKER, receipts.TAURI.marker_name)

    def test_run_scoped_receipt_names_follow_the_contract(self) -> None:
        self.assertEqual(
            receipts.TAURI.receipt_for("run-123"), "bleng-scene-receipt-run-123.json"
        )
        self.assertEqual(receipts.TAURI.receipt_for(None), android_scene.SCENE_RECEIPT)

    def test_ack_app_handoff_chowns_handoff_dir_and_ack_when_using_root(self) -> None:
        commands: list[tuple[str, bool, bool]] = []

        def fake_shell(
            serial,
            app_id,
            cmd,
            *,
            use_run_as,
            check=False,
            deadline=None,
            merge_stderr=True,
        ):
            commands.append((cmd, use_run_as, check))
            return ""

        with mock.patch.object(android_scene, "_app_shell", side_effect=fake_shell):
            android_scene._ack_app_handoff(
                "dev-1",
                "dev.blengine.reactnative.host",
                "001-publish.req",
                "001-publish.ack",
                use_run_as=False,
                remove_req=True,
            )
            android_scene._ack_app_handoff(
                "dev-1",
                "dev.blengine.workbench",
                "001-publish.req",
                "001-publish.ack",
                use_run_as=True,
                remove_req=False,
            )

        root_cmd, root_run_as, root_check = commands[0]
        self.assertFalse(root_run_as)
        self.assertTrue(root_check)
        self.assertIn("chown $(stat -c %u:%g .) handoff", root_cmd)
        self.assertIn("chown $(stat -c %u:%g .) handoff/001-publish.ack.tmp", root_cmd)
        self.assertIn(
            "mv handoff/001-publish.ack.tmp handoff/001-publish.ack", root_cmd
        )

        runas_cmd, runas_flag, runas_check = commands[1]
        self.assertTrue(runas_flag)
        self.assertTrue(runas_check)
        self.assertNotIn("chown", runas_cmd)

    def test_run_harness_plan_chowns_handoff_and_plan_for_release_apk(self) -> None:
        shell_cmds: list[str] = []
        receipt = {
            "schema_version": 1,
            "driver": "react-native",
            "scene": "scan",
            "run_id": "run-abc",
            "verdict": "passed",
            "steps": [],
        }

        def fake_shell(
            serial,
            app_id,
            cmd,
            *,
            use_run_as,
            check=False,
            deadline=None,
            merge_stderr=True,
        ):
            shell_cmds.append(cmd)
            if cmd.startswith("ls "):
                return android_scene._RECEIPT_SENTINEL
            if cmd.startswith("cat "):
                return json.dumps(receipt)
            return ""

        with (
            mock.patch.object(android_scene, "_can_run_as", return_value=False),
            mock.patch.object(android_scene, "_adb", return_value=""),
            mock.patch.object(android_scene, "_app_shell", side_effect=fake_shell),
        ):
            out = android_scene.run_harness_plan(
                serial="dev-1",
                plan={"scene": "scan", "run_id": "run-abc", "steps": []},
                timeout=5.0,
                on_handoff=lambda _a: None,
                app_id="dev.blengine.reactnative.host",
                activity="dev.blengine.reactnative.host.MainActivity",
                launch=False,
            )

        self.assertEqual(out["verdict"], "passed")
        self.assertTrue(
            any("chown $(stat -c %u:%g .) 'handoff'" in c for c in shell_cmds)
        )
        self.assertTrue(
            any(
                "chown $(stat -c %u:%g .) 'bleng-scene.json.tmp'" in c
                for c in shell_cmds
            )
        )


if __name__ == "__main__":
    unittest.main()
