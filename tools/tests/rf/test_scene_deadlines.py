"""Scene handoffs over the offline firmware emulator and the pinned NRFT BTP session."""

from __future__ import annotations

import json
import time
import unittest
from types import SimpleNamespace
from unittest.mock import Mock, patch

from nrfix.btp.commands import VENDOR
from nrfix.btp.fault import (
    RESOLUTION_MAX_MS,
    RETIREMENT_MAX_MS,
    Opcode,
    Phase,
)
from nrfix.btp.gap import GAP_DEVICE_DISCONNECTED
from nrfix.testing import direct_fixture_resources

from tests.peripherals.nrf52840.support.hold_fixture import bind
from tools.io.digest import sha256_file
from tools.rf import android_session, inproc_driver, runner
from tools.rf.evidence import (
    AUTO_CONNECT_SCENE,
    CANCELLATION_SCENE,
    INVENTORY_ADOPT_SCENE,
    RECOVERY_SCENE,
    WRITE_REJECT_SCENE,
)
from tools.tests.support.scene_semantics_harness import (
    DEVICE,
    IO,
    LOCAL_NAME,
    SceneSemanticsMixin,
    _auto_connect_projection,
)


class SceneDeadlineTests(SceneSemanticsMixin, unittest.TestCase):
    def setUp(self) -> None:
        super().setUp()
        board = bind(self.root)
        self.fixture = board.fixture
        self.wire = board.wire
        self.clock = self.wire.clock
        self.enterContext(patch.object(time, "monotonic", self.clock.monotonic))
        self.enterContext(patch.object(time, "sleep", self.clock.sleep))
        self.first = len(self.wire.commands)
        self.options = self._options()
        self.options.update(fixture=self.fixture, deadline=self.clock.now + 30)

    def commands(self) -> list[Opcode]:
        return [Opcode(frame.opcode) for frame in self.wire.commands[self.first :]]

    def delay_reply_past(
        self, opcode: Opcode, deadline: float, *, occurrence: int = 1
    ) -> None:
        # Let the session spend its normal GAP polling budget between replies.
        receive = self.wire.receive

        def delayed(timeout):
            nonlocal occurrence
            frame = receive(timeout)
            if (frame.service, frame.opcode) == (VENDOR, opcode):
                occurrence -= 1
                if occurrence == 0:
                    self.assertLess(self.clock.now, deadline)
                    self.clock.now = deadline + 0.001
            return frame

        self.enterContext(patch.object(self.wire, "receive", delayed))

    def test_second_limits_reply_crosses_scene_deadline_before_arm(self) -> None:
        driver = self._ready(self._driver_for(CANCELLATION_SCENE))
        deadline = self.clock.now + 0.5
        self.delay_reply_past(Opcode.GET_LIMITS, deadline, occurrence=2)
        self.options.update(
            deadline=deadline, require_app_authority=lambda: driver.arm(deadline)
        )
        with self.assertRaises(TimeoutError):
            driver.drive(CANCELLATION_SCENE, self.options)
        self.assertGreater(self.clock.now, deadline)
        self.assertEqual(self.commands(), [Opcode.GET_LIMITS, Opcode.GET_LIMITS])
        self.assertEqual(self.wire.phase, Phase.IDLE)
        record = json.loads((self.output / "record.json").read_bytes())
        self.assertEqual(record["status"], "failed")
        self.assertIn("TimeoutError", record["primary_error"])

    def test_in_process_plan_cannot_extend_the_admitted_deadline(self) -> None:
        driver = self._driver_for(CANCELLATION_SCENE)
        end = self.clock.now + 2
        driver.require_handoff(
            platform="test",
            candidate=None,
            phone=SimpleNamespace(device=DEVICE),
            run_id=self.run_id,
            app_id="test.bundle",
            deadline=end,
        )
        self.clock.sleep(1)

        def run(raw, options, *, timeout, on_handoff):
            self.assertEqual(options["deadline"], end)
            self.assertEqual(options["timeout"], timeout)
            self.assertEqual(timeout, 1)
            options["deadline"] += 30
            self.clock.sleep(1)
            on_handoff("hold-arm")

        with (
            patch.object(driver, "_run_scene_plan", side_effect=run),
            self.assertRaises(TimeoutError),
        ):
            driver.drive(CANCELLATION_SCENE, self.options)
        self.assertEqual(self.commands(), [])

    def test_arm_that_lost_its_reply_cannot_be_submitted_again(self) -> None:
        driver = self._driver_for(CANCELLATION_SCENE)
        arm = self.fixture.arm_hold
        error = TypeError("lost ARM result after dispatch")

        def lose_result(*args, **kwargs):
            arm(*args, **kwargs)
            raise error

        with patch.object(self.fixture, "arm_hold", side_effect=lose_result) as submit:
            with self.assertRaises(TypeError) as caught:
                driver._host_action("hold-arm", self.options)
            self.assertIs(caught.exception, error)
            with self.assertRaises(RuntimeError):
                driver._host_action("hold-arm", self.options)
            submit.assert_called_once()
        self.assertEqual(self.commands().count(Opcode.ARM_READ), 1)

    def test_reject_stops_when_held_proof_arrives_late(self) -> None:
        driver = self._driver_for(WRITE_REJECT_SCENE)
        self.options["deadline"] = self.clock.now + 0.5
        driver._host_action("hold-arm", self.options)
        self.wire.capture_write(self.wire.requested)
        self.delay_reply_past(Opcode.STATUS, self.options["deadline"])
        with self.assertRaises(TimeoutError):
            driver._host_action("hold-reject", self.options)
        self.assertEqual(self.commands()[-1], Opcode.STATUS)
        self.assertNotIn(Opcode.RESOLVE, self.commands())

    def test_resolution_is_final_even_when_the_post_guard_fails(self) -> None:
        driver = self._driver_for(CANCELLATION_SCENE)
        guard = Mock()
        self.options["require_app_authority"] = guard
        driver._host_action("hold-arm", self.options)
        self.wire.capture_read()
        driver._host_action("hold-verify", self.options)
        guard.side_effect = [None, RuntimeError("lease lost after commit")]
        with self.assertRaisesRegex(RuntimeError, "lease lost after commit"):
            driver._host_action("hold-release", self.options)
        guard.side_effect = None
        with self.assertRaises(RuntimeError):
            driver._host_action("hold-release", self.options)
        self.assertEqual(self.commands().count(Opcode.RESOLVE), 1)
        self.assertEqual(self.wire.phase, Phase.RETIRED)
        self.assertEqual(driver._hold.receipt.phase, Phase.RETIRED)

    def test_resolution_cannot_outlive_the_original_scene_or_nrft_limit(self) -> None:
        for seconds in (0.2, 30):
            with self.subTest(seconds=seconds):
                driver = self._driver_for(CANCELLATION_SCENE)
                deadline = self.clock.now + seconds
                self.options["deadline"] = deadline
                driver._host_action("hold-arm", self.options)
                self.wire.capture_read()
                driver._host_action("hold-verify", self.options)
                self.options["deadline"] = self.clock.now + 100
                limit = self.clock.now + (RESOLUTION_MAX_MS + RETIREMENT_MAX_MS) / 1000
                with patch.object(
                    self.fixture, "release_hold", wraps=self.fixture.release_hold
                ) as release:
                    driver._host_action("hold-release", self.options)
                self.assertEqual(
                    release.call_args.kwargs["deadline"], min(deadline, limit)
                )

    def test_slow_peer_lookup_stops_before_gap_disconnect(self) -> None:
        driver = self._driver_for(RECOVERY_SCENE)
        self.options["deadline"] = self.clock.now + 0.0005
        with self.assertRaises(TimeoutError):
            driver._host_action("drop", self.options)
        self.assertEqual(self.wire.drops, [])
        self.assertEqual(self.commands(), [Opcode.GET_LIMITS])

    def test_inventory_settlement_cannot_renew_authority_or_its_budget(self) -> None:
        driver = self._driver_for(INVENTORY_ADOPT_SCENE)
        with (
            patch.object(self.fixture, "settle_no_peer") as settle,
            patch.object(self.fixture, "resume_advertising") as resume,
        ):
            deadline = self.clock.now + 60
            self.options["deadline"] = deadline
            driver._host_action("resume", self.options)
            settle.assert_called_once_with(deadline=self.clock.now + 30)
            resume.assert_called_once_with(expect_adoption=False, deadline=deadline)
            resume.reset_mock()
            deadline = self.clock.now + 1
            self.options["deadline"] = deadline
            settle.side_effect = lambda **_: self.clock.sleep(1)
            with self.assertRaises(TimeoutError):
                driver._host_action("resume", self.options)
            settle.assert_called_with(deadline=deadline)
            resume.assert_not_called()

    def test_phase_timeouts_and_advertising_spend_one_relative_cap(self) -> None:
        driver = self._scripted(AUTO_CONNECT_SCENE, _auto_connect_projection())
        self.options["timeout"] = 3.0
        end = self.clock.now + 3
        timeouts = []

        def phase(*args, timeout):
            timeouts.append(timeout)
            self.clock.sleep(1)
            return {"status": "passed"}

        with (
            patch.object(driver, "_run_phase", side_effect=phase),
            patch.object(self.fixture, "withdraw_advertising") as withdraw,
            patch.object(self.fixture, "resume_advertising") as resume,
            self.assertRaises(TimeoutError),
        ):
            driver.drive(AUTO_CONNECT_SCENE, self.options)
        self.assertEqual(timeouts, [3, 2, 1])
        withdraw.assert_called_once_with(deadline=end)
        resume.assert_called_once_with(expect_adoption=True, deadline=end)
        self.assertEqual(self.options["observations"], [])

    def prepared_scene(self, run_ipc):
        plan = self.fixture.fixture_session
        self.assertIsNotNone(plan)
        self.fixture.require_active_session(plan)
        self.local_close = Mock()
        self.fixture._resources.callback(self.local_close)
        phone = runner.AndroidRadioController(
            "test-phone",
            plan.session_id,
            self.root / "phone.json",
            lock_root=self.root / "locks",
        )
        phone.acquire()
        apk = self.root / "candidate.apk"
        apk.write_bytes(b"offline test artifact")
        deadline = self.clock.now + 10
        candidate = runner.AndroidCandidateOwner(
            apk=apk,
            expected_sha256=sha256_file(apk),
            package="test.bundle",
            activity="test.Main",
            phone=phone,
            serial=phone.device,
            run_id=plan.session_id,
            attempt=self.root / "candidate",
            cwd=self.root,
            deadline=deadline,
            test_only=True,
        )
        candidate._identity = Mock()
        driver = inproc_driver.InProcessAndroidSceneDriver(
            scene=CANCELLATION_SCENE,
            device=phone.device,
            app_id="test.bundle",
            activity="test.Main",
            apk=apk,
            output=self.output,
            cwd=self.root,
            expected_local_name=LOCAL_NAME,
            gatt={"uuid": IO["uuid"]},
        )
        handoff = runner.PreparedScanHandoff()
        drive = driver.drive

        def delayed_drive(scene, options):
            self.assertEqual(options["deadline"], deadline)
            self.clock.sleep(2)
            drive(scene, options)

        with (
            patch.object(
                candidate, "bind_native", return_value=candidate.require_scan_authority
            ),
            patch.object(candidate, "finalize") as finalize,
            patch.object(driver, "drive", side_effect=delayed_drive),
            patch.object(android_session, "_ANDROID_SCAN_STARTS", {}),
            patch.object(
                inproc_driver.android_ipc, "run_harness_plan", side_effect=run_ipc
            ) as ipc,
            patch.object(
                self.fixture, "settle_no_peer", wraps=self.fixture.settle_no_peer
            ) as settle,
            patch.object(
                self.fixture,
                "stop_advertising_and_close",
                return_value=runner.AdvertisingCloseReceipt(
                    plan.session_id, plan.resource_identity, "01" * 16, 0, 0
                ),
            ) as close,
        ):
            result = runner.run_prepared_scene(
                scene_driver=driver,
                candidate=candidate,
                phone=phone,
                fixture=self.fixture,
                plan=plan,
                app_id="test.bundle",
                output=self.root / "scan",
                deadline=deadline,
                cleanup_seconds=20,
                scene=CANCELLATION_SCENE,
                handoff=handoff,
            )
        self.assertTrue(handoff.admitted)
        ipc.assert_called_once()
        self.assertAlmostEqual(ipc.call_args.kwargs["timeout"], 8)
        self.assertGreater(handoff.cleanup_deadline, deadline)
        settle.assert_called_once_with(deadline=handoff.cleanup_deadline)
        finalize.assert_called_once()
        self.assertEqual(
            finalize.call_args.kwargs["deadline"], handoff.cleanup_deadline
        )
        return json.loads(result.read_bytes()), close

    def test_expired_scene_preserves_platform_error_and_fresh_passive_cleanup(
        self,
    ) -> None:
        def fail(**_):
            self.wire.gap(GAP_DEVICE_DISCONNECTED)
            self.clock.sleep(9)
            raise OSError("in-process IPC lost")

        result, close = self.prepared_scene(fail)
        self.assertIn("in-process IPC lost", result["primary_error"])
        self.assertEqual(result["scenario_status"], "failed")
        self.assertEqual(result["cleanup_errors"], [])
        self.assertEqual(result["phone_cleanup_errors"], [])
        close.assert_called_once()
        self.assertTrue(result["fixture_close"]["resources_closed"])

    def test_changed_snapshot_at_handoff_blocks_arm_before_wire_io(self) -> None:
        def tamper(*, on_handoff, **_):
            self.fixture.fixture_session.receipt_path.write_bytes(b"{}")
            self.wire.gap(GAP_DEVICE_DISCONNECTED)
            on_handoff("hold-arm")

        result, close = self.prepared_scene(tamper)
        self.assertIn("fixture evidence changed", result["primary_error"])
        self.assertNotIn(Opcode.ARM_READ, self.commands())
        self.assertIn("fixture.evidence", str(result["cleanup_errors"]))
        close.assert_called_once()

    def test_snapshot_changed_during_arm_fails_the_post_guard(self) -> None:
        arm = self.fixture.arm_hold

        def change_snapshot(*args, **kwargs):
            ticket = arm(*args, **kwargs)
            replacement = self.root / "changed-request.json"
            replacement.write_bytes(b"{}")
            replacement.replace(self.fixture.fixture_session.request_path)
            self.wire.gap(GAP_DEVICE_DISCONNECTED)
            return ticket

        def handoff(*, on_handoff, **_):
            on_handoff("hold-arm")
            self.fail("ARM must not be acknowledged after the snapshot changed")

        with patch.object(self.fixture, "arm_hold", side_effect=change_snapshot):
            result, _ = self.prepared_scene(handoff)
        self.assertIn("fixture evidence changed", result["primary_error"])
        self.assertEqual(self.commands().count(Opcode.ARM_READ), 1)
        self.assertNotIn(Opcode.RESOLVE, self.commands())

    def test_wire_timeout_keeps_primary_and_settlement_failure_without_retry(
        self,
    ) -> None:
        def late_handoff(*, on_handoff, timeout, **_):
            self.local_close.side_effect = OSError("local release failed")
            deadline = self.clock.now + timeout
            self.clock.sleep(timeout - 0.5)
            self.delay_reply_past(Opcode.GET_LIMITS, deadline, occurrence=2)
            on_handoff("hold-arm")

        result, close = self.prepared_scene(late_handoff)
        self.assertIn("BTP request timed out", result["primary_error"])
        self.assertTrue(direct_fixture_resources.emulator_session(self.fixture).closed)
        self.assertIn(
            "fixture.close: RuntimeError: direct fixture session is not active",
            result["cleanup_errors"][0],
        )
        self.assertIn("local release failed", result["cleanup_errors"][1])
        self.assertEqual(result["phone_journal"]["status"], "quarantined")
        self.assertEqual(self.commands(), [Opcode.GET_LIMITS, Opcode.GET_LIMITS])
        close.assert_not_called()
        self.local_close.assert_called_once()
