"""Desktop read-hold executor: control validation, one ARM/HELD/detach, and the receipt.

The peer is driven by the fixture process because the Central is a separate process, so this is
the executor that has to be right. These tests drive it against the emulator: the same objects the
production fixture reads, no serial port, no RF.
"""

from __future__ import annotations

import json
import tempfile
import threading
import time
import unittest
from pathlib import Path
from typing import Any

from . import fault_control as fault
from . import read_hold
from .cancellation_control import write_document
from .gap_commands import GAP_DEVICE_DISCONNECTED
from .support.hold_fixture import ROLE, VALUE_HANDLE, bind

HANDLES = {ROLE: VALUE_HANDLE}


class ControlDocumentTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.directory = Path(self._temporary.name)

    def document(self, **overrides: Any) -> dict[str, Any]:
        document: dict[str, Any] = {
            "schema_version": 1,
            "scenario": read_hold.SCENARIO,
            "operation": "read",
            "role": ROLE,
        }
        document.update(overrides)
        return document

    def publish(self, document: dict[str, Any]) -> None:
        (self.directory / read_hold.CONTROL_NAME).write_text(
            json.dumps(document), encoding="utf-8"
        )

    def test_round_trip(self) -> None:
        read_hold.write_control(self.directory)
        self.assertEqual(read_hold.load_control(self.directory).role, ROLE)

    def test_malformed_controls_are_refused(self) -> None:
        cases = [
            self.document(schema_version=2),
            self.document(schema_version=True),
            self.document(scenario="desktop-write-reject"),
            self.document(operation="write"),
            self.document(role="updates"),
            {**self.document(), "request_hex": "78"},
        ]
        for document in cases:
            with self.subTest(document=document):
                self.publish(document)
                with self.assertRaises(ValueError):
                    read_hold.load_control(self.directory)

    def test_a_missing_control_document_is_refused(self) -> None:
        with self.assertRaises(ValueError):
            read_hold.load_control(self.directory)


class ExecuteTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.root = Path(self._temporary.name)
        self.directory = self.root / "coordination"
        self.directory.mkdir()
        self.fixture_root = self.root / "fixture"
        self.fixture_root.mkdir()

    def wait_for(self, predicate: Any, message: str, *, seconds: float = 5) -> None:
        deadline = time.monotonic() + seconds
        while not predicate():
            if time.monotonic() >= deadline:
                self.fail(message)
            time.sleep(0.01)

    def held_and_dropped(self) -> dict[str, Any]:
        case = bind(self.fixture_root)
        read_hold.write_control(self.directory)
        result: dict[str, Any] = {}
        errors: list[BaseException] = []

        def run() -> None:
            try:
                result.update(read_hold.run(case.fixture, self.directory, HANDLES))
            except BaseException as error:  # noqa: BLE001 - surfaced by the assertions
                errors.append(error)

        thread = threading.Thread(target=run)
        thread.start()
        self.addCleanup(thread.join, 5)
        self.wait_for(
            lambda: case.wire.phase is fault.Phase.ARMED,
            "the executor never armed the declared read",
        )
        self.assertTrue((self.directory / read_hold.ARMED_MARKER).is_file())

        case.wire.capture_read()
        self.wait_for(
            lambda: (self.directory / read_hold.HELD_MARKER).is_file(),
            "the executor never published the held read",
        )

        # The Central gave up and dropped the link: the peer reports the detach itself, which is
        # the only thing that distinguishes a watchdog retirement from the hold expiring.
        case.wire.gap(GAP_DEVICE_DISCONNECTED)
        thread.join(5)
        self.assertFalse(thread.is_alive())
        self.assertEqual(errors, [])
        return result

    def test_the_peer_reports_a_held_read_and_a_lost_link(self) -> None:
        result = self.held_and_dropped()
        self.assertEqual(result["status"], "held-and-dropped")
        self.assertTrue(result["captured"])
        self.assertTrue(result["held"])
        self.assertTrue(result["peer_dropped"])
        self.assertEqual(result["before_hex"], "00")
        self.assertEqual(result["target_handle"], VALUE_HANDLE)

    def test_the_published_receipt_verifies(self) -> None:
        self.held_and_dropped()
        receipt = read_hold.verify_receipt(self.directory)
        self.assertEqual(receipt["status"], "held-and-dropped")
        self.assertEqual(receipt["role"], ROLE)

    def test_a_receipt_that_never_held_is_refused(self) -> None:
        self.held_and_dropped()
        path = self.directory / read_hold.RECEIPT_NAME
        receipt = json.loads(path.read_text(encoding="utf-8"))
        receipt["held"] = False
        write_document(path, receipt)
        with self.assertRaises(ValueError):
            read_hold.verify_receipt(self.directory)

    def test_a_receipt_without_its_markers_is_refused(self) -> None:
        self.held_and_dropped()
        (self.directory / read_hold.HELD_MARKER).unlink()
        with self.assertRaises(ValueError):
            read_hold.verify_receipt(self.directory)


if __name__ == "__main__":
    unittest.main()
