"""Desktop fault attempts bind host, attested process and retained peer receipt."""

from __future__ import annotations

import json
import tempfile
import unittest
from builtins import BaseExceptionGroup
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from nrfix import profile

from tools.desktop import faults, native_subscription


class DesktopFaultTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())) / "attempt"
        self.frozen = profile.multifunction_profile("a")
        self.session = SimpleNamespace(
            session_id="fresh",
            contract_sha256="a" * 64,
            profile_sha256="b" * 64,
            request_path=self.root / "request.json",
            profile_plan=self.frozen,
        )
        self.fixture = Mock()
        self.peer = SimpleNamespace(
            pid=77, pgid=77, process=SimpleNamespace(returncode=0)
        )
        self.fixture.owned = (self.peer,)
        self.status = {
            "schema_version": 2,
            "requested_att_error_code": 14,
            "session_id": "fresh",
            "fixture_pid": self.peer.pid,
            "fixture_pgid": self.peer.pgid,
            "contract_sha256": self.session.contract_sha256,
            "profile_sha256": self.session.profile_sha256,
            "decision": "reject",
            "coordination_mode": faults.desktop_fault.MODE,
            "requested_hex": "78",
        }
        self.enterContext(patch.object(faults.desktop_session, "resolve_inputs"))
        self.mint = self.enterContext(
            patch.object(faults.desktop_session, "mint", return_value=self.session)
        )
        self.enterContext(patch.object(faults.multi_fixture, "load_devices"))
        self.enterContext(
            patch.object(
                faults.multi_fixture,
                "MultiFixtureController",
                return_value=self.fixture,
            )
        )
        self.proof = self.enterContext(
            patch.object(faults.fixture_session, "verify_receipt")
        )
        self.verify = self.enterContext(
            patch.object(
                faults.desktop_fault, "verify_receipt", return_value=self.status
            )
        )
        self.process = Mock(returncode=0)
        self.process.communicate.return_value = (b"scene complete", None)
        self.start = self.enterContext(
            patch.object(faults.host_command, "start", return_value=self.process)
        )

    def browser(self, *, receipt_run_id: str | None = None) -> None:
        def write_receipt(*args, **kwargs):
            plan = json.loads((self.root / "plan.json").read_bytes())
            result = {
                "plan": plan,
                "receipt": {
                    "scene": plan["scene"],
                    "run_id": receipt_run_id
                    or self.start.call_args.kwargs["env"]["BLENG_DESKTOP_SCENE_RUN_ID"],
                    "observations": {"failure": "test refusal [att 14]"},
                },
            }
            (self.root / "receipt.json").write_text(
                json.dumps(result), encoding="utf-8"
            )
            return b"passed", None

        self.process.communicate.side_effect = write_receipt
        faults.run_case(
            self.root, faults.desktop_fault.MODE, Path("daemon"), browser=True
        )

    def test_rejection_needs_the_exact_error_code_on_both_sides(self) -> None:
        for failure in ("no error", "att 140", "att 3", "att 14 and att 3"):
            with (
                self.subTest(failure=failure),
                self.assertRaisesRegex(RuntimeError, "Central ATT"),
            ):
                faults._require_rejection_code(
                    {"receipt": {"observations": {"failure": failure}}},
                    self.status,
                    browser=True,
                    expected=14,
                )
        self.status["requested_att_error_code"] = 3
        with self.assertRaisesRegex(RuntimeError, "RESOLVE"):
            self.browser()
        self.fixture.stop.assert_called_once_with()

    def test_explicit_rejection_binds_window_plan_control_and_observation(self) -> None:
        self.status["requested_att_error_code"] = 3
        with patch.object(
            faults,
            "_run_host",
            return_value={"observations": {"failure": "write [att 3]"}},
        ):
            faults.run_case(
                self.root,
                faults.desktop_fault.MODE,
                Path("window"),
                browser=False,
                write_error=3,
            )
        plan = json.loads((self.root / "plan.json").read_bytes())
        self.assertEqual(
            [
                step["contains"]
                for step in plan["steps"]
                if step.get("id") == "log-line"
            ],
            ["att 3", "att 3"],
        )
        control = faults.desktop_fault.load_control(self.root / "coordination/dk_a")
        self.assertEqual(control.att_error_code, 3)

    def test_receipt_from_a_different_browser_run_is_rejected(self) -> None:
        with self.assertRaisesRegex(RuntimeError, "different fault scene"):
            self.browser(receipt_run_id="another-run")
        self.verify.assert_not_called()

    def test_refusal_requires_the_attested_child_and_inputs(self) -> None:
        for field in (
            "fixture_pid",
            "fixture_pgid",
            "contract_sha256",
            "profile_sha256",
        ):
            with self.subTest(field=field), patch.dict(self.status, {field: "other"}):
                self.root = self.root.parent / field
                with self.assertRaisesRegex(RuntimeError, "active scene"):
                    self.browser()

    def test_receipts_share_one_fresh_attempt(self) -> None:
        self.browser()
        self.assertEqual(self.proof.call_count, 2)
        self.proof.assert_called_with(self.session, fixture_identity=(77, 77))
        self.fixture.stop.assert_called_once_with()
        self.verify.assert_called_once_with(self.root / "coordination/dk_a")
        self.assertEqual(self.mint.call_args.kwargs["advertising_policy"], "persistent")
        self.assertEqual(
            self.start.call_args.kwargs["env"]["BLENG_RADIO_COORDINATION"],
            str(self.root / "coordination/dk_a"),
        )
        with self.assertRaises(FileExistsError):
            self.browser()
        self.fixture.start.assert_called_once()

    def test_valid_firmware_refusal_from_another_attempt_is_rejected(self) -> None:
        self.status["session_id"] = "stale"
        with self.assertRaisesRegex(RuntimeError, "active scene"):
            self.browser()
        self.fixture.stop.assert_called_once_with()

    def test_browser_must_run_the_frozen_plan(self) -> None:
        def wrong_plan(*args, **kwargs):
            (self.root / "receipt.json").write_text('{"plan": {}}', encoding="utf-8")
            return b"passed", None

        self.process.communicate.side_effect = wrong_plan
        with self.assertRaisesRegex(RuntimeError, "different fault scene"):
            faults.run_case(
                self.root, faults.desktop_fault.MODE, Path("daemon"), browser=True
            )
        self.verify.assert_not_called()
        self.fixture.stop.assert_called_once_with()

    def test_failed_attestation_and_failed_release_preserve_both_errors(self) -> None:
        primary = KeyboardInterrupt("attestation interrupted")
        cleanup = OSError("failed to stop")
        self.proof.side_effect = primary
        self.fixture.stop.side_effect = cleanup
        with self.assertRaises(BaseExceptionGroup) as error:
            self.browser()
        self.assertEqual(error.exception.exceptions, (primary, cleanup))
        self.start.assert_not_called()
        self.fixture.stop.assert_called_once_with()

    def test_host_success_does_not_hide_a_failed_fixture_exit(self) -> None:
        self.peer.process.returncode = 1
        self.peer.log_path = self.root / "dk_a.log"
        with self.assertRaisesRegex(RuntimeError, "fixture exit failed"):
            self.browser()

    def test_window_cannot_reuse_an_empty_or_unrelated_receipt(self) -> None:
        def empty_receipt(*args, **kwargs):
            (self.root / "receipt.json").write_text("{}", encoding="utf-8")
            return b"passed", None

        self.process.communicate.side_effect = empty_receipt
        with self.assertRaisesRegex(RuntimeError, "Dashboard receipt"):
            faults.run_case(
                self.root, "desktop-ccc-disable-reject", Path("window"), browser=False
            )
        self.fixture.stop.assert_called_once_with()

    def window(
        self,
        mode="passive-disconnect",
        *,
        values=None,
        raw=None,
        markers=None,
        resume_ack=True,
        pending_io=0,
    ):
        root = self.root / str(self.mint.call_count)
        directory = root / "coordination/dk_a"
        read = self.frozen.characteristic_for_role("read-only").uuid
        updates = self.frozen.characteristic_for_role("updates").uuid
        indications = self.frozen.characteristic_for_role("indications").uuid
        observations = {
            "first_link": "connection 12",
            "notification": f"char {updates} read notify indicate efReadUnsubscribedescriptor 2901 of {updates}",
            "lost": "12:45 PM link ended (unrequested): 12 — link lost",
            "second_link": "connection 17",
            "before_read": f"char {read} read Read",
            "recovered_value": f'char {read} read "READ_1" (52 45 41 44 5f 31)Read',
            "readback_link": "connection 17",
            "disconnected": "12:46 PM disconnected: 17",
            "ends": "2",
            "indication": f"char {indications} read indicate efReadUnsubscribe",
        }
        observations.update(values or {})

        def complete(*args, **kwargs):
            plan = json.loads((root / "plan.json").read_bytes())
            directory.mkdir(parents=True)
            files = {"value-applied": b"ready\n"}
            if mode == "passive-disconnect":
                files.update(
                    {"fault-triggered": b"ready\n", "recovery-ready": b"ready\n"}
                )
            else:
                files["post-disable-triggered"] = b"ready\n"
            seen = {}
            records = []
            for i, step in enumerate(plan["steps"]):
                record = {"index": i, "step": step, "op": step["op"], "ok": True}
                if step["op"] == "read":
                    key = step["as"]
                    seen[key] = observations[key]
                    record["observed"] = {"texts": (raw or {}).get(key, [seen[key]])}
                if step["op"] == "handoff":
                    record["observed"] = {
                        "action": step["action"],
                        "acknowledged": step["action"] == "resume" and resume_ack,
                    }
                    files[step["action"]] = json.dumps(
                        {"run_id": plan["run_id"]}
                    ).encode()
                records.append(record)
            files.update(markers or {})
            for name, data in files.items():
                if data is not None:
                    (directory / name).write_bytes(data)
            receipt = {
                "driver": "tauri",
                "mode": "dashboard",
                "run_id": plan["run_id"],
                "scene": plan["scene"],
                "verdict": "passed",
                "steps": records,
                "observations": seen,
                "resources": {
                    "callbacks": 0,
                    "connections": 0,
                    "pending_io": pending_io,
                    "peripherals": 0,
                },
            }
            (root / "receipt.json").write_text(json.dumps(receipt), encoding="utf-8")
            return b"passed", None

        self.process.communicate.side_effect = complete
        faults.run_case(root, mode, Path("window"), browser=False)
        return json.loads((root / "plan.json").read_bytes())

    def test_recovery_gates_the_fault_then_rediscovers_and_reads_on_the_new_link(
        self,
    ) -> None:
        plan = self.window()
        self.assertEqual(plan["scene"], "radio-recovery")
        self.assertEqual(plan["run_id"], self.session.session_id)
        self.assertIs(plan["sequenced_handoffs"], False)
        self.assertEqual(self.mint.call_args.kwargs["advertising_policy"], "one-shot")
        self.fixture.start.assert_called_once_with(
            fixture_requests={"dk_a": self.session.request_path},
            coordination_root=self.root / "0/coordination",
            coordination_mode="passive-disconnect",
        )
        self.assertEqual(
            self.start.call_args.kwargs["env"]["BLENG_SCENE_COORDINATION"],
            str(self.root / "0/coordination/dk_a"),
        )
        self.assertEqual(self.proof.call_count, 2)
        self.verify.assert_not_called()
        self.fixture.stop.assert_called_once_with()
        events = [
            s.get("action") or s.get("as") or s.get("text") or s.get("contains")
            for s in plan["steps"]
        ]
        updates = self.frozen.characteristic_for_role("updates").uuid
        expected = [
            "first_link",
            "Discover GATT",
            "subscription-enabled",
            ": ef",
            f"{updates} read notify indicate ef",
            "notification",
            "connected",
            "lost",
            "resume",
            "scanning (session ",
            "second_link",
            "Discover GATT",
            "before_read",
            "Read",
            "recovered_value",
            "readback_link",
        ]
        self.assertEqual([event for event in events if event in expected], expected)

    def test_recovery_requires_the_host_to_wait_for_advertising_readback(self) -> None:
        with self.assertRaisesRegex(RuntimeError, "acknowledgement"):
            self.window(resume_ack=False)
        self.fixture.stop.assert_called_once_with()

    def test_recovery_rejects_wrong_links_and_wrong_or_cached_readback(self) -> None:
        read = self.frozen.characteristic_for_role("read-only").uuid
        cached = f'char {read} read "READ_1" (52 45 41 44 5f 31)Read'
        for label, value in (
            ("lost", "link ended (unrequested): 123"),
            ("second_link", "connection 19"),
            ("readback_link", "connection 18"),
            ("disconnected", "disconnected: 12"),
            ("ends", "3"),
            ("before_read", cached),
            ("recovered_value", cached.replace("5f 31", "5f 32")),
            ("notification", "char fff20000 read notify indicate ef 00"),
        ):
            with self.subTest(label=label), self.assertRaises(RuntimeError):
                self.window(values={label: value})

    def test_reusing_the_first_id_fails_even_if_the_read_and_disconnect_agree(
        self,
    ) -> None:
        for second in ("12", "012"):
            with (
                self.subTest(second=second),
                self.assertRaisesRegex(RuntimeError, "new link"),
            ):
                self.window(
                    values={
                        "second_link": f"connection {second}",
                        "readback_link": f"connection {second}",
                        "disconnected": f"disconnected: {second}",
                    }
                )

    def test_recovery_requires_unique_raw_rows_even_with_a_valid_summary(self) -> None:
        read = self.frozen.characteristic_for_role("read-only").uuid
        row = f'char {read} read "READ_1" (52 45 41 44 5f 31)Read'
        for label, rows in (
            ("before_read", [row]),
            ("recovered_value", [row, row]),
            ("recovered_value", []),
            ("readback_link", ["connection 12"]),
            ("lost", ["link ended (unrequested): 17"]),
        ):
            with (
                self.subTest(label=label, rows=rows),
                self.assertRaisesRegex(RuntimeError, label),
            ):
                self.window(raw={label: rows})

    def test_indication_waits_for_peer_to_observe_disable(self) -> None:
        marker = self.root / "0/coordination/dk_a/post-disable-triggered"
        with patch.object(faults, "time") as clock:
            clock.monotonic.side_effect = [0, 0.1, 6]
            clock.sleep.side_effect = lambda _: marker.write_bytes(b"ready\n")
            plan = self.window("indication", markers={marker.name: None})
        self.assertEqual(plan["scene"], "radio-indication")
        self.assertEqual(self.mint.call_args.kwargs["advertising_policy"], "one-shot")
        clock.sleep.assert_called_once()
        self.fixture.stop.assert_called_once_with()

    def test_notification_plan_uses_the_updates_characteristic(self) -> None:
        plan = json.loads(
            (faults.PROJECT_ROOT / "tests/scenes/radio-notification.json").read_bytes()
        )
        faults._validate_subscription(
            plan, self.frozen, recovery=False, value_role="updates"
        )
        self.assertEqual(plan["scene"], "radio-notification")

    def test_native_subscription_modes_keep_role_and_delivery_aligned(self) -> None:
        self.assertEqual(
            native_subscription._mode_values("notification"),
            ("radio-notification", "updates", "notify", "notification"),
        )
        self.assertEqual(
            native_subscription._mode_values("indication"),
            ("radio-indication", "indications", "indicate", "indication"),
        )
        with self.assertRaisesRegex(ValueError, "unsupported"):
            native_subscription._mode_values("unknown")

    def test_indication_value_must_belong_only_to_the_indicate_characteristic(
        self,
    ) -> None:
        updates = self.frozen.characteristic_for_role("updates").uuid
        indications = self.frozen.characteristic_for_role("indications").uuid
        other = f"char {updates} read notify indicate efReadUnsubscribe"
        target = f"char {indications} read indicate efReadUnsubscribe"
        for value, rows in (
            (other, [other]),
            (target, [other]),
            (target, [target, other]),
            (target, [target, target]),
            (target.replace("ef", "ef 01"), [target.replace("ef", "ef 01")]),
        ):
            with (
                self.subTest(rows=rows),
                self.assertRaisesRegex(RuntimeError, "indication"),
            ):
                self.window(
                    "indication", values={"indication": value}, raw={"indication": rows}
                )

    def test_both_sides_of_each_handoff_are_required(self) -> None:
        stale = b'{"run_id":"old"}'
        for mode, name, data in (
            ("passive-disconnect", "connected", stale),
            ("passive-disconnect", "resume", stale),
            ("passive-disconnect", "resume", None),
            ("passive-disconnect", "subscription-enabled", b"ready\n"),
            ("passive-disconnect", "fault-triggered", b"ready"),
            ("passive-disconnect", "recovery-ready", None),
            ("indication", "subscription-enabled", stale),
            ("indication", "subscription-disabled", stale),
            ("indication", "value-applied", b"failed\n"),
            ("indication", "post-disable-triggered", None),
        ):
            with self.subTest(name=name), patch.object(faults, "time") as clock:
                clock.monotonic.side_effect = [0, 6]
                with self.assertRaisesRegex(RuntimeError, name):
                    self.window(mode, markers={name: data})
                self.assertEqual(
                    self.fixture.start.call_count, self.fixture.stop.call_count
                )

    def test_failed_receipt_and_bad_fixture_exit_are_both_reported(self) -> None:
        self.peer.process.returncode = 1
        self.peer.log_path = self.root / "dk_a.log"
        with self.assertRaises(BaseExceptionGroup) as error:
            self.window(pending_io=1)
        primary, cleanup = error.exception.exceptions
        self.assertIn("resources", str(primary))
        self.assertIn("fixture exit failed", str(cleanup))
        self.fixture.stop.assert_called_once_with()

    def test_wrong_frozen_profile_never_starts_the_board(self) -> None:
        for change in ({"local_name": "other"}, {"notification_value": b"\xff"}):
            self.session.profile_plan = replace(self.frozen, **change)
            with (
                self.subTest(change=change),
                self.assertRaisesRegex(ValueError, "selectors"),
            ):
                self.window()
        self.fixture.start.assert_not_called()

    def test_window_only_modes_and_default_rejection_suite(self) -> None:
        with (
            patch.object(faults, "PROJECT_ROOT", self.root),
            patch.object(faults, "run_case") as run,
        ):
            for option in ("--window", "--daemon"):
                with patch("sys.argv", ["faults", option, __file__]):
                    faults.main()
                self.assertEqual(
                    [call.args[1] for call in run.call_args_list],
                    [faults.desktop_fault.MODE, *faults.desktop_ccc_fault.CASES],
                )
                run.reset_mock()
            with patch(
                "sys.argv", ["faults", "--window", __file__, "--mode", "indication"]
            ):
                faults.main()
            self.assertEqual(run.call_args.args[1], "indication")
            run.assert_called_once()
            with (
                patch(
                    "sys.argv",
                    ["faults", "--daemon", __file__, "--mode", "passive-disconnect"],
                ),
                patch("sys.stderr"),
                self.assertRaises(SystemExit),
            ):
                faults.main()
            run.assert_called_once()
