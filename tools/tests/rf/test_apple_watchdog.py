"""Reject stale, premature and misattributed Apple watchdog evidence offline."""

from __future__ import annotations

import tempfile
import time
import unittest
from dataclasses import replace
from pathlib import Path
from unittest.mock import Mock

from tests.peripherals.nrftest_fixture import fault_control as fault

from tests.peripherals.nrf52840.support.fault_emulator import read_receipt
from tests.peripherals.nrf52840.support.hold_fixture import bind
from tools.rf import apple_watchdog


class WatchdogTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        case = bind(self.root, role="read-write")
        self.hold = case.fixture.arm_read_hold("read-write")
        self.held = read_receipt(self.hold.ticket, fault.Phase.HELD)
        self.final = read_receipt(
            self.hold.ticket, fault.Phase.RETIRED, fault.Winner.DISCONNECT
        )

    def test_only_the_held_read_retiring_on_disconnect_is_accepted(self) -> None:
        apple_watchdog._verify_ticket(self.hold, self.held, self.final)
        for bad in (
            replace(self.final, winner=fault.Winner.HOLD_EXPIRE),
            replace(self.final, outcome=fault.Outcome.HOLD_EXPIRED_UNCOMMITTED),
            replace(self.final, refs=replace(self.final.refs, evidence_pending=1)),
            replace(
                self.final, flags=self.final.flags | fault.StatusFlags.CALLBACK_INVOKED
            ),
            replace(
                self.final,
                ticket=replace(
                    self.hold.ticket, sequence=self.hold.ticket.sequence + 1
                ),
            ),
        ):
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                apple_watchdog._verify_ticket(self.hold, self.held, bad)

    def test_hold_must_outlast_the_default_watchdog(self) -> None:
        expired = replace(
            self.held, remaining=replace(self.held.remaining, hold_ms=30_000)
        )
        with self.assertRaisesRegex(RuntimeError, "enough time"):
            apple_watchdog._verify_ticket(self.hold, expired, self.final)

    def test_existing_handoff_cannot_renew_a_deadline_or_authorize_another_run(
        self,
    ) -> None:
        apple_watchdog._signal(self.root, "discovered", "run")
        with self.assertRaises(TimeoutError):
            apple_watchdog._wait_marker(
                self.root, "discovered", "run", Mock(), time.monotonic() - 1
            )
        with self.assertRaisesRegex(RuntimeError, "foreign"):
            apple_watchdog._wait_marker(
                self.root, "discovered", "other", Mock(), time.monotonic() + 1
            )
