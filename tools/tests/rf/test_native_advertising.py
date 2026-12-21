"""Offline scheduling and evidence checks for the peer-free DK A paths."""

import json
import tempfile
import unittest
from contextlib import contextmanager
from pathlib import Path
from unittest.mock import Mock, patch

from tools.io.evidence_io import EvidenceError
from tools.rf import native_advertising as lab


class AdvertisingTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())) / "private"
        self.inputs = {
            "scene": "connect-failure",
            "candidate_manifest_sha256": "1" * 64,
            "opening_snapshot_sha256": "2" * 64,
            "image_sha256": "3" * 64,
            "profile_sha256": "4" * 64,
        }
        self.before = {
            "generation": 266,
            "manifest_sha256": "1" * 64,
            "snapshot_sha256": "2" * 64,
            "image_sha256": "3" * 64,
            "profile_sha256": "4" * 64,
            "records": 77,
            "evictions": 69,
            "disconnects": 133,
            "idle": True,
            "observation_enabled": False,
        }
        self.after = self.before | {"generation": 267, "snapshot_sha256": "5" * 64}
        self.closed = self.after | {
            "advertising": {
                "opening_generation": 266,
                "opening_snapshot_sha256": "2" * 64,
                "requested_ms": 10000,
                "observed_ms": 10010,
                "restarts": 0,
            }
        }
        self.record = {
            "version": 1,
            "generation": 266,
            "manifest": "1" * 64,
            "opening": "2" * 64,
            "binding": "6" * 64,
            "challenge": [1] * 16,
            "continuity": [2] * 32,
        }
        self.commands = []
        self.clock = 0.0
        self.enterContext(
            patch.object(lab.time, "monotonic", side_effect=lambda: self.clock)
        )
        self.enterContext(
            patch.object(
                lab.retirement,
                "observation_command",
                side_effect=lambda a, b, c, d, op, *args: [op, *args],
            )
        )
        self.enterContext(patch.object(lab.retirement, "_process", self.process))

    @contextmanager
    def process(self, private, command, name, **kwargs):
        self.commands.append(name)
        process = Mock(returncode=None)
        process.poll.return_value = None
        if name == "advertise":
            (private / "owner.private").write_text(json.dumps(self.record))
            self.clock = 0.10

        def wait(timeout):
            self.assertGreater(timeout, 0)
            if name == "advertise":
                self.clock = 10.10
                value = self.closed
            elif name == "retirement":
                self.assertEqual(self.commands, ["before", "advertise", "retirement"])
                value = lab._proof(self.before, self.after, command[-1])
            else:
                value = self.before if name == "before" else self.after
            (private / f"{name}.stdout").write_text(json.dumps(value))
            process.returncode = 0
            return 0

        process.wait.side_effect = wait
        yield process
        self.assertIsNotNone(process.returncode)

    def execute(self, action=None):
        def app(handoff):
            self.clock = 2
            if action:
                action(handoff)
            elif self.inputs["scene"] == "connect-failure":
                handoff("withdraw")
                self.assertEqual(self.commands[-1], "retirement")
                self.clock = 15
            return {"verdict": "passed"}

        return lab.run(None, None, None, self.inputs, self.root, Mock(), 100, app)[1]

    def test_withdraw_ack_follows_retirement_and_does_not_claim_a_connection(self):
        row = self.execute()
        self.assertEqual(self.commands, ["before", "advertise", "retirement", "after"])
        self.assertFalse(row["owner"]["connected"])
        self.assertEqual(row["after"], self.after)
        self.assertNotIn("challenge", json.dumps(row))
        for target, change in (
            (row["owner"], {"connected": True}),
            (row["owner"], {"witness_sha256": "d" * 64}),
            (row["after"], {"disconnects": 134}),
            (row["close"], {"records": 78}),
            (row["close"]["advertising"], {"connection": {}}),
            (row["close"]["advertising"], {"restarts": 1}),
            (row["retirement"], {"lease_expired": True}),
            (row["timing_ms"], {"boundary": 10000}),
            (row["timing_ms"], {"receipt": 9999}),
            (row, {"handoffs": []}),
        ):
            with (
                self.subTest(change=change),
                patch.dict(target, change),
                self.assertRaises(EvidenceError),
            ):
                lab.validate(self.inputs, row)

    def test_scan_receipt_must_arrive_while_advertising(self):
        self.inputs["scene"] = "scan"
        row = self.execute()
        self.assertEqual(row["handoffs"], [])
        self.assertEqual(row["timing_ms"]["receipt"], 2000)
        row["timing_ms"]["receipt"] = 11000
        with self.assertRaises(EvidenceError):
            lab.validate(self.inputs, row)

    def test_no_withdrawal_ack_after_early_exit_or_lost_window(self):
        def late(handoff):
            self.clock = 11
            handoff("withdraw")

        with self.assertRaises(TimeoutError):
            self.execute(late)
        self.assertNotIn("retirement", self.commands)

    def test_duplicate_withdrawal_is_not_a_second_close(self):
        def twice(handoff):
            handoff("withdraw")
            handoff("withdraw")

        with self.assertRaisesRegex(EvidenceError, "duplicate"):
            self.execute(twice)
        self.assertEqual(self.commands.count("retirement"), 1)

    def test_foreign_witness_prevents_app_handoff(self):
        self.record["generation"] = 265
        with self.assertRaises(EvidenceError):
            self.execute(lambda _: self.fail("foreign advertising owner"))
