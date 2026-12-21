"""Fixture-driven disconnects need matching approvals and distinct retired generations."""

import time
import unittest
from contextlib import contextmanager
from types import SimpleNamespace
from unittest.mock import Mock, patch

from tools.io.evidence_io import EvidenceError
from tools.rf import native_recovery as recovery


class RecoveryTests(unittest.TestCase):
    def setUp(self):
        self.inputs = {
            "scene": "recovery",
            "run_id": "test",
            "opening_snapshot_sha256": "1" * 64,
            "candidate_manifest_sha256": "2" * 64,
            "image_sha256": "3" * 64,
            "profile_sha256": "4" * 64,
            "profile_bin_sha256": "5" * 64,
        }
        self.plan = SimpleNamespace(
            cycles=3, actions=["drop", "resume", "drop", "resume", "drop"]
        )
        self.peers = []
        self.openings = []
        self.guard = Mock()
        self.enterContext(patch.object(recovery.native, "_native", self.child))
        self.enterContext(
            patch.object(
                recovery.native,
                "NativePeer",
                side_effect=lambda child, *a, **kw: child.peer,
            )
        )

    @contextmanager
    def child(self, *args, snapshot, end_link):
        self.assertTrue(end_link)
        if self.peers:
            self.peers[-1].require_exit.assert_called_once()
        n = len(self.peers)
        self.openings.append(snapshot)
        link = {
            "generation": 50 + n,
            "mtu": 23,
            "database_epoch": 50 + n,
            "binding_sha256": f"{20 + n:064x}",
        }
        close = {
            "generation": 51 + n,
            "snapshot_sha256": f"{30 + n:064x}",
            "records": 9,
            "disconnects": 25 + n,
            "evictions": 1,
            "idle": True,
            "observation_enabled": False,
            "manifest_sha256": "2" * 64,
            "image_sha256": "3" * 64,
            "profile_sha256": "4" * 64,
            "profile_bin_sha256": "5" * 64,
            "advertising": {
                "opening_generation": 50 + n,
                "opening_snapshot_sha256": snapshot,
                "requested_ms": 60000,
                "observed_ms": 1750,
                "restarts": 0,
                "connection": link | {"mtu": 185},
            },
        }
        if n == 1 and getattr(self, "repeat_binding", False):
            link["binding_sha256"] = f"{20:064x}"
        if n == 1 and getattr(self, "wrong_history", False):
            close["disconnects"] += 1
        peer = Mock(pending=b"")
        peer.child.poll.return_value = None
        peer._receive.side_effect = [{"event": "connected", "connection": link}, close]
        self.peers.append(peer)
        child = peer.child
        child.peer = peer
        yield child

    def exercise(self, actions):
        def execute(handoff):
            for action in actions:
                handoff(action)
            return {"verdict": "passed"}

        return recovery.run(
            None,
            None,
            None,
            self.inputs,
            self.plan,
            None,
            self.guard,
            time.monotonic() + 15,
            execute,
        )[1]

    def test_approval_follows_the_read_and_the_next_window_uses_the_new_snapshot(self):
        facts = self.exercise(self.plan.actions)
        self.assertEqual(self.openings, ["1" * 64, f"{30:064x}", f"{31:064x}"])
        self.assertEqual(facts["after"]["disconnects"], 27)
        for index, peer in enumerate(self.peers):
            peer._send.assert_called_once()
            self.assertEqual(
                peer._send.call_args.args[0],
                {"op": "end-link", "binding_sha256": f"{20 + index:064x}"},
            )
            peer.require_exit.assert_called_once()
        first, second, _ = facts["cycles"]
        for target, change in (
            (facts, {"cycles": facts["cycles"][:-1]}),
            (facts, {"handoffs": self.plan.actions[:-1]}),
            (second, {"approval_sha256": first["approval_sha256"]}),
            (second["close"], {"disconnects": 25}),
            (second["close"], {"records": 10}),
            (second["connected"]["connection"], {"generation": True}),
            (second["close"]["advertising"], {"restarts": 1}),
            (second["close"]["advertising"], {"opening_snapshot_sha256": "1" * 64}),
            (
                second["close"]["advertising"]["connection"],
                {"binding_sha256": "a" * 64},
            ),
        ):
            with (
                self.subTest(change=list(change)),
                patch.dict(target, change),
                self.assertRaises(EvidenceError),
            ):
                recovery.validate(self.plan, self.inputs, facts)

    def test_loss_before_approval_does_not_authorize_a_disconnect(self):
        self.guard.side_effect = [None, None, RuntimeError("lost")]
        with self.assertRaisesRegex(RuntimeError, "lost"):
            self.exercise(self.plan.actions)
        self.peers[0]._send.assert_not_called()
        self.assertEqual(self.inputs["completed_handoffs"], [])

    def test_repeated_binding_stops_before_second_approval(self):
        self.repeat_binding = True
        with self.assertRaisesRegex(EvidenceError, "reused recovery binding"):
            self.exercise(self.plan.actions)
        self.assertEqual(len(self.peers), 2)
        self.peers[1]._send.assert_not_called()
        self.assertEqual(self.inputs["closed_cycles"], 1)

    def test_wrong_disconnect_delta_stops_before_third_window(self):
        self.wrong_history = True
        with self.assertRaises(EvidenceError):
            self.exercise(self.plan.actions)
        self.assertEqual(len(self.peers), 2)
        self.peers[1]._send.assert_called_once()
        self.assertEqual(self.inputs["closed_cycles"], 1)

    def test_no_second_drop_before_resume(self):
        with self.assertRaises(EvidenceError):
            self.exercise(["drop", "drop"])
        self.assertEqual(len(self.peers), 1)
        self.peers[0]._send.assert_called_once()
        self.assertEqual(self.inputs["closed_cycles"], 1)

    def test_ten_cycle_receipt_must_contain_ten_unique_links(self):
        self.plan.cycles = 10
        self.plan.actions = ["drop", "resume"] * 9 + ["drop"]
        facts = self.exercise(self.plan.actions)
        self.assertEqual(facts["after"]["generation"], 60)
        self.assertEqual(len(self.peers), 10)
        facts["cycles"][9] = facts["cycles"][0]
        with self.assertRaises(EvidenceError):
            recovery.validate(self.plan, self.inputs, facts)
