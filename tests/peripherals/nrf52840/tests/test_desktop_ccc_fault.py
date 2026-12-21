"""Desktop CCC-refusal executor: control validation, the marker gate, and the receipt.

The peer in this lane is driven by the fixture process because the Central is a separate
process, so the executor is the thing that has to be right. These tests drive it against the
emulator: the same objects the production fixture reads, no serial port, no RF.
"""

from __future__ import annotations

import json
import signal
import tempfile
import threading
import time
import unittest
from dataclasses import replace
from pathlib import Path
from typing import Any
from unittest.mock import patch

from nrfix.btp import fault

from tools.io.document import write_document

from .. import desktop_ccc_fault, direct_fixture
from ..support.hold_fixture import VALUE_HANDLE, bind

ENABLE = "desktop-ccc-enable-reject"
DISABLE = "desktop-ccc-disable-reject"
# The emulator's role handle is one characteristic; the module's role names the same node.
ROLE = desktop_ccc_fault.ROLE
HANDLES = {ROLE: VALUE_HANDLE}


class ControlDocumentTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.directory = Path(self._temporary.name).resolve()

    def document(self, **overrides: Any) -> dict[str, Any]:
        document: dict[str, Any] = {
            "schema_version": 1,
            "mode": ENABLE,
            "scenario": "ccc-enable-reject",
            "role": ROLE,
            "request_hex": "0100",
        }
        document.update(overrides)
        return document

    def publish(self, document: dict[str, Any]) -> None:
        path = self.directory / desktop_ccc_fault.CONTROL_NAME
        path.write_text(json.dumps(document), encoding="utf-8")

    def test_round_trip(self) -> None:
        desktop_ccc_fault.write_control(self.directory, DISABLE)
        control = desktop_ccc_fault.load_control(self.directory)
        self.assertEqual(control.mode, DISABLE)
        self.assertEqual(control.request, b"\x00\x00")
        self.assertEqual(control.before, b"\x01\x00")
        self.assertEqual(control.marker, "subscription-enabled")

    def test_malformed_controls_are_refused(self) -> None:
        cases = [
            self.document(schema_version=2),
            self.document(schema_version=True),
            self.document(mode=[]),
            self.document(mode="desktop-ccc-other"),
            self.document(scenario="ccc-disable-reject"),
            self.document(role="read-write"),
            self.document(request_hex="0000"),
            self.document(request_hex="0101"),
            self.document(att_error_code=0x03),
            {**self.document(), "extra": 1},
        ]
        for document in cases:
            with self.subTest(document=document):
                self.publish(document)
                with self.assertRaises(ValueError):
                    desktop_ccc_fault.load_control(self.directory)

    def test_duplicate_control_mode_is_refused(self) -> None:
        path = self.directory / desktop_ccc_fault.CONTROL_NAME
        path.write_text(
            '{"mode":"desktop-ccc-disable-reject",' + json.dumps(self.document())[1:],
            encoding="utf-8",
        )
        with self.assertRaisesRegex(ValueError, "duplicate JSON key"):
            desktop_ccc_fault.load_control(self.directory)

    def test_swapped_control_is_refused_before_open_and_again_at_dispatch(self) -> None:
        for requested, actual in ((ENABLE, DISABLE), (DISABLE, ENABLE)):
            with (
                self.subTest(mode=requested),
                patch.object(direct_fixture, "DirectFixture") as fixture,
            ):
                desktop_ccc_fault.write_control(self.directory, actual)
                with self.assertRaisesRegex(ValueError, "mode mismatch"):
                    direct_fixture.serve(
                        "test-port",
                        self.directory / "profile.json",
                        self.directory,
                        requested,
                    )
                fixture.assert_not_called()
                with self.assertRaisesRegex(ValueError, "mode mismatch"):
                    desktop_ccc_fault.run(
                        fixture.return_value, self.directory, HANDLES, mode=requested
                    )
                fixture.return_value.arm_ccc_hold.assert_not_called()
                self.assertFalse(
                    (self.directory / desktop_ccc_fault.RECEIPT_NAME).exists()
                )

    def test_a_missing_control_document_is_refused(self) -> None:
        with self.assertRaisesRegex(
            ValueError, "desktop CCC fault requires the control"
        ):
            desktop_ccc_fault.load_control(self.directory)

    def test_malformed_json_is_reported_as_a_ccc_control_error(self) -> None:
        (self.directory / desktop_ccc_fault.CONTROL_NAME).write_bytes(b"{")
        with self.assertRaisesRegex(
            ValueError, "malformed desktop CCC control document"
        ):
            desktop_ccc_fault.load_control(self.directory)


class ExecuteTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.root = Path(self._temporary.name).resolve()
        self.directory = self.root / "coordination"
        self.directory.mkdir()
        fixture_root = self.root / "fixture"
        fixture_root.mkdir()
        self.case = bind(
            fixture_root, role=ROLE, fixture_type=direct_fixture.DirectFixture
        )

    def execute(self, mode: str) -> dict[str, Any]:
        case = self.case
        desktop_ccc_fault.write_control(self.directory, mode)
        declared = desktop_ccc_fault.load_control(self.directory)
        # The emulator models the peer's own CCC state; the disable case runs after a real
        # subscribe, so the peer is already `01 00` when the fixture arms.
        case.wire.ccc_value = declared.before
        # The disable case must see the App's subscribe before it may arm.
        if declared.marker:
            (self.directory / declared.marker).write_text("ready\n", encoding="ascii")
        result: dict[str, Any] = {}
        errors: list[BaseException] = []

        def run() -> None:
            try:
                result.update(
                    desktop_ccc_fault.run(
                        case.fixture, self.directory, HANDLES, mode=mode
                    )
                )
            except BaseException as error:  # noqa: BLE001 - surfaced by the assertions
                errors.append(error)

        thread = threading.Thread(target=run)
        thread.start()
        self.addCleanup(thread.join, 5)
        deadline = time.monotonic() + 5
        while case.wire.phase is not fault.Phase.ARMED:
            if time.monotonic() >= deadline:
                self.fail("the executor never armed the declared CCC write")
            time.sleep(0.01)
        case.wire.capture_write(declared.request)
        thread.join(5)
        self.assertFalse(thread.is_alive())
        if errors:
            raise errors[0]
        (payload,) = (
            frame.payload
            for frame in case.wire.commands
            if frame.opcode == fault.Opcode.RESOLVE
        )
        self.assertEqual(result["resolve_request_hex"], payload.hex())
        self.assertEqual(len(payload), 57)
        ticket, decision, code = fault.decode_resolve_command(payload)
        self.assertIs(ticket.operation, fault.Operation.CCC_WRITE)
        self.assertIs(decision, fault.Decision.REJECT)
        self.assertEqual(code, fault.REJECT_ATT_RESULT)
        self.assertEqual(result["requested_att_error_code"], code)
        self.assertEqual(desktop_ccc_fault.verify_receipt(self.directory), result)
        return result

    def test_an_enable_is_refused_with_the_declared_pre_state(self) -> None:
        result = self.execute(ENABLE)
        self.assertEqual(result["status"], "rejected")
        self.assertTrue(result["refused"])
        self.assertFalse(result["committed"])
        self.assertEqual(result["before_hex"], "0000")
        self.assertEqual(result["after_hex"], "0000")
        self.assertEqual(result["observed_hex"], "0100")
        self.assertEqual(result["target_handle"], result["ticket"]["handle"])
        self.assertNotEqual(result["target_handle"], HANDLES[ROLE])

    def test_a_disable_is_refused_and_the_ccc_stays_enabled(self) -> None:
        result = self.execute(DISABLE)
        self.assertEqual(result["status"], "rejected")
        self.assertEqual(result["before_hex"], "0100")
        self.assertEqual(result["after_hex"], "0100")
        self.assertEqual(result["observed_hex"], "0000")

    def test_the_published_receipt_verifies(self) -> None:
        self.execute(DISABLE)
        receipt = desktop_ccc_fault.verify_receipt(self.directory)
        self.assertEqual(receipt["status"], "rejected")
        self.assertEqual(receipt["requested_hex"], "0000")

    def test_legacy_default_is_supported_but_new_receipts_require_resolve(self) -> None:
        receipt = self.execute(ENABLE)
        path = self.directory / desktop_ccc_fault.RECEIPT_NAME
        del receipt["resolve_request_hex"]
        write_document(path, receipt)
        with self.assertRaises(ValueError):
            desktop_ccc_fault.verify_receipt(self.directory)
        receipt["schema_version"] = 1
        del receipt["control_sha256"]
        del receipt["requested_att_error_code"]
        write_document(path, receipt)
        self.assertEqual(desktop_ccc_fault.verify_receipt(self.directory), receipt)
        write_document(path, {**receipt, "requested_att_error_code": 3})
        with self.assertRaises(ValueError):
            desktop_ccc_fault.verify_receipt(self.directory)

    def test_even_a_consistent_characteristic_write_cannot_prove_a_ccc_write(
        self,
    ) -> None:
        receipt = self.execute(DISABLE)
        status = fault.status_from_document(receipt["firmware"])
        ticket = replace(status.ticket, operation=fault.Operation.RESPONSE_WRITE)
        receipt.update(
            ticket=fault.ticket_document(ticket),
            firmware=fault.status_document(replace(status, ticket=ticket)),
            resolve_request_hex=fault.encode_ticket_command(
                fault.Opcode.RESOLVE, ticket, fault.Decision.REJECT
            ).hex(),
        )
        write_document(self.directory / desktop_ccc_fault.RECEIPT_NAME, receipt)
        with self.assertRaisesRegex(ValueError, "operation mismatch"):
            desktop_ccc_fault.verify_receipt(self.directory)

    def test_failed_disable_keeps_even_a_late_rejection_as_diagnostics(self) -> None:
        failure = RuntimeError("held ccc_write retired without a rejection flags=0x299")
        release = self.case.fixture.release_hold
        wire = self.case.wire

        def fail_after_reject(*args: Any, **kwargs: Any) -> None:
            # A subsequent STATUS can already prove rejection when the resolver failed.
            release(*args, **kwargs)
            wire.commands.clear()
            raise failure

        with (
            patch.object(
                self.case.fixture, "release_hold", side_effect=fail_after_reject
            ),
            self.assertRaises(RuntimeError) as raised,
        ):
            self.execute(DISABLE)
        self.assertIs(raised.exception, failure)
        self.assertEqual(
            [frame.opcode for frame in wire.commands], [fault.Opcode.STATUS]
        )
        path = self.directory / desktop_ccc_fault.RECEIPT_NAME
        receipt = json.loads(path.read_text(encoding="utf-8"))
        self.assertEqual(receipt["status"], "failed")
        self.assertEqual(receipt["error"], str(failure))
        self.assertNotIn("status_query_error", receipt)
        self.assertEqual(len(bytes.fromhex(receipt["resolve_request_hex"])), 57)
        status = fault.status_from_document(receipt["firmware"])
        self.assertTrue(fault.injected_reject(status))
        self.assertEqual(receipt["ticket"], fault.ticket_document(status.ticket))
        self.assertEqual(receipt["flags"], f"0x{int(status.flags):03x}")
        self.assertEqual(receipt["before_hex"], "0100")
        self.assertEqual(receipt["after_hex"], "0100")
        self.assertEqual(receipt["observed_hex"], "0000")
        with self.assertRaisesRegex(ValueError, str(failure)):
            desktop_ccc_fault.verify_receipt(self.directory)

    def test_invalid_returned_status_is_not_replaced_by_a_later_snapshot(self) -> None:
        release = self.case.fixture.release_hold
        wire = self.case.wire

        def inconsistent(*args: Any, **kwargs: Any) -> fault.Status:
            status = release(*args, **kwargs)
            wire.commands.clear()
            return replace(status, refs=replace(status.refs, evidence_pending=1))

        with (
            patch.object(self.case.fixture, "release_hold", side_effect=inconsistent),
            self.assertRaisesRegex(RuntimeError, "did not refuse"),
        ):
            self.execute(ENABLE)
        self.assertEqual(wire.commands, [])
        path = self.directory / desktop_ccc_fault.RECEIPT_NAME
        receipt = json.loads(path.read_bytes())
        self.assertEqual(receipt["status"], "failed")
        self.assertFalse(receipt["refused"])
        retained = fault.status_from_document(receipt["firmware"])
        self.assertEqual(retained.refs.evidence_pending, 1)
        self.assertFalse(fault.injected_reject(retained))

    def test_legacy_failed_disable_without_firmware_reports_the_resolver_error(
        self,
    ) -> None:
        desktop_ccc_fault.write_control(self.directory, DISABLE)
        declared = desktop_ccc_fault.case(DISABLE)
        error = "held ccc_write retired without a rejection flags=0x299"
        write_document(
            self.directory / desktop_ccc_fault.RECEIPT_NAME,
            {
                "scenario": declared.scenario,
                "coordination_mode": DISABLE,
                "role": ROLE,
                "marker": declared.marker,
                "status": "failed",
                "error": error,
            },
        )
        with self.assertRaisesRegex(ValueError, error):
            desktop_ccc_fault.verify_receipt(self.directory)

    def test_ccc_arm_returned_at_deadline_keeps_ticket_without_resolving(self) -> None:
        desktop_ccc_fault.write_control(self.directory, ENABLE)
        fixture = self.case.fixture
        arm = fixture.arm_ccc_hold

        def delayed_arm(*args: Any, **kwargs: Any) -> fault.ArmedHold:
            hold = arm(*args, **kwargs)
            clock.return_value = kwargs["deadline"]
            return hold

        with (
            patch.object(time, "monotonic", return_value=100.0) as clock,
            patch.object(fixture, "arm_ccc_hold", side_effect=delayed_arm),
            patch.object(fixture, "require_hold_held") as wait,
            patch.object(fixture, "release_hold") as release,
            self.assertRaises(TimeoutError),
        ):
            desktop_ccc_fault.run(
                fixture, self.directory, HANDLES, mode=ENABLE, deadline=101.0
            )
        wait.assert_not_called()
        release.assert_not_called()
        path = self.directory / desktop_ccc_fault.RECEIPT_NAME
        receipt = json.loads(path.read_bytes())
        self.assertEqual(receipt["status"], "failed")
        self.assertEqual(receipt["ticket"], receipt["firmware"]["ticket"])
        self.assertNotIn("resolve_request_hex", receipt)

    def test_a_different_armed_request_fails_before_held_wait(self) -> None:
        desktop_ccc_fault.write_control(self.directory, ENABLE)
        fixture = self.case.fixture
        arm = fixture.arm_ccc_hold

        def changed_request(*args: Any, **kwargs: Any) -> fault.ArmedHold:
            return replace(arm(*args, **kwargs), requested=b"\x00\x00")

        with (
            patch.object(fixture, "arm_ccc_hold", side_effect=changed_request),
            patch.object(fixture, "require_hold_held") as wait,
            patch.object(fixture, "release_hold") as release,
            self.assertRaisesRegex(ValueError, "request"),
        ):
            desktop_ccc_fault.run(fixture, self.directory, HANDLES, mode=ENABLE)
        wait.assert_not_called()
        release.assert_not_called()
        path = self.directory / desktop_ccc_fault.RECEIPT_NAME
        receipt = json.loads(path.read_bytes())
        self.assertEqual(receipt["status"], "failed")
        self.assertEqual(receipt["requested_hex"], "0100")
        self.assertEqual(receipt["ticket"], receipt["firmware"]["ticket"])
        self.assertNotIn("resolve_request_hex", receipt)

    def test_failed_status_query_does_not_replace_the_hold_failure(self) -> None:
        desktop_ccc_fault.write_control(self.directory, ENABLE)
        failure = TimeoutError("CCC hold expired")
        fixture = self.case.fixture
        with (
            patch.object(time, "monotonic", return_value=100.0),
            patch.object(fixture, "require_hold_held", side_effect=failure) as wait,
            patch.object(
                fixture, "inspect_hold", side_effect=TimeoutError("STATUS timeout")
            ) as inspect,
            self.assertRaises(TimeoutError) as raised,
        ):
            desktop_ccc_fault.run(fixture, self.directory, HANDLES, mode=ENABLE)
        self.assertIs(raised.exception, failure)
        inspect.assert_called_once_with(wait.call_args.args[0], deadline=101.0)
        path = self.directory / desktop_ccc_fault.RECEIPT_NAME
        receipt = json.loads(path.read_text(encoding="utf-8"))
        self.assertEqual(receipt["status"], "failed")
        self.assertEqual(receipt["error"], str(failure))
        self.assertEqual(receipt["status_query_error"], "STATUS timeout")
        self.assertNotIn("firmware", receipt)
        self.assertNotIn("resolve_request_hex", receipt)
        with self.assertRaisesRegex(ValueError, str(failure)):
            desktop_ccc_fault.verify_receipt(self.directory)

    def test_contradictory_receipts_are_refused(self) -> None:
        self.execute(DISABLE)
        path = self.directory / desktop_ccc_fault.RECEIPT_NAME
        receipt = json.loads(path.read_text(encoding="utf-8"))
        for field, value in (
            ("after_hex", "0000"),
            ("control_sha256", "00" * 32),
            ("contract_sha256", "g" * 64),
            ("profile_sha256", False),
            ("fixture_pid", -1),
            ("fixture_pgid", 2.0),
            ("resolve_request_hex", receipt["resolve_request_hex"] + "0e"),
            ("requested_att_error_code", 3),
            ("coordination_mode", ENABLE),
            ("marker", ""),
            ("cleanup_ready", False),
            ("committed", True),
            ("committed", 0),
            ("decision", "commit"),
            ("status", "armed"),
            ("error", "release failed"),
            ("status_query_error", "STATUS timeout"),
            ("firmware", {**receipt["firmware"], "status_wire": "00"}),
        ):
            with self.subTest(field=field, value=value):
                write_document(path, {**receipt, field: value})
                with self.assertRaises(ValueError):
                    desktop_ccc_fault.verify_receipt(self.directory)

    def test_sigterm_during_marker_wait_preserves_failure_and_runs_cleanup(
        self,
    ) -> None:
        desktop_ccc_fault.write_control(self.directory, DISABLE)
        fixture = self.case.fixture
        handlers = {}

        def interrupt(seconds: float) -> None:
            self.assertLessEqual(seconds, desktop_ccc_fault.POLL_SECONDS)
            self.assertFalse(fixture.stop_requested, "marker wait ignored SIGTERM")
            handlers[signal.SIGTERM](signal.SIGTERM, None)

        with (
            patch.object(direct_fixture, "DirectFixture", return_value=fixture),
            patch.object(fixture, "start", return_value=HANDLES),
            patch.object(fixture, "arm_ccc_hold") as arm,
            patch.object(
                fixture, "stop", side_effect=RuntimeError("cleanup failed")
            ) as stop,
            patch.object(signal, "signal", side_effect=handlers.__setitem__),
            patch.object(time, "sleep", side_effect=interrupt),
            self.assertRaisesRegex(RuntimeError, "stop requested") as caught,
        ):
            direct_fixture.serve(
                "test-port", self.root / "profile.json", self.directory, DISABLE
            )
        arm.assert_not_called()
        stop.assert_called_once_with()
        self.assertIn(
            "direct fixture cleanup failed: cleanup failed", caught.exception.__notes__
        )
        path = self.directory / desktop_ccc_fault.RECEIPT_NAME
        receipt = json.loads(path.read_bytes())
        self.assertEqual(receipt["status"], "failed")
        self.assertEqual(receipt["error"], str(caught.exception))
        self.assertNotIn("ticket", receipt)

    def test_stop_wins_when_the_marker_arrives(self) -> None:
        desktop_ccc_fault.write_control(self.directory, DISABLE)
        fixture = self.case.fixture

        def observed(path: Path) -> bool:
            self.assertEqual(path.name, "subscription-enabled")
            fixture.request_stop()
            return True

        with (
            patch.object(Path, "is_file", observed),
            patch.object(fixture, "arm_ccc_hold") as arm,
            self.assertRaisesRegex(RuntimeError, "stop requested"),
        ):
            desktop_ccc_fault.run(fixture, self.directory, HANDLES, mode=DISABLE)
        arm.assert_not_called()

    def test_marker_at_the_deadline_cannot_arm(self) -> None:
        desktop_ccc_fault.write_control(self.directory, DISABLE)
        fixture = self.case.fixture

        def late_marker(path: Path) -> bool:
            self.assertEqual(path.name, "subscription-enabled")
            clock.return_value = 101.0
            return True

        with (
            patch.object(time, "monotonic", return_value=100.0) as clock,
            patch.object(Path, "is_file", late_marker),
            patch.object(fixture, "arm_ccc_hold") as arm,
            self.assertRaises(TimeoutError),
        ):
            desktop_ccc_fault.run(
                fixture, self.directory, HANDLES, mode=DISABLE, deadline=101.0
            )
        arm.assert_not_called()

    def test_ccc_driver_steps_share_the_callers_deadline(self) -> None:
        desktop_ccc_fault.write_control(self.directory, ENABLE)
        fixture = self.case.fixture
        wait = fixture.require_hold_held

        def capture(hold: fault.ArmedHold, *, deadline: float) -> None:
            self.case.wire.capture_write(hold.requested)
            wait(hold, deadline=deadline)

        with (
            patch.object(time, "monotonic", return_value=100.0),
            patch.object(fixture, "arm_ccc_hold", wraps=fixture.arm_ccc_hold) as arm,
            patch.object(fixture, "require_hold_held", side_effect=capture) as held,
            patch.object(
                fixture, "release_hold", wraps=fixture.release_hold
            ) as release,
        ):
            desktop_ccc_fault.run(
                fixture, self.directory, HANDLES, mode=ENABLE, deadline=101.0
            )
        for step in (arm, held, release):
            step.assert_called_once()
            self.assertEqual(step.call_args.kwargs["deadline"], 101.0)
        self.assertEqual(
            desktop_ccc_fault.verify_receipt(self.directory)["status"], "rejected"
        )

    def test_the_disable_marker_gate_blocks_until_it_is_written(self) -> None:
        path = self.directory / "subscription-enabled"
        thread = threading.Thread(
            target=desktop_ccc_fault.wait_for_marker,
            args=(path,),
            kwargs={"fixture": self.case.fixture, "deadline": time.monotonic() + 5},
        )
        thread.start()
        self.addCleanup(thread.join, 5)
        time.sleep(0.15)
        self.assertTrue(thread.is_alive(), "the gate did not wait")
        path.write_text("ready\n", encoding="ascii")
        thread.join(5)
        self.assertFalse(thread.is_alive())


if __name__ == "__main__":
    unittest.main()
