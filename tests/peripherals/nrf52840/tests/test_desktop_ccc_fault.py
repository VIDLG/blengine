"""Desktop CCC-refusal executor: control validation, the marker gate, and the receipt.

The peer in this lane is driven by the fixture process because the Central is a separate
process, so the executor is the thing that has to be right. These tests drive it against the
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

from .. import desktop_ccc_fault
from .. import fault_control as fault
from ..cancellation_control import write_document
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
        self.directory = Path(self._temporary.name)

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
            self.document(mode="desktop-ccc-other"),
            self.document(scenario="ccc-disable-reject"),
            self.document(role="read-write"),
            self.document(request_hex="0000"),
            self.document(request_hex="0101"),
            {**self.document(), "extra": 1},
        ]
        for document in cases:
            with self.subTest(document=document):
                self.publish(document)
                with self.assertRaises(ValueError):
                    desktop_ccc_fault.load_control(self.directory)

    def test_a_missing_control_document_is_refused(self) -> None:
        with self.assertRaises(ValueError):
            desktop_ccc_fault.load_control(self.directory)


class ExecuteTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.root = Path(self._temporary.name)
        self.directory = self.root / "coordination"
        self.directory.mkdir()
        self.fixture_root = self.root / "fixture"
        self.fixture_root.mkdir()

    def execute(self, mode: str) -> dict[str, Any]:
        case = bind(self.fixture_root, role=ROLE)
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
                    desktop_ccc_fault.run(case.fixture, self.directory, HANDLES)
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
        self.assertEqual(errors, [])
        return result

    def test_an_enable_is_refused_with_the_declared_pre_state(self) -> None:
        result = self.execute(ENABLE)
        self.assertEqual(result["status"], "rejected")
        self.assertTrue(result["refused"])
        self.assertFalse(result["committed"])
        self.assertEqual(result["before_hex"], "0000")
        self.assertEqual(result["after_hex"], "0000")
        self.assertEqual(result["observed_hex"], "0100")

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

    def test_a_receipt_that_hides_the_change_is_refused(self) -> None:
        self.execute(DISABLE)
        path = self.directory / desktop_ccc_fault.RECEIPT_NAME
        receipt = json.loads(path.read_text(encoding="utf-8"))
        receipt["after_hex"] = "0000"
        write_document(path, receipt)
        with self.assertRaises(ValueError):
            desktop_ccc_fault.verify_receipt(self.directory)

    def test_the_disable_marker_gate_blocks_until_it_is_written(self) -> None:
        path = self.directory / "subscription-enabled"
        thread = threading.Thread(
            target=desktop_ccc_fault.wait_for_marker,
            args=(path,),
            kwargs={"deadline": time.monotonic() + 5},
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
