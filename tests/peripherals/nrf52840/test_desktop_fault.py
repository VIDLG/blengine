"""Desktop write-refusal executor: control validation, one ARM/HELD/REJECT, and the receipt.

The desktop lane's peer is driven by the fixture process because the Central is a separate
process, so this is the executor that has to be right. These tests drive it against the
emulator: the same objects the production fixture reads, no serial port, no RF.
"""

from __future__ import annotations

import json
import tempfile
import threading
import time
import unittest
from pathlib import Path
from typing import Any

from . import desktop_fault
from . import fault_control as fault
from .cancellation_control import write_document
from .support.hold_fixture import ROLE, VALUE_HANDLE, bind

REQUEST = b"x"
HANDLES = {ROLE: VALUE_HANDLE}


class ControlDocumentTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.directory = Path(self._temporary.name)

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
            self.document(decision="hold"),
            {**self.document(), "extra": 1},
        ]
        for document in cases:
            with self.subTest(document=document):
                self.publish(document)
                with self.assertRaises(ValueError):
                    desktop_fault.load_control(self.directory)

    def test_a_missing_control_document_is_refused(self) -> None:
        with self.assertRaises(ValueError):
            desktop_fault.load_control(self.directory)


class ExecuteTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.root = Path(self._temporary.name)
        self.directory = self.root / "coordination"
        self.directory.mkdir()
        self.fixture_root = self.root / "fixture"
        self.fixture_root.mkdir()

    def execute(self, *, decision: str = "reject") -> dict[str, Any]:
        case = bind(self.fixture_root)
        desktop_fault.write_control(
            self.directory, request=REQUEST, decision=decision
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
        case.wire.capture_write(REQUEST)
        thread.join(5)
        self.assertFalse(thread.is_alive())
        self.assertEqual(errors, [])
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

    def test_a_declared_commit_is_stored_exactly(self) -> None:
        result = self.execute(decision="commit")
        self.assertEqual(result["status"], "committed")
        self.assertTrue(result["committed"])
        self.assertFalse(result["refused"])
        self.assertEqual(result["after_hex"], REQUEST.hex())
        receipt = desktop_fault.verify_receipt(self.directory)
        self.assertEqual(receipt["status"], "committed")

    def test_a_receipt_that_hides_a_commit_is_refused(self) -> None:
        self.reject_once()
        path = self.directory / desktop_fault.RECEIPT_NAME
        receipt = json.loads(path.read_text(encoding="utf-8"))
        receipt["after_hex"] = REQUEST.hex()
        write_document(path, receipt)
        with self.assertRaises(ValueError):
            desktop_fault.verify_receipt(self.directory)

    def test_a_control_without_a_matching_write_times_out(self) -> None:
        case = bind(self.fixture_root)
        desktop_fault.write_control(self.directory, request=REQUEST)
        with self.assertRaises(TimeoutError):
            desktop_fault.resolve_when_held(
                case.fixture,
                desktop_fault.arm(
                    case.fixture, desktop_fault.load_control(self.directory), HANDLES
                ),
                fault.Decision.REJECT,
                deadline=time.monotonic() + 0.05,
            )


if __name__ == "__main__":
    unittest.main()
