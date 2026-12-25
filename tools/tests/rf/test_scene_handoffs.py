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
from tools.rf.plans import STATUS_ID, build_harness_plan, handoff_step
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
                observed: dict = {"scan-latest": ADVERTISED} if op == "tapUntil" else {}
                if op == "handoff":
                    observed = {"handoff": step["action"]}
                    if actions is None:
                        on_handoff(step["action"])
                elif op == "setText":
                    observed = {"typed": step["id"], "value": step["text"]}
                elif op == "read":
                    key = step["as"]
                    phase, name = key.split("::")
                    if step["id"] == STATUS_ID:
                        text = ";".join(
                            f"{k}={v}" for k, v in frames[phase][name].items()
                        )
                    elif name == "ledger":
                        text = _ledger(*AUTO_CONNECT_LEDGER)
                    else:
                        text = ""
                    values[key] = text
                    observed = {"text": text}
                rows.append(
                    {
                        "index": index,
                        "op": op,
                        "step": step,
                        "ok": True,
                        "observed": observed,
                    }
                )
            return {
                "schema_version": 1,
                "run_id": plan["run_id"],
                "scene": plan["scene"],
                "driver": driver._receipt_driver,
                "verdict": "passed",
                "steps": rows,
                "observations": values,
            }

        with patch.object(android_ipc, "run_harness_plan", side_effect=app):
            driver.drive(AUTO_CONNECT_SCENE, self.options)

    def test_full_app_receipt_and_host_handoffs_pass_together(self):
        self.auto_connect()
        self.assertEqual(self.peer.calls, ["withdraw", "resume"])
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
        self.assertEqual(self.peer.calls, ["withdraw", "resume"])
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
            self.peer.update_advertising("RF-Test-A", connectable=False)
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
            self.peer.update_advertising("RF-Test-A", connectable=False)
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

    def run_ios_plan(self, steps, pull, *, timeout=10):
        plan = build_harness_plan(
            "offline", steps, run_id=self.run_id, sequenced_handoffs=True
        )
        self.actions = []
        with (
            patch.object(ios_ipc, "copy_from_container", side_effect=pull),
            patch.object(ios_ipc, "copy_to_container") as self.push,
            patch.object(ios_ipc, "_devicectl", side_effect=self.fail),
        ):
            return ios_ipc.run_harness_plan(
                device="test-phone",
                bundle_id="test.bundle",
                plan=plan,
                timeout=timeout,
                on_handoff=self.actions.append,
                launch=False,
            )

    def test_ios_acks_advance_without_sleep_or_intermediate_receipt_pulls(self):
        pulls = []
        requests = iter([None, "001-drop.req", "002-resume.req", "003-drop.req", None])
        receipt = {"run_id": self.run_id, "verdict": "passed"}

        def pull(device, bundle, source, destination, **_):
            pulls.append((source, self.now))
            if source == ios_ipc.HANDOFF_DIR:
                name = next(requests)
                if name:
                    (destination / name).write_text(json.dumps({"run_id": self.run_id}))
            elif len(self.actions) == 3:
                destination.write_text(json.dumps(receipt))
            return True

        steps = [
            {"op": "activate"},
            *(handoff_step(a) for a in ("drop", "resume", "drop")),
        ]
        self.assertEqual(self.run_ios_plan(steps, pull), receipt)
        self.assertEqual(self.actions, ["drop", "resume", "drop"])
        self.assertEqual(
            [call.args[3] for call in self.push.call_args_list],
            [
                ios_ipc.PLAN_NAME,
                "Documents/handoff/001-drop.ack",
                "Documents/handoff/002-resume.ack",
                "Documents/handoff/003-drop.ack",
            ],
        )
        self.assertEqual(
            [source for source, _ in pulls],
            [ios_ipc.HANDOFF_DIR] * 5 + [ios_ipc.receipt_container_path(self.run_id)],
        )
        self.assertEqual({at for _, at in pulls[1:]}, {100 + ios_ipc.POLL})

    def test_ios_unexpected_request_after_last_ack_cannot_be_hidden_by_pass(self):
        def pull(device, bundle, source, destination, **_):
            if source == ios_ipc.HANDOFF_DIR:
                name = "002-resume.req" if self.actions else "001-drop.req"
                (destination / name).write_text(json.dumps({"run_id": self.run_id}))
            else:
                destination.write_text(
                    json.dumps({"run_id": self.run_id, "verdict": "passed"})
                )
            return True

        with self.assertRaisesRegex(ios_ipc.IosDeviceSceneError, "unexpected"):
            self.run_ios_plan([handoff_step("drop")], pull)
        self.assertEqual(self.actions, ["drop"])
        self.assertEqual(self.push.call_count, 2)

    def test_ios_early_failure_is_visible_while_a_handoff_is_missing(self):
        receipt = {"run_id": self.run_id, "verdict": "failed", "failure": "before drop"}
        probes = []

        def pull(device, bundle, source, destination, **_):
            if source == ios_ipc.HANDOFF_DIR:
                return False
            probes.append(self.now)
            destination.write_text(json.dumps(receipt))
            return True

        steps = [handoff_step("drop")]
        self.assertEqual(self.run_ios_plan(steps, pull), receipt)
        self.assertLessEqual(self.now - 100, 1.0)
        self.assertEqual(self.actions, [])
        self.assertEqual(len(probes), 1)
        self.assertEqual(self.run_ios_plan(steps, pull, timeout=0.05), receipt)

    def test_ios_pending_handoff_ignores_foreign_requests_and_receipts(self):
        probes = []

        def pull(device, bundle, source, destination, **_):
            if source == ios_ipc.HANDOFF_DIR:
                (destination / "001-resume.req").write_text('{"run_id":"old"}')
                return True
            probes.append(self.now)
            receipt = (
                {"run_id": "old", "verdict": "passed"}
                if len(probes) == 1
                else {"run_id": self.run_id, "verdict": "failed"}
            )
            destination.write_text(json.dumps(receipt))
            return True

        result = self.run_ios_plan([handoff_step("drop")], pull)
        self.assertEqual(result["verdict"], "failed")
        self.assertEqual(len(probes), 2)
        self.assertLessEqual(probes[1] - probes[0], 1.0)
        self.assertEqual(self.actions, [])
        self.push.assert_called_once()

    def test_ios_failed_ack_stops_without_replaying_the_action(self):
        def pull(device, bundle, source, destination, **_):
            self.assertEqual(source, ios_ipc.HANDOFF_DIR)
            (destination / "001-drop.req").write_text(
                json.dumps({"run_id": self.run_id})
            )
            return True

        with (
            patch.object(
                ios_ipc, "_ack_handoff", side_effect=OSError("lost ACK")
            ) as ack,
            self.assertRaisesRegex(OSError, "lost ACK"),
        ):
            self.run_ios_plan([handoff_step("drop"), handoff_step("resume")], pull)
        ack.assert_called_once()
        self.assertEqual(self.actions, ["drop"])

    def test_ios_compound_background_does_not_predict_acks_from_steps(self):
        def pull(device, bundle, source, destination, **_):
            if source == ios_ipc.HANDOFF_DIR:
                return False
            destination.write_text(
                json.dumps({"run_id": self.run_id, "verdict": "plan-error"})
            )
            return True

        steps = [
            {"op": "background", "for": 15},
            handoff_step("publish"),
            {"op": "activate"},
        ]
        self.assertEqual(self.run_ios_plan(steps, pull)["verdict"], "plan-error")
        self.assertEqual(self.now, 100)

    def test_ios_handoff_finishing_at_deadline_sends_no_ack_or_receipt_poll(self):
        def pull(device, bundle, source, destination, **_):
            self.assertEqual(source, ios_ipc.HANDOFF_DIR)
            (destination / "001-withdraw.req").write_text("ready")
            return True

        def handoff(action):
            self.assertEqual(action, "withdraw")
            self.peer.update_advertising("RF-Test-A", connectable=False)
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

    def test_parse_background_payload_rejects_bool_and_non_finite_seconds(self):
        from tools.platform.handoff_bridge import parse_background_payload

        for bad in (
            '{"seconds": true}',
            '{"seconds": false}',
            '{"seconds": 1e400}',
            '{"seconds": -5}',
            '{"seconds": "bad"}',
            '{"after_dwell": "publish"}',
            "{not-json",
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                parse_background_payload(bad)
        self.assertEqual(parse_background_payload("ready\n").seconds, 3.0)
        self.assertEqual(parse_background_payload('{"seconds": 7.5}').seconds, 7.5)

    def test_android_sequenced_ipc_keeps_stderr_isolated_and_rejects_unexpected_req(
        self,
    ):
        plan = build_harness_plan(
            "offline",
            [handoff_step("drop")],
            run_id=self.run_id,
            sequenced_handoffs=True,
        )
        merge_flags: list[bool] = []
        poll_count = 0

        def shell(serial, app_id, command, *, merge_stderr=True, **_):
            nonlocal poll_count
            if command.startswith(("ls ", "cat ")):
                merge_flags.append(merge_stderr)
            if command.startswith("ls "):
                poll_count += 1
                if poll_count == 1:
                    return f"001-drop.req {android_ipc._RECEIPT_SENTINEL}"
                return f"002-resume.req {android_ipc._RECEIPT_SENTINEL}"
            if command.startswith("cat 'handoff/"):
                return json.dumps({"run_id": self.run_id})
            if command.startswith("cat "):
                return json.dumps({"run_id": self.run_id, "verdict": "passed"})
            return ""

        actions: list[str] = []
        with (
            patch.object(android_ipc, "_can_run_as", return_value=True),
            patch.object(android_ipc, "_adb", return_value=""),
            patch.object(android_ipc, "_app_shell", side_effect=shell),
            self.assertRaisesRegex(
                RuntimeError, "unexpected sequenced Android handoff: 002-resume.req"
            ),
        ):
            android_ipc.run_harness_plan(
                serial="test-phone",
                plan=plan,
                timeout=5,
                on_handoff=actions.append,
                launch=False,
            )
        self.assertEqual(actions, ["drop"])
        self.assertTrue(merge_flags)
        self.assertEqual(set(merge_flags), {False})
