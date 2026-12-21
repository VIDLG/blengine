"""Desktop write-refusal executor: control validation, one ARM/HELD/REJECT, and the receipt.

The desktop lane's peer is driven by the fixture process because the Central is a separate
process, so this is the executor that has to be right. These tests drive it against the
emulator: the same objects the production fixture reads, no serial port, no RF.
"""

from __future__ import annotations

import hashlib
import json
import tempfile
import threading
import time
import unittest
from dataclasses import replace
from pathlib import Path
from typing import Any
from unittest.mock import patch

from nrfix.btp import fault
from nrfix.testing.direct_fixture_resources import emulator_session

from tools.io.document import write_document

from .. import desktop_fault
from ..support.hold_fixture import ROLE, VALUE_HANDLE, bind

REQUEST = b"x"
HANDLES = {ROLE: VALUE_HANDLE}


class ControlDocumentTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.directory = Path(self._temporary.name).resolve()

    def document(self, **overrides: Any) -> dict[str, Any]:
        document: dict[str, Any] = {
            "schema_version": 1,
            "scenario": desktop_fault.SCENARIO,
            "operation": "write",
            "role": ROLE,
            "request_hex": REQUEST.hex(),
            "decision": "reject",
        }
        document.update(overrides)
        return document

    def publish(self, document: dict[str, Any]) -> None:
        path = self.directory / desktop_fault.CONTROL_NAME
        path.write_text(json.dumps(document), encoding="utf-8")

    def test_round_trip(self) -> None:
        desktop_fault.write_control(self.directory, request=REQUEST)
        control = desktop_fault.load_control(self.directory)
        self.assertEqual(control.role, ROLE)
        self.assertEqual(control.request, REQUEST)
        self.assertEqual(control.decision, "reject")

    def test_invalid_declaration_does_not_replace_a_valid_control(self) -> None:
        path = desktop_fault.write_control(self.directory, request=REQUEST)
        original = path.read_bytes()
        with self.assertRaisesRegex(ValueError, "only valid with reject"):
            desktop_fault.write_control(
                self.directory, request=REQUEST, decision="commit", att_error_code=3
            )
        self.assertEqual(path.read_bytes(), original)

    def test_publication_checks_the_actual_declaration_on_readback(self) -> None:
        def swap(path: Path, document: dict[str, Any]) -> None:
            write_document(path, {**document, "decision": "commit"})

        with (
            patch.object(desktop_fault, "write_document", side_effect=swap),
            self.assertRaisesRegex(ValueError, "control.*changed"),
        ):
            desktop_fault.write_control(self.directory, request=REQUEST)

    def test_malformed_controls_are_refused(self) -> None:
        cases = [
            self.document(schema_version=2),
            self.document(schema_version=True),
            self.document(scenario="other"),
            self.document(operation="read"),
            self.document(role="updates"),
            self.document(request_hex="636C69"),
            self.document(request_hex=""),
            self.document(request_hex="zz"),
            self.document(request_hex="78 79"),
            self.document(request_hex="00" * (fault.VALUE_MAX + 1)),
            self.document(decision="hold"),
            self.document(decision=[]),
            self.document(att_error_code=None),
            self.document(att_error_code=True),
            self.document(att_error_code=3.0),
            self.document(att_error_code="3"),
            self.document(att_error_code=0x20),
            {**self.document(), "extra": 1},
        ]
        for document in cases:
            with self.subTest(document=document):
                self.publish(document)
                with self.assertRaises(ValueError):
                    desktop_fault.load_control(self.directory)

    def test_control_rejects_duplicate_codes_and_linked_documents(self) -> None:
        path = self.directory / desktop_fault.CONTROL_NAME
        document = json.dumps(self.document(att_error_code=3))
        path.write_text('{"att_error_code":14,' + document[1:], encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "duplicate JSON key"):
            desktop_fault.load_control(self.directory)
        target = self.directory / "other.json"
        target.write_text(document, encoding="utf-8")
        path.unlink()
        path.symlink_to(target)
        with self.assertRaises(ValueError):
            desktop_fault.load_control(self.directory)

    def test_invalid_json_is_a_control_error_before_schema_validation(self) -> None:
        path = self.directory / desktop_fault.CONTROL_NAME
        for raw, message in (
            (b"{", "malformed desktop-write-reject control document"),
            (b"[]", "JSON object"),
            (b'{"value":NaN}', "invalid JSON number"),
            (b'{"value":1e999}', "invalid JSON number"),
            (b"\xff", "invalid/deep JSON"),
            (b"[" * 50_000 + b"]" * 50_000, "invalid/deep JSON"),
        ):
            with self.subTest(message=message):
                path.write_bytes(raw)
                with self.assertRaisesRegex(ValueError, message):
                    desktop_fault.load_control(self.directory)

    def test_a_missing_control_document_is_refused(self) -> None:
        with self.assertRaisesRegex(ValueError, "requires the control document"):
            desktop_fault.load_control(self.directory)


class ExecuteTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.root = Path(self._temporary.name).resolve()
        self.directory = self.root / "coordination"
        self.directory.mkdir()
        fixture_root = self.root / "fixture"
        fixture_root.mkdir()
        self.case = bind(fixture_root)

    def execute(
        self,
        *,
        request: bytes = REQUEST,
        decision: str = "reject",
        att_error_code: int | None = None,
    ) -> dict[str, Any]:
        case = self.case
        desktop_fault.write_control(
            self.directory,
            request=request,
            decision=decision,
            att_error_code=att_error_code,
        )
        result: dict[str, Any] = {}
        errors: list[BaseException] = []

        def run() -> None:
            try:
                result.update(desktop_fault.run(case.fixture, self.directory, HANDLES))
            except BaseException as error:  # noqa: BLE001 - surfaced by the assertions
                errors.append(error)

        thread = threading.Thread(target=run)
        thread.start()
        self.addCleanup(thread.join, 5)
        deadline = time.monotonic() + 5
        while case.wire.phase is not fault.Phase.ARMED:
            if time.monotonic() >= deadline:
                self.fail("the executor never armed the declared write")
            time.sleep(0.01)
        case.wire.capture_write(request)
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
        self.assertEqual(len(payload), 57 if att_error_code is None else 58)
        ticket, resolved, code = fault.decode_resolve_command(payload)
        self.assertEqual(result["ticket"], fault.ticket_document(ticket))
        self.assertIs(ticket.operation, fault.Operation.RESPONSE_WRITE)
        self.assertEqual(resolved.name.lower(), decision)
        if decision == "reject":
            self.assertEqual(
                code,
                fault.REJECT_ATT_RESULT if att_error_code is None else att_error_code,
            )
            self.assertEqual(result["requested_att_error_code"], code)
        else:
            self.assertNotIn("requested_att_error_code", result)
        return result

    def reject_once(self) -> dict[str, Any]:
        return self.execute()

    def test_the_declared_write_is_refused_and_nothing_is_stored(self) -> None:
        result = self.reject_once()
        self.assertEqual(result["status"], "rejected")
        self.assertTrue(result["refused"])
        self.assertFalse(result["committed"])
        self.assertEqual(result["before_hex"], "00")
        self.assertEqual(result["after_hex"], "00")
        self.assertEqual(result["observed_hex"], REQUEST.hex())
        self.assertEqual(result["winner"], "REJECT")
        self.assertEqual(result["outcome"], "INJECTED_REJECT")

    def test_the_published_receipt_verifies(self) -> None:
        self.reject_once()
        receipt = desktop_fault.verify_receipt(self.directory)
        self.assertEqual(receipt["status"], "rejected")
        self.assertEqual(receipt["requested_hex"], REQUEST.hex())

    def test_custom_rejection_cannot_be_relabelled_as_default(self) -> None:
        self.execute(att_error_code=0x03)
        self.assertEqual(self.case.wire.reject_error, 0x03)
        desktop_fault.verify_receipt(self.directory)
        for replacement in (0x0E, None):
            with self.subTest(replacement=replacement):
                desktop_fault.write_control(
                    self.directory, request=REQUEST, att_error_code=replacement
                )
                with self.assertRaises(ValueError):
                    desktop_fault.verify_receipt(self.directory)

    def test_explicit_default_cannot_be_shortened_to_implicit_default(self) -> None:
        receipt = self.execute(att_error_code=fault.REJECT_ATT_RESULT)
        desktop_fault.verify_receipt(self.directory)
        control = desktop_fault.write_control(self.directory, request=REQUEST)
        # Even replacing the digest cannot make the 58-byte request match 57 bytes.
        receipt["control_sha256"] = hashlib.sha256(control.read_bytes()).hexdigest()
        write_document(self.directory / desktop_fault.RECEIPT_NAME, receipt)
        with self.assertRaisesRegex(ValueError, "resolve_request_hex"):
            desktop_fault.verify_receipt(self.directory)

    def test_receipt_pins_the_original_control_bytes(self) -> None:
        self.reject_once()
        control = self.directory / desktop_fault.CONTROL_NAME
        control.write_bytes(control.read_bytes() + b"\n")
        with self.assertRaisesRegex(ValueError, "control_sha256"):
            desktop_fault.verify_receipt(self.directory)

    def test_only_an_implicit_default_can_use_a_legacy_refusal(self) -> None:
        receipt = self.reject_once()
        path = self.directory / desktop_fault.RECEIPT_NAME
        for key in (
            "resolve_request_hex",
            "requested_att_error_code",
            "control_sha256",
        ):
            del receipt[key]
        write_document(path, receipt)
        with self.assertRaises(ValueError):
            desktop_fault.verify_receipt(self.directory)
        receipt["schema_version"] = 1
        write_document(path, receipt)
        self.assertEqual(desktop_fault.verify_receipt(self.directory), receipt)
        for code in (0x03, fault.REJECT_ATT_RESULT):
            with self.subTest(code=code):
                desktop_fault.write_control(
                    self.directory, request=REQUEST, att_error_code=code
                )
                with self.assertRaisesRegex(ValueError, "legacy"):
                    desktop_fault.verify_receipt(self.directory)

    def test_resolve_must_match_the_exact_ticket_decision_and_error(self) -> None:
        receipt = self.execute(att_error_code=0x03)
        path = self.directory / desktop_fault.RECEIPT_NAME
        ticket = fault.ticket_from_document(receipt["ticket"])
        other = replace(ticket, sequence=ticket.sequence + 1)
        wire = receipt["resolve_request_hex"]
        for value in (
            None,
            wire.upper(),
            wire + "00",
            wire[:-2],
            wire[:-2] + "0e",
            fault.encode_ticket_command(
                fault.Opcode.RESOLVE, ticket, fault.Decision.COMMIT
            ).hex(),
            fault.encode_ticket_command(
                fault.Opcode.RESOLVE, other, fault.Decision.REJECT, att_error_code=3
            ).hex(),
        ):
            with self.subTest(value=value):
                write_document(path, {**receipt, "resolve_request_hex": value})
                with self.assertRaises(ValueError):
                    desktop_fault.verify_receipt(self.directory)
        for code in (None, 0x0E, 3.0, True):
            with self.subTest(code=code):
                write_document(path, {**receipt, "requested_att_error_code": code})
                with self.assertRaises(ValueError):
                    desktop_fault.verify_receipt(self.directory)

    def test_rejection_requires_a_consistent_local_response(self) -> None:
        receipt = self.execute(att_error_code=0x03)
        path = self.directory / desktop_fault.RECEIPT_NAME
        status = fault.status_from_document(receipt["firmware"])
        self.assertEqual(status.normal_att_result, 0)
        for changed in (
            replace(status, flags=status.flags & ~fault.StatusFlags.ANSWER_ORDERED),
            replace(status, flags=status.flags & ~fault.StatusFlags.TX_COMPLETED),
            replace(status, flags=status.flags | fault.StatusFlags.TX_FAILED),
            replace(status, normal_att_result=0x03),
            replace(status, callback_result=1),
        ):
            with self.subTest(status=changed):
                write_document(
                    path, {**receipt, "firmware": fault.status_document(changed)}
                )
                with self.assertRaises(ValueError):
                    desktop_fault.verify_receipt(self.directory)

    def test_duplicate_receipt_keys_are_refused_even_inside_the_ticket(self) -> None:
        receipt = self.reject_once()
        path = self.directory / desktop_fault.RECEIPT_NAME
        raw = json.dumps(receipt)
        for text in (
            '{"status":"failed",' + raw[1:],
            raw.replace('"ticket": {', '"ticket": {"sequence":99,', 1),
        ):
            path.write_text(text, encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "duplicate JSON key"):
                desktop_fault.verify_receipt(self.directory)

    def test_a_declared_commit_is_stored_exactly(self) -> None:
        result = self.execute(decision="commit")
        self.assertEqual(result["status"], "committed")
        self.assertTrue(result["committed"])
        self.assertFalse(result["refused"])
        self.assertEqual(result["after_hex"], REQUEST.hex())
        receipt = desktop_fault.verify_receipt(self.directory)
        self.assertEqual(receipt["status"], "committed")

    def test_failed_custom_release_keeps_the_request_and_late_status(self) -> None:
        release = self.case.fixture.release_hold

        def fail_after_release(*args: Any, **kwargs: Any) -> None:
            release(*args, **kwargs)
            raise TimeoutError("release failed")

        with (
            patch.object(
                self.case.fixture, "release_hold", side_effect=fail_after_release
            ),
            self.assertRaisesRegex(TimeoutError, "release failed"),
        ):
            self.execute(att_error_code=0x03)
        path = self.directory / desktop_fault.RECEIPT_NAME
        receipt = json.loads(path.read_bytes())
        self.assertEqual(receipt["status"], "failed")
        self.assertTrue(
            fault.injected_reject(fault.status_from_document(receipt["firmware"]))
        )
        (payload,) = (
            frame.payload
            for frame in self.case.wire.commands
            if frame.opcode == fault.Opcode.RESOLVE
        )
        self.assertEqual(receipt["resolve_request_hex"], payload.hex())
        self.assertEqual(receipt["requested_att_error_code"], 0x03)
        with self.assertRaisesRegex(ValueError, "release failed"):
            desktop_fault.verify_receipt(self.directory)

    def test_publication_failure_only_adds_a_note_to_the_original_failure(self) -> None:
        desktop_fault.write_control(self.directory, request=REQUEST)
        fixture = self.case.fixture
        failure = TimeoutError("HELD expired")

        def publish(path: Path, document: dict[str, Any]) -> None:
            if document["status"] == "failed":
                raise OSError("receipt unavailable")
            write_document(path, document)

        with (
            patch.object(fixture, "require_hold_held", side_effect=failure),
            patch.object(desktop_fault, "write_document", side_effect=publish),
            self.assertRaises(TimeoutError) as raised,
        ):
            desktop_fault.run(fixture, self.directory, HANDLES)
        self.assertIs(raised.exception, failure)
        self.assertIn(
            "desktop-write-reject failure publication: receipt unavailable",
            failure.__notes__,
        )
        with self.assertRaisesRegex(ValueError, "incomplete: armed"):
            desktop_fault.verify_receipt(self.directory)

    def test_failed_receipt_reports_the_original_error_with_or_without_firmware(
        self,
    ) -> None:
        receipt = self.reject_once()
        receipt.update(
            status="failed", error="held response_write retired without a rejection"
        )
        path = self.directory / desktop_fault.RECEIPT_NAME
        for retained in (True, False):
            with self.subTest(retained=retained):
                if not retained:
                    del receipt["firmware"]
                write_document(path, receipt)
                with self.assertRaisesRegex(ValueError, receipt["error"]) as raised:
                    desktop_fault.verify_receipt(self.directory)
                self.assertNotIn(receipt["peer"], str(raised.exception))

    def test_unfinished_receipts_cannot_reuse_a_valid_rejection(self) -> None:
        receipt = self.reject_once()
        path = self.directory / desktop_fault.RECEIPT_NAME
        for state in ("waiting-for-peer", "armed", "unverified", None):
            with self.subTest(state=state):
                write_document(path, {**receipt, "status": state})
                with self.assertRaisesRegex(
                    ValueError, f"incomplete: {state or 'unknown'}"
                ):
                    desktop_fault.verify_receipt(self.directory)

    def test_receipt_must_match_the_retained_firmware_status(self) -> None:
        self.reject_once()
        path = self.directory / desktop_fault.RECEIPT_NAME
        receipt = json.loads(path.read_text(encoding="utf-8"))
        for field, value in (
            ("after_hex", REQUEST.hex()),
            ("before_hex", "01"),
            ("winner", "COMMIT"),
            ("target_handle", receipt["target_handle"] + 1),
            ("session_id", "12345678-1234-4234-8234-123456789abc"),
            ("contract_sha256", None),
            ("profile_sha256", "FF" * 32),
            ("fixture_pid", True),
            ("fixture_pgid", 0),
            ("peer", "ff" * 7),
            ("ticket", {**receipt["ticket"], "sequence": 99}),
            ("firmware", None),
            ("firmware", {**receipt["firmware"], "status_wire": "0203"}),
            ("schema_version", True),
            ("schema_version", 1),
            ("schema_version", 2.0),
            ("status", "failed"),
            ("error", "release failed"),
            ("status_query_error", "STATUS timeout"),
        ):
            with self.subTest(field=field):
                write_document(path, {**receipt, field: value})
                with self.assertRaises(ValueError):
                    desktop_fault.verify_receipt(self.directory)

    def test_stop_while_checking_the_peer_wins_over_a_connected_result(self) -> None:
        fixture = self.case.fixture
        poll = fixture.fault_limits
        limit = time.monotonic() + 5.0

        def stop_during_poll(*, deadline: float, timeout: float) -> fault.Limits:
            self.assertEqual(deadline, limit)
            self.assertLessEqual(timeout, desktop_fault.POLL_SECONDS)
            limits = poll(deadline=deadline, timeout=timeout)
            self.assertTrue(limits.peer_present)
            fixture.request_stop()
            return limits

        with (
            patch.object(fixture, "fault_limits", side_effect=stop_during_poll),
            self.assertRaisesRegex(RuntimeError, "stop requested"),
        ):
            desktop_fault.wait_for_peer(fixture, deadline=limit)

    def test_expired_or_invalid_deadlines_do_not_start_an_arm(self) -> None:
        fixture = self.case.fixture
        desktop_fault.write_control(self.directory, request=REQUEST)
        for deadline, error in (
            (time.monotonic(), TimeoutError),
            (float("nan"), ValueError),
            (float("inf"), ValueError),
        ):
            with (
                self.subTest(deadline=deadline),
                patch.object(fixture, "arm_hold") as arm,
                self.assertRaises(error),
            ):
                desktop_fault.run(fixture, self.directory, HANDLES, deadline=deadline)
            arm.assert_not_called()

    def test_stop_during_arm_preflight_prevents_the_arm_command(self) -> None:
        fixture = self.case.fixture
        desktop_fault.write_control(self.directory, request=REQUEST)
        read = self.case.inventory.get_attribute_value

        def stop_during_read(handle: int) -> Any:
            value = read(handle)
            fixture.request_stop()
            return value

        with (
            patch.object(
                self.case.inventory, "get_attribute_value", side_effect=stop_during_read
            ),
            self.assertRaisesRegex(RuntimeError, "stop requested"),
        ):
            desktop_fault.run(fixture, self.directory, HANDLES)
        self.assertNotIn(
            fault.Opcode.ARM_WRITE, [frame.opcode for frame in self.case.wire.commands]
        )

    def test_stop_interrupts_the_driver_while_armed_and_keeps_the_ticket(self) -> None:
        fixture = self.case.fixture
        desktop_fault.write_control(self.directory, request=REQUEST)

        def interrupt(seconds: float) -> None:
            self.assertEqual(self.case.wire.phase, fault.Phase.ARMED)
            self.assertFalse(fixture.stop_requested, "HELD wait ignored stop")
            fixture.request_stop()

        with (
            patch.object(time, "sleep", side_effect=interrupt),
            patch.object(fixture, "release_hold") as release,
            patch.object(
                fixture, "inspect_hold", wraps=fixture.inspect_hold
            ) as inspect,
            self.assertRaisesRegex(RuntimeError, "stop requested"),
        ):
            desktop_fault.run(fixture, self.directory, HANDLES)
        release.assert_not_called()
        inspect.assert_called_once()
        receipt = json.loads((self.directory / desktop_fault.RECEIPT_NAME).read_bytes())
        self.assertEqual(receipt["status"], "failed")
        self.assertEqual(receipt["phase"], "ARMED")
        self.assertFalse(receipt["cleanup_ready"])
        self.assertEqual(receipt["ticket"], receipt["firmware"]["ticket"])
        self.assertNotIn("resolve_request_hex", receipt)
        session = emulator_session(fixture)
        self.assertFalse(session.closed)
        self.assertNotIn("request", vars(session))

    def test_wrong_value_handle_stops_before_resolving_a_commit(self) -> None:
        fixture = self.case.fixture
        desktop_fault.write_control(self.directory, request=REQUEST, decision="commit")
        with (
            patch.object(fixture, "require_hold_held") as wait,
            patch.object(fixture, "release_hold") as release,
            self.assertRaisesRegex(ValueError, "handle"),
        ):
            desktop_fault.run(fixture, self.directory, {ROLE: VALUE_HANDLE + 1})
        wait.assert_not_called()
        release.assert_not_called()
        receipt = json.loads((self.directory / desktop_fault.RECEIPT_NAME).read_bytes())
        self.assertEqual(receipt["status"], "failed")
        self.assertEqual(receipt["ticket"], receipt["firmware"]["ticket"])
        self.assertNotIn("resolve_request_hex", receipt)

    def test_expired_arm_keeps_returned_ticket_without_starting_held_wait(self) -> None:
        fixture = self.case.fixture
        desktop_fault.write_control(self.directory, request=REQUEST)
        arm = fixture.arm_hold

        def delayed_arm(*args: Any, deadline: float) -> fault.ArmedHold:
            self.assertEqual(deadline, 101.0)
            hold = arm(*args, deadline=deadline)
            clock.return_value = deadline
            return hold

        with (
            patch.object(time, "monotonic", return_value=100.0) as clock,
            patch.object(fixture, "arm_hold", side_effect=delayed_arm),
            patch.object(fixture, "require_hold_held") as wait,
            patch.object(fixture, "release_hold") as release,
            self.assertRaises(TimeoutError),
        ):
            desktop_fault.run(fixture, self.directory, HANDLES, deadline=101.0)
        wait.assert_not_called()
        release.assert_not_called()
        receipt = json.loads((self.directory / desktop_fault.RECEIPT_NAME).read_bytes())
        self.assertEqual(receipt["status"], "failed")
        self.assertEqual(receipt["ticket"], receipt["firmware"]["ticket"])
        self.assertNotIn("resolve_request_hex", receipt)

    def test_held_at_the_deadline_does_not_start_a_fresh_resolve_budget(self) -> None:
        fixture = self.case.fixture
        desktop_fault.write_control(self.directory, request=REQUEST, decision="commit")

        def late_capture(hold: fault.ArmedHold, *, deadline: float) -> None:
            self.assertEqual(deadline, 101.0)
            self.case.wire.capture_write(hold.requested)
            clock.return_value = deadline

        with (
            patch.object(time, "monotonic", return_value=100.0) as clock,
            patch.object(fixture, "require_hold_held", side_effect=late_capture),
            patch.object(fixture, "release_hold") as release,
            self.assertRaises(TimeoutError),
        ):
            desktop_fault.run(fixture, self.directory, HANDLES, deadline=101.0)
        release.assert_not_called()
        self.assertEqual(self.case.wire.commits, [])
        receipt = json.loads((self.directory / desktop_fault.RECEIPT_NAME).read_bytes())
        self.assertEqual(receipt["status"], "failed")
        self.assertEqual(receipt["phase"], "HELD")
        self.assertNotIn("resolve_request_hex", receipt)

    def test_stop_inside_resolve_prevents_transmission(self) -> None:
        fixture = self.case.fixture
        resolve = fault.FaultController.resolve

        def interrupt(
            controller: fault.FaultController, *args: Any, **kwargs: Any
        ) -> Any:
            fixture.request_stop()
            return resolve(controller, *args, **kwargs)

        with (
            patch.object(fault.FaultController, "resolve", interrupt),
            self.assertRaisesRegex(RuntimeError, "stop requested"),
        ):
            self.execute(decision="commit")
        self.assertNotIn(
            fault.Opcode.RESOLVE, [frame.opcode for frame in self.case.wire.commands]
        )
        self.assertEqual(self.case.wire.commits, [])

    def test_stop_after_resolve_preserves_cleanup_without_retrying_or_passing(
        self,
    ) -> None:
        fixture = self.case.fixture
        release = fixture.release_hold

        submitted = []

        def interrupted_release(*args: Any, **kwargs: Any) -> fault.Status:
            status = release(*args, **kwargs)
            submitted.extend(self.case.wire.commands)
            fixture.request_stop()
            return status

        with (
            patch.object(fixture, "release_hold", side_effect=interrupted_release),
            self.assertRaisesRegex(RuntimeError, "stop requested"),
        ):
            self.execute(att_error_code=3)
        receipt = json.loads((self.directory / desktop_fault.RECEIPT_NAME).read_bytes())
        self.assertEqual(receipt["status"], "failed")
        self.assertTrue(receipt["cleanup_ready"])
        self.assertTrue(receipt["refused"])
        self.assertEqual(receipt["requested_att_error_code"], 3)
        self.assertEqual(self.case.wire.commands, submitted)
        self.assertEqual(
            [frame.opcode for frame in submitted].count(fault.Opcode.RESOLVE), 1
        )
        with self.assertRaisesRegex(ValueError, "stop requested"):
            desktop_fault.verify_receipt(self.directory)

    def test_a_control_without_a_matching_write_times_out(self) -> None:
        case = self.case
        desktop_fault.write_control(self.directory, request=REQUEST)
        with self.assertRaises(TimeoutError):
            desktop_fault.resolve_when_held(
                case.fixture,
                desktop_fault.arm(
                    case.fixture, desktop_fault.load_control(self.directory), HANDLES
                ),
                fault.Decision.REJECT,
                evidence={},
                deadline=time.monotonic() + 0.05,
            )

    def test_custom_att_error_code_and_growing_write_are_supported(self) -> None:
        case = self.case
        longer_request = b"longer-write-payload-than-1b"
        result = self.execute(request=longer_request, att_error_code=0x03)
        control = desktop_fault.load_control(self.directory)
        self.assertEqual(control.att_error_code, 0x03)
        self.assertEqual(result["status"], "rejected")
        self.assertEqual(result["observed_hex"], longer_request.hex())
        self.assertEqual(case.wire.reject_error, 0x03)
        with self.assertRaises(ValueError):
            desktop_fault.write_control(
                self.directory, request=REQUEST, decision="commit", att_error_code=0x03
            )
        with self.assertRaises(ValueError):
            desktop_fault.write_control(
                self.directory, request=REQUEST, decision="reject", att_error_code=0x00
            )


if __name__ == "__main__":
    unittest.main()
