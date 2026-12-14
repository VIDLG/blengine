"""Offline in-process plans, host actions, and platform IPC budgets."""

from __future__ import annotations

import json
import time
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from tools.platform.android import app_ipc as android_ipc
from tools.platform.ios import app_ipc as ios_ipc
from tools.rf import android_session, inproc_driver
from tools.rf.plans import STATUS_ID
from tools.tests.support.scene_semantics_harness import (
    ADVERTISED,
    AUTO_CONNECT_LEDGER,
    AUTO_CONNECT_SCENE,
    IO,
    LOCAL_NAME,
    RECOVERY_SCENE,
    SceneSemanticsMixin,
    _auto_connect_projection,
    _ledger,
    _Peer,
)


class InProcessHandoffTests(SceneSemanticsMixin, unittest.TestCase):
    def setUp(self) -> None:
        super().setUp()
        self.now = 100.0
        self.enterContext(patch.object(time, "monotonic", lambda: self.now))
        self.enterContext(patch.object(time, "sleep", self.advance))
        self.enterContext(patch.object(android_session, "_ANDROID_SCAN_STARTS", {}))
        self.peer = _Peer()
        self.options = self._options()
        self.options.update(fixture=self.peer)

    def advance(self, seconds):
        self.now += seconds

    def driver(self, platform="android", scene=AUTO_CONNECT_SCENE):
        args = {
            "scene": scene,
            "device": "test-phone",
            "app_id": "test.bundle",
            "output": self.output,
            "cwd": self.root,
            "expected_local_name": LOCAL_NAME,
        }
        if scene is RECOVERY_SCENE:
            args["gatt"] = {"uuid": IO["uuid"]}
        if platform == "ios":
            app = self.root / "Test.app"
            app.mkdir()
            (app / "Info.plist").write_text("offline")
            return self._ready(
                inproc_driver.InProcessIosSceneDriver(app_path=app, **args)
            )
        apk = self.root / "test.apk"
        apk.write_bytes(b"offline")
        return self._ready(
            inproc_driver.InProcessAndroidSceneDriver(
                activity="test.Main", apk=apk, **args
            )
        )

    def auto_connect(self, actions=None, *, swallow=False):
        driver = self.driver()
        frames = _auto_connect_projection()

        def app(*, plan, on_handoff, **_):
            rows = []
            values = {}
            if actions is not None:
                for action in actions:
                    try:
                        on_handoff(action)
                    except RuntimeError:
                        if not swallow:
                            raise
            for index, step in enumerate(plan["steps"]):
                op = step["op"]
                observed = {"scan-latest": ADVERTISED} if op == "tapUntil" else {}
                rows.append(
                    {"index": index, "op": op, "ok": True, "observed": observed}
                )
                if op == "handoff" and actions is None:
                    on_handoff(step["action"])
                if op == "read":
                    key = step["as"]
                    phase, name = key.split("::")
                    if step["id"] == STATUS_ID:
                        values[key] = ";".join(
                            f"{k}={v}" for k, v in frames[phase][name].items()
                        )
                    elif name == "ledger":
                        values[key] = _ledger(*AUTO_CONNECT_LEDGER)
            return {
                "driver": driver._receipt_driver,
                "verdict": "passed",
                "steps": rows,
                "observations": values,
            }

        with patch.object(android_ipc, "run_harness_plan", side_effect=app):
            driver.drive(AUTO_CONNECT_SCENE, self.options)

    def test_full_app_receipt_and_host_handoffs_pass_together(self):
        self.auto_connect()
        self.assertEqual(self.peer.calls, ["withdraw", "resume:adoption-expected"])
        self.assertEqual(self.options["observations"], list(AUTO_CONNECT_SCENE.trace))

    def test_full_app_receipt_without_host_actions_fails(self):
        with self.assertRaisesRegex(RuntimeError, "incomplete host handoffs"):
            self.auto_connect([])
        self.assertEqual(self.peer.calls, [])
        self.assertEqual(self.options["observations"], [])
        self.assertEqual(
            json.loads((self.output / "record.json").read_bytes())["status"], "failed"
        )

    def test_out_of_order_handoff_is_refused_before_mutating_the_peer(self):
        with self.assertRaisesRegex(RuntimeError, "unexpected host handoff"):
            self.auto_connect(["resume", "withdraw"])
        self.assertEqual(self.peer.calls, [])

    def test_extra_handoff_invalidates_even_a_complete_prefix(self):
        with self.assertRaisesRegex(RuntimeError, "unexpected host handoff"):
            self.auto_connect(["withdraw", "resume", "resume"], swallow=True)
        self.assertEqual(self.peer.calls, ["withdraw", "resume:adoption-expected"])
        self.assertEqual(self.options["observations"], [])

    def test_swallowed_post_guard_error_cannot_replay_or_count_as_success(self):
        def guard():
            if self.peer.calls:
                raise RuntimeError("lease lost during withdraw")

        self.options["require_app_authority"] = guard
        with self.assertRaisesRegex(RuntimeError, "lease lost during withdraw"):
            self.auto_connect(["withdraw", "withdraw", "resume"], swallow=True)
        self.assertEqual(self.peer.calls, ["withdraw"])

    def fill_window(self, count):
        for _ in range(count):
            android_session.pace_android_scan_start("test-phone", "test.bundle")

    def test_android_throttle_refuses_a_wait_that_cannot_fit_before_ipc(self):
        self.fill_window(5)
        driver = self.driver()
        with (
            patch.object(android_ipc, "run_harness_plan") as ipc,
            self.assertRaises(TimeoutError),
        ):
            driver.drive(AUTO_CONNECT_SCENE, self.options)
        ipc.assert_not_called()
        self.assertEqual(self.now, 100)

    def test_android_resume_throttle_cannot_ack_a_late_scan(self):
        self.fill_window(4)
        driver = self.driver(scene=RECOVERY_SCENE)

        def app(*, on_handoff, **_):
            on_handoff("drop")
            on_handoff("resume")
            self.fail("the next scan must not be acknowledged")

        with (
            patch.object(android_ipc, "run_harness_plan", side_effect=app),
            self.assertRaises(TimeoutError),
        ):
            driver.drive(RECOVERY_SCENE, self.options)
        self.assertEqual(self.peer.calls, ["drop", "resume"])
        self.assertEqual(self.now, 100)

    def test_android_and_ios_plan_build_spend_the_original_budget(self):
        build = inproc_driver.build_harness_plan

        def slow_build(*args, **kwargs):
            self.advance(2)
            return build(*args, **kwargs)

        for platform, ipc in (("ios", ios_ipc), ("android", android_ipc)):
            driver = self.driver(platform)
            deadline = self.now + 5
            with (
                self.subTest(platform=platform),
                patch.object(
                    inproc_driver, "build_harness_plan", side_effect=slow_build
                ),
                patch.object(
                    ipc, "run_harness_plan", side_effect=RuntimeError("IPC boundary")
                ) as send,
                self.assertRaisesRegex(RuntimeError, "IPC boundary"),
            ):
                driver._run_scene_plan(
                    self.root, {"deadline": deadline}, timeout=10, on_handoff=self.fail
                )
            self.assertEqual(send.call_args.kwargs["deadline"], deadline)
            self.assertEqual(send.call_args.kwargs["timeout"], 3)

    def test_android_handoff_finishing_at_deadline_sends_no_ack_or_cleanup_ipc(self):
        def shell(serial, app_id, command, **_):
            self.assertLess(self.now, 101)
            return "001-withdraw.req" if command.startswith("ls ") else ""

        def handoff(action):
            self.assertEqual(action, "withdraw")
            self.peer.withdraw_advertising(deadline=101)
            self.advance(1)

        with (
            patch.object(android_ipc, "_can_run_as", return_value=True),
            patch.object(android_ipc, "_adb", return_value=""),
            patch.object(android_ipc, "_app_shell", side_effect=shell),
            self.assertRaises(TimeoutError),
        ):
            android_ipc.run_harness_plan(
                serial="test-phone",
                plan={},
                timeout=1,
                on_handoff=handoff,
                launch=False,
            )
        self.assertEqual(self.peer.calls, ["withdraw"])

    def test_failed_android_ipc_cleanup_preserves_the_handoff_error(self):
        def shell(serial, app_id, command, **_):
            if command.startswith("rm -rf bleng-scene.json "):
                raise OSError("cleanup transport lost")
            return "001-withdraw.req" if command.startswith("ls ") else ""

        def handoff(action):
            self.peer.withdraw_advertising(deadline=101)
            raise RuntimeError("lease lost after withdrawal")

        with (
            patch.object(android_ipc, "_can_run_as", return_value=True),
            patch.object(android_ipc, "_adb", return_value=""),
            patch.object(android_ipc, "_app_shell", side_effect=shell),
            self.assertRaisesRegex(
                RuntimeError, "lease lost after withdrawal"
            ) as caught,
        ):
            android_ipc.run_harness_plan(
                serial="test-phone",
                plan={},
                timeout=1,
                on_handoff=handoff,
                launch=False,
            )
        self.assertIn("cleanup transport lost", str(caught.exception.__notes__))
        self.assertEqual(self.peer.calls, ["withdraw"])

    def test_ios_handoff_finishing_at_deadline_sends_no_ack_or_receipt_poll(self):
        def pull(device, bundle, source, destination, **_):
            self.assertEqual(source, ios_ipc.HANDOFF_DIR)
            (destination / "001-withdraw.req").write_text("ready")
            return True

        def handoff(action):
            self.assertEqual(action, "withdraw")
            self.peer.withdraw_advertising(deadline=101)
            self.advance(1)

        with (
            patch.object(ios_ipc, "copy_from_container", side_effect=pull),
            patch.object(ios_ipc, "copy_to_container") as push,
            self.assertRaises(TimeoutError),
        ):
            ios_ipc.run_harness_plan(
                device="test-phone",
                bundle_id="test.bundle",
                plan={},
                timeout=1,
                on_handoff=handoff,
                launch=False,
            )
        self.assertEqual(self.peer.calls, ["withdraw"])
        push.assert_called_once()
        self.assertEqual(push.call_args.args[3], ios_ipc.PLAN_NAME)

    def test_slow_android_staging_cannot_publish_a_plan_after_expiry(self):
        def send(serial, *args, timeout, **_):
            self.assertLessEqual(timeout, 101 - self.now)
            if args[0] == "push":
                self.advance(1)
            return ""

        with (
            patch.object(android_ipc, "_can_run_as", return_value=True),
            patch.object(android_ipc, "_adb", side_effect=send) as adb,
            self.assertRaises(TimeoutError),
        ):
            android_ipc.run_harness_plan(
                serial="test-phone",
                plan={},
                timeout=40,
                deadline=101,
                on_handoff=self.fail,
                launch=False,
            )
        self.assertEqual(
            [call.args[1] for call in adb.call_args_list], ["shell", "push"]
        )

    def test_slow_ios_staging_cannot_start_polling_or_launch_after_expiry(self):
        def copy(*args, timeout, **_):
            self.assertEqual(timeout, 1)
            self.advance(1)
            return SimpleNamespace(returncode=0)

        with (
            patch.object(ios_ipc, "_devicectl", side_effect=copy) as commands,
            self.assertRaises(TimeoutError),
        ):
            ios_ipc.run_harness_plan(
                device="test-phone",
                bundle_id="test.bundle",
                plan={},
                timeout=1,
                deadline=150,
                on_handoff=self.fail,
            )
        commands.assert_called_once()
