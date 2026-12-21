"""Offline checks of the macOS peer-loss evidence contract."""

from __future__ import annotations

import tempfile
import unittest
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import ANY, call, patch

from nrfix import profile

from tools.desktop import peer_loss


class PeerLossTests(unittest.TestCase):
    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.coordination = Path(directory.name)
        for action in ("subscription-enabled", "connected"):
            (self.coordination / action).write_text('{"run_id":"run"}')
        for name in ("value-applied", "fault-triggered", "recovery-ready"):
            (self.coordination / name).write_text("ready\n")
        self.plan = peer_loss.build_plan("run", 10)
        self.a, self.b = (
            profile.multifunction_profile("a"),
            profile.multifunction_profile("b"),
        )
        self.read = self.a.characteristic_for_role("read-only")
        payload = self.read.initial_value
        value = (
            f'char {self.read.uuid} read "{payload.decode()}" ({payload.hex(" ")})Read'
        )
        self.receipt = {
            "driver": "tauri",
            "run_id": "run",
            "scene": self.plan["scene"],
            "mode": "dashboard",
            "verdict": "passed",
            "failure": None,
            "steps": [
                {
                    "index": i,
                    "op": step["op"],
                    "step": step.copy(),
                    "ok": True,
                    "elapsed_ms": step.get("ms", 1),
                }
                for i, step in enumerate(self.plan["steps"])
            ],
            "observations": {
                "first_link": "connection 12",
                "second_link": "connection 17",
                "first_value": value,
                "lost": "12:45 PM link ended (unrequested): 12 — link lost",
                "surviving_link": "connection 17",
                "before_read": f"char {self.read.uuid} read Read",
                "surviving_value": value,
                "readback_link": "connection 17",
            },
            "resources": {
                "callbacks": 0,
                "connections": 0,
                "pending_io": 0,
                "peripherals": 0,
            },
        }

        for record in self.receipt["steps"]:
            step = record["step"]
            if step["op"] == "read" and step["id"] == "characteristic":
                record["observed"] = {
                    "texts": [self.receipt["observations"][step["as"]]]
                }

    def verify(self) -> None:
        peer_loss.verify(self.plan, self.receipt, self.coordination)

    def test_only_b_is_explicitly_disconnected_after_a_drops_and_b_is_read(
        self,
    ) -> None:
        self.verify()
        steps = self.plan["steps"]
        # The Dashboard gives an omitted wait timeout a single immediate observation.
        for step in steps:
            if step["op"] == "wait":
                self.assertGreater(step.get("timeout_ms", 0), 0)
        actions = [s.get("action") or s.get("as") or s.get("text") for s in steps]
        self.assertEqual(
            [
                a
                for a in actions
                if a
                in {
                    "Read",
                    "subscription-enabled",
                    "connected",
                    "lost",
                    "surviving_link",
                    "before_read",
                    "surviving_value",
                    "readback_link",
                    "Disconnect",
                }
            ],
            [
                "Read",
                "subscription-enabled",
                "connected",
                "lost",
                "surviving_link",
                "before_read",
                "Read",
                "surviving_value",
                "readback_link",
                "Disconnect",
            ],
        )

    def test_rejects_other_link_cached_value_or_unrequested_end_for_a_different_id(
        self,
    ) -> None:
        seen = self.receipt["observations"]
        for field, bad in (
            ("lost", "link ended (unrequested): 123"),
            ("lost", "disconnected: 12"),
            ("surviving_link", "connection 19"),
            ("readback_link", "connection 19"),
            ("before_read", seen["first_value"]),
            ("before_read", seen["before_read"].replace(" Read", " 00 Read")),
            ("surviving_value", seen["before_read"]),
            ("surviving_value", seen["first_value"].replace(")", " 00)")),
            (
                "first_value",
                seen["first_value"].replace(self.read.uuid, self.read.uuid + "0"),
            ),
        ):
            with (
                self.subTest(field=field),
                patch.dict(seen, {field: bad}),
                self.assertRaises(RuntimeError),
            ):
                self.verify()

    def test_rejects_mismatched_fixtures_and_forged_selectors(self) -> None:
        for other in (
            replace(self.b, local_name=self.b.local_name + "-other"),
            replace(self.b, service_uuid=self.a.service_uuid),
        ):
            with self.subTest(peer=other.local_name), self.assertRaises(ValueError):
                peer_loss.build_plan("run", 10, (self.a, other))
        for text in ("Connect", "Read", "Subscribe"):
            i = next(
                i
                for i, step in enumerate(self.plan["steps"])
                if step.get("text") == text
            )
            step = self.plan["steps"][i]
            with (
                self.subTest(text=text),
                patch.dict(step, within_text=step["within_text"] + "x"),
                patch.dict(self.receipt["steps"][i], step=step.copy()),
                self.assertRaises(RuntimeError),
            ):
                self.verify()

    def test_run_binds_both_plans_and_rechecks_receipts_after_the_window(self) -> None:
        window = self.coordination / "window"
        window.write_bytes(b"offline")
        a = SimpleNamespace(profile_plan=self.a, request_path=self.coordination / "a")
        b = SimpleNamespace(profile_plan=self.b, request_path=self.coordination / "b")
        with (
            patch.object(peer_loss, "PROJECT_ROOT", self.coordination),
            patch.object(peer_loss.desktop_session, "resolve_inputs"),
            patch.object(peer_loss.desktop_session, "mint", side_effect=[a, b]),
            patch.object(peer_loss, "build_plan", return_value=self.plan) as build,
            patch.object(
                peer_loss.multi_fixture, "MultiFixtureController"
            ) as controller,
            patch.object(peer_loss.fixture_session, "verify_receipt") as proof,
            patch.object(peer_loss.subprocess, "run") as run,
        ):
            pair = controller.return_value
            pair.owned = [
                SimpleNamespace(config=SimpleNamespace(name=name), pid=pid, pgid=pid)
                for name, pid in (("dk_a", 11), ("dk_b", 12))
            ]
            proof.side_effect = [None, None, None, RuntimeError("profile drift")]
            with self.assertRaisesRegex(RuntimeError, "profile drift"):
                peer_loss.run(window, 10)
        build.assert_called_once_with(ANY, 10, (self.a, self.b))
        run.assert_called_once()
        self.assertEqual(
            proof.call_args_list,
            [call(a, fixture_identity=(11, 11)), call(b, fixture_identity=(12, 12))]
            * 2,
        )
        pair.stop.assert_called_once_with()

    def test_subscribe_and_notification_use_the_frozen_profile(self) -> None:
        a = replace(self.a, notification_value=self.a.notification_value * 2)
        steps = peer_loss.build_plan("run", 0, (a, self.b))["steps"]
        subscribe = next(s for s in steps if s.get("text") == "Subscribe")
        self.assertEqual(
            subscribe["within_text"],
            a.characteristic_for_role("updates").uuid.split("-")[0],
        )
        self.assertIn(
            f": {a.notification_value.hex(' ')}", [s.get("contains") for s in steps]
        )

    def test_rejects_cached_value_in_raw_read_despite_empty_summary(self) -> None:
        before = next(
            r for r in self.receipt["steps"] if r["step"].get("as") == "before_read"
        )
        before["observed"]["texts"] = [self.receipt["observations"]["first_value"]]
        with self.assertRaises(RuntimeError):
            self.verify()

    def test_missing_marker_nonzero_shutdown_and_short_soak_fail(self) -> None:
        with (
            patch.dict(self.receipt["resources"], pending_io=1),
            self.assertRaises(RuntimeError),
        ):
            self.verify()
        sleep = next(s for s in self.receipt["steps"] if s["op"] == "sleep")
        with (
            patch.dict(sleep, elapsed_ms=1),
            self.assertRaisesRegex(RuntimeError, "dwell"),
        ):
            self.verify()
        (self.coordination / "recovery-ready").unlink()
        with self.assertRaisesRegex(RuntimeError, "recovery-ready"):
            self.verify()

    def test_foreign_or_incomplete_receipt_fails(self) -> None:
        for change in (
            {"run_id": "prior"},
            {"verdict": "failed"},
            {"resources": {}},
            {"steps": self.receipt["steps"][:-1]},
            {"steps": list(reversed(self.receipt["steps"]))},
        ):
            with patch.dict(self.receipt, change), self.assertRaises(RuntimeError):
                self.verify()

    def test_stale_fault_handoff_fails(self) -> None:
        (self.coordination / "connected").write_text('{"run_id":"prior"}')
        with self.assertRaisesRegex(RuntimeError, "another run"):
            self.verify()

    def test_bounded_soak_is_split_across_the_fault(self) -> None:
        for seconds in (-1, 301):
            with self.assertRaises(ValueError):
                peer_loss.build_plan("run", seconds)
        for seconds in (0, 1, 300):
            steps = peer_loss.build_plan("run", seconds)["steps"]
            drop = next(
                i for i, s in enumerate(steps) if s.get("action") == "connected"
            )
            for window in (steps[:drop], steps[drop:]):
                self.assertEqual(sum(s.get("ms", 0) for s in window), seconds * 500)
