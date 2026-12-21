"""Two witnessed, sequential CLI owners under one mobile session. No radios."""

import json
import tempfile
import unittest
from contextlib import contextmanager
from pathlib import Path
from unittest.mock import Mock, patch

from tools.io.evidence_io import EvidenceError
from tools.rf import native_reconnect as reconnect


class ReconnectTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())) / "lab"
        self.inputs = {
            "scene": "cancel-connect",
            "candidate_manifest_sha256": "1" * 64,
            "opening_snapshot_sha256": "2" * 64,
            "image_sha256": "3" * 64,
            "profile_sha256": "4" * 64,
        }
        self.current = {
            "generation": 278,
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
        self.clock = 1.0
        self.running = False
        self.commands = []
        self.guard = Mock()
        self.enterContext(
            patch.object(reconnect.time, "monotonic", side_effect=lambda: self.clock)
        )
        self.enterContext(
            patch.object(
                reconnect.time,
                "monotonic_ns",
                side_effect=lambda: int(self.clock * 1e9),
            )
        )
        self.enterContext(
            patch.object(
                reconnect.retirement,
                "observation_command",
                side_effect=lambda a, b, c, d, action, *args: [action, *args],
            )
        )
        self.enterContext(patch.object(reconnect.retirement, "_process", self.process))

    def complete(self, folder, connected, index):
        record = {
            "generation": self.current["generation"],
            "version": 1,
            "opening": self.current["snapshot_sha256"],
            "manifest": "1" * 64,
            "binding": str(5 + index) * 64,
            "continuity": [2] * 32,
            "challenge": [index + 1] * 16,
        }
        if connected:
            record["connected"] = True
        (folder / "owner.private").write_text(json.dumps(record))

    @contextmanager
    def process(self, folder, command, name, **kwargs):
        self.assertFalse(self.running)
        self.running = True
        self.commands.append(name)
        child = Mock(returncode=None)
        child.poll.return_value = None
        connected = name == "serve-once"
        index = int(folder.name == "resumed")
        if name in ("advertise", "serve-once"):
            self.assertEqual(
                command[command.index("--expect-snapshot") + 1],
                self.current["snapshot_sha256"],
            )
            (folder / "owner.private").touch()
            if not connected or self.inputs["scene"] == "auto-connect":
                self.complete(folder, connected, index)
            self.clock += 0.1

        def wait(timeout):
            self.assertGreater(timeout, 0)
            self.running = False
            if connected and index and getattr(self, "resume_timeout", False):
                child.returncode = 1
                return child.returncode
            child.returncode = 0
            if name in ("advertise", "serve-once"):
                if connected and self.inputs["scene"] == "inventory-adopt":
                    self.complete(folder, True, index)
                generation = self.current["generation"]
                self.previous = self.current
                self.current = self.current | {
                    "generation": generation + 1 + int(connected),
                    "snapshot_sha256": str(7 + index) * 64,
                    "disconnects": self.current["disconnects"] + int(connected),
                }
                cycle = {
                    "opening_generation": generation,
                    "opening_snapshot_sha256": self.previous["snapshot_sha256"],
                    "requested_ms": 45000 if connected else 10000,
                    "observed_ms": 300 if connected else 10010,
                    "restarts": int(connected),
                }
                if connected:
                    cycle["connection"] = {
                        "generation": generation,
                        "database_epoch": generation,
                        "mtu": 185,
                        "binding_sha256": str(5 + index) * 64,
                    }
                value = self.current | {"advertising": cycle}
                self.clock += 0.5 if connected else 10.1
            elif name == "retirement":
                value = {
                    "scope": "nrfix-advertising-retirement-v1",
                    "witness_sha256": command[-1],
                    "opening_generation": self.previous["generation"],
                    "opening_snapshot_sha256": self.previous["snapshot_sha256"],
                    "lease_expired": False,
                    "final_inspection": self.current,
                }
                if self.current["disconnects"] > self.previous["disconnects"]:
                    value.update(scope="nrfix-connected-retirement-v1", restarts=1)
            else:
                value = self.current
                if name == "middle" and getattr(self, "drift", False):
                    value = value | {"generation": 999}
            (folder / f"{name}.stdout").write_text(json.dumps(value))
            return 0

        child.wait.side_effect = wait
        try:
            yield child
        finally:
            self.running = False

    def run_scene(self, scene, callback=None):
        self.inputs["scene"] = scene

        def app(handoff):
            if callback:
                callback(handoff)
            else:
                if scene != "inventory-adopt":
                    handoff("withdraw")
                    self.assertEqual(self.commands[-1], "retirement")
                handoff("resume")
                self.clock += 3.1
            return {"verdict": "passed"}

        return reconnect.run(
            None, None, None, self.inputs, self.root, self.guard, 100, app
        )[1]

    def test_standing_request_links_on_the_second_window_only(self):
        row = self.run_scene("auto-connect")
        self.assertEqual(
            self.commands,
            [
                "before",
                "advertise",
                "retirement",
                "middle",
                "serve-once",
                "retirement",
                "after",
            ],
        )
        self.assertEqual(row["after"]["generation"], 281)
        self.assertEqual(row["after"]["disconnects"], 134)
        first, second = row["windows"]
        for target, change in (
            (row, {"handoffs": ["resume", "withdraw"]}),
            (row, {"windows": [first, first]}),
            (row["after"], {"records": 78}),
            (second["before"], {"generation": 278}),
            (second["owner"], {"connected": False}),
            (second["owner"], {"binding_sha256": "9" * 64}),
            (second["timing_ms"], {"start": 0}),
            (first["timing_ms"], {"boundary": 10000}),
            (second["retirement"], {"lease_expired": True}),
            (second["close"]["advertising"], {"restarts": 0}),
        ):
            with (
                self.subTest(change=list(change)),
                patch.dict(target, change),
                self.assertRaises(EvidenceError),
            ):
                reconnect.validate(self.inputs, row)

    def test_app_close_does_not_prove_the_resumed_peer_disconnected(self):
        self.resume_timeout = True
        with self.assertRaisesRegex(EvidenceError, "native window did not close"):
            self.run_scene("auto-connect")
        # Preserve the original witness for read-only retirement. No new owner or
        # speculative inspection is allowed while the board lease may still be live.
        self.assertEqual(self.commands[-1], "serve-once")
        self.assertEqual(self.commands.count("retirement"), 1)
        witness = self.root / "resumed" / "owner.private"
        self.assertTrue(json.loads(witness.read_bytes())["connected"])
        self.assertFalse(self.running)

    def test_inventory_reconnects_without_an_advertising_only_window(self):
        row = self.run_scene("inventory-adopt")
        self.assertEqual(row["handoffs"], ["resume"])
        self.assertEqual(self.commands.count("serve-once"), 2)
        self.assertEqual(row["after"]["disconnects"], 135)
        self.assertEqual(row["after"]["generation"], 282)
        first, second = row["windows"]
        pin = first["owner"]["witness_sha256"]
        with (
            patch.dict(second["owner"], witness_sha256=pin),
            patch.dict(second["retirement"], witness_sha256=pin),
            self.assertRaisesRegex(EvidenceError, "reused native receipt"),
        ):
            reconnect.validate(self.inputs, row)

    def test_cancelled_request_cannot_leave_an_unobserved_link(self):
        row = self.run_scene("cancel-connect")
        self.assertEqual(row["after"]["disconnects"], 133)
        self.assertEqual(row["after"]["generation"], 280)
        with (
            patch.dict(row["windows"][1]["close"], disconnects=134),
            self.assertRaises(EvidenceError),
        ):
            reconnect.validate(self.inputs, row)

    def test_changed_intermediate_snapshot_stops_before_second_open(self):
        self.drift = True
        with self.assertRaises(EvidenceError):
            self.run_scene("auto-connect")
        self.assertNotIn("serve-once", self.commands)
        self.assertFalse(self.running)

    def test_duplicate_withdraw_cannot_start_another_window(self):
        def twice(handoff):
            handoff("withdraw")
            handoff("withdraw")

        with self.assertRaises(EvidenceError):
            self.run_scene("auto-connect", twice)
        self.assertEqual(self.commands, ["before", "advertise", "retirement"])
