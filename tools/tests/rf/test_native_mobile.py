"""Native mobile probes exercise the ordinary App plan under a distinct DK lease."""

import json
import tempfile
import time
import unittest
import uuid
from contextlib import redirect_stderr
from copy import deepcopy
from io import StringIO
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from nrfix.profile import multifunction_profile

from tools.io.evidence_io import EvidenceError, strict_json
from tools.rf import native_mobile as mobile
from tools.rf import probe


class NativeMobileTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.profile = multifunction_profile("a")
        self.inputs = {
            "platform": "android",
            "surface": "flutter",
            "scene": "notification",
            "run_id": str(uuid.uuid4()),
            "device": "phone",
            "app_id": "test.host",
            "candidate_manifest_sha256": "1" * 64,
            "image_sha256": "2" * 64,
            "profile_sha256": "3" * 64,
            "profile_bin_sha256": "4" * 64,
            "opening_snapshot_sha256": "5" * 64,
        }

    def plan(self, scene):
        self.inputs["scene"] = scene
        return mobile.MobilePlan(self.inputs, self.profile, self.root)

    def test_native_parameters_never_change_the_default_or_authorize_a_second_dk(self):
        common = [
            "--device",
            "phone",
            "--app",
            "host.app",
            "--app-tree-sha256",
            "a" * 64,
            "--output",
            str(self.root),
            "--authorize-install",
            "--authorize-fixture-start",
            "--dk-a-identity",
            "jlink:1",
        ]
        required = [
            "--scene",
            "notification",
            "--native",
            "cli",
            "1" * 64,
            "--frozen-host",
            "host",
            "2" * 64,
            "--image",
            "build",
            "3" * 64,
            "--snapshot",
            "4" * 64,
        ]
        for options in (
            ["--probe", "native"],
            ["--probe", "native", *required, "--dk-b-identity", "jlink:2"],
            ["--probe", "pair", "--dk-b-identity", "jlink:2", *required],
        ):
            with (
                self.subTest(options=options),
                redirect_stderr(StringIO()),
                self.assertRaises(SystemExit),
            ):
                probe._arguments("flutter", "ios", common + options)
        args = probe._arguments(
            "flutter", "ios", [*common, "--probe", "native", *required]
        )
        self.assertFalse(args.release_before_install)

    def test_six_mobile_hosts_share_the_canonical_profile_and_handoffs(self):
        for platform in ("android", "ios"):
            for surface in ("rn", "flutter", "tauri"):
                self.inputs.update(platform=platform, surface=surface)
                for scene in mobile.SCENES:
                    with self.subTest(surface=surface, platform=platform, scene=scene):
                        plan = self.plan(scene)
                        self.assertEqual(
                            [
                                s["action"]
                                for s in plan.document["steps"]
                                if s["op"] == "handoff"
                            ],
                            plan.actions,
                        )
                        self.assertIn(
                            self.profile.local_name, json.dumps(plan.document)
                        )
                        if plan.peer_free or plan.reconnect:
                            self.assertIsNone(plan.role)
                            self.assertIn(
                                self.profile.service_uuid, json.dumps(plan.document)
                            )
                        else:
                            self.assertIn(
                                self.profile.characteristic_for_role(plan.role).uuid,
                                json.dumps(plan.document),
                            )
                        self.assertEqual(plan.document["run_id"], self.inputs["run_id"])
                        self.assertTrue(plan.document["sequenced_handoffs"])

    def handoffs(self, scene):
        peer = Mock()
        peer._receive.return_value = {"event": "connected"}
        return mobile.Handoffs(self.plan(scene), peer, Mock(), time.monotonic() + 4)

    def test_app_only_io_requires_one_connection_and_no_invented_fixture_operations(
        self,
    ):
        for scene in probe.NATIVE_APP_IO:
            with self.subTest(scene=scene):
                steps = self.handoffs(scene)
                steps.peer.publications = []
                steps.peer.terminals = []
                steps.peer.finish_session.return_value = self.closed()
                row = steps.finish(self.inputs)
                steps.peer._receive.assert_called_once_with(steps.end)
                steps.peer.arm_operation.assert_not_called()
                steps.peer.publish.assert_not_called()
                self.assertEqual(
                    mobile.verify_fixture(steps.plan, self.inputs, row)["generation"],
                    13,
                )
                for change in (
                    {"handoffs": ["publish"]},
                    {"ticket": {}},
                    {"publications": [{}]},
                    {"terminals": [{}]},
                ):
                    with patch.dict(row, change), self.assertRaises(EvidenceError):
                        mobile.verify_fixture(steps.plan, self.inputs, row)
                wrong = self.handoffs(scene)
                wrong.peer._receive.return_value = {"event": "finished"}
                with self.assertRaises(EvidenceError):
                    wrong.finish(self.inputs)
                wrong.peer.finish_session.assert_not_called()

    def test_app_only_close_requires_a_pinned_opening_and_consistent_generation(self):
        def end(inputs, close):
            child = Mock()
            child.wait.return_value = 0
            with patch.object(mobile.native.os, "set_blocking"):
                peer = mobile.native.NativePeer(child, self.profile, "session", "io")
            peer._send = Mock()
            peer._receive = Mock(side_effect=[{"event": "finished"}, close])
            peer._read = Mock(return_value=b"")
            result = peer.finish_session(inputs)
            child.wait.assert_called_once()
            return result

        close = self.closed()
        self.assertEqual(end(self.inputs, close), close)
        with self.assertRaisesRegex(
            EvidenceError, "missing native operation generation"
        ):
            end(
                {
                    k: v
                    for k, v in self.inputs.items()
                    if k != "opening_snapshot_sha256"
                },
                close,
            )
        adv = close["advertising"]
        for target, change in (
            (adv, {"opening_generation": True}),
            (adv, {"opening_generation": 14}),
            (adv, {"opening_snapshot_sha256": "a" * 64}),
            (adv["connection"], {"generation": 14}),
            (adv["connection"], {"database_epoch": 14}),
            (close, {"generation": 14}),
        ):
            with (
                self.subTest(change=change),
                patch.dict(target, change),
                self.assertRaises(EvidenceError),
            ):
                end(self.inputs, close)

    def test_background_replay_preserves_verified_verdict_and_measured_dwell(self):
        plan = self.plan("background")
        receipt = {
            "verdict": "passed",
            "observations": {},
            "steps": [
                {"step": step, "op": step["op"], "observed": {}}
                for step in plan.document["steps"]
            ],
        }
        away = next(row for row in receipt["steps"] if row["op"] == "background")
        away["observed"]["background"] = f"not-foreground for={away['step']['for']}s"

        def observed(phases):
            plan._require_dwell(phases["away"])
            return []

        with (
            patch.object(mobile, "require_plan_receipt"),
            patch.object(mobile, "decode_projection", return_value={}),
            patch.object(plan, "_observations", side_effect=observed),
            patch.object(plan, "_assert_fact"),
        ):
            self.assertEqual(plan.verify_app(receipt), ([], {}))
            away["observed"]["background"] = "not-foreground for=0.10s"
            with self.assertRaisesRegex(RuntimeError, "the App was away"):
                plan.verify_app(receipt)
            receipt["verdict"] = "failed"
            with self.assertRaisesRegex(RuntimeError, "phase did not pass"):
                plan.verify_app(receipt)

    def test_lifecycle_publications_consume_connected_once(self):
        for scene, count in (("background", 2), ("disconnect", 1)):
            steps = self.handoffs(scene)
            self.assertEqual(steps.plan.actions, ["publish"] * count)
            for _ in range(count):
                steps("publish")
            steps.peer._receive.assert_called_once_with(steps.end)
            self.assertEqual(steps.peer.publish.call_count, count)
            with self.assertRaises(EvidenceError):
                steps("publish")

    def test_held_read_uses_the_original_captured_ticket(self):
        steps = self.handoffs("cancellation")
        steps.peer.arm_operation.return_value = {"sequence": 1}
        steps("hold-arm")
        steps.peer.arm_operation.assert_called_once_with(
            "read",
            "read-write",
            self.profile.characteristic_for_role("read-write").initial_value,
            b"",
            steps.end,
        )
        steps("hold-verify")
        steps("hold-release")
        steps.peer.held.assert_called_once_with(steps.ticket, steps.end)
        steps.peer.finish.assert_called_once_with(steps.ticket, False, steps.end)
        self.assertEqual(steps.guard.call_count, 6)
        with self.assertRaises(EvidenceError):
            steps("hold-release")
        with self.assertRaises(EvidenceError):
            steps.finish(self.inputs)
        steps.peer.finish.assert_called_once()

    def test_rejections_wait_for_capture_and_use_profile_values(self):
        for scene, operation, role, before, requested in (
            ("write-reject", "write", "read-write", b"\0", b"7"),
            ("ccc-enable-reject", "ccc", "updates", bytes(2), b"\x01\0"),
            ("ccc-disable-reject", "ccc", "updates", b"\x01\0", bytes(2)),
        ):
            with self.subTest(scene=scene):
                steps = self.handoffs(scene)
                for action in steps.plan.actions:
                    steps(action)
                steps.peer.arm_operation.assert_called_once_with(
                    operation, role, before, requested, steps.end
                )
                steps.peer.held.assert_called_once_with(steps.ticket, steps.end)
                steps.peer.finish.assert_called_once_with(steps.ticket, True, steps.end)
                self.assertEqual(
                    steps.peer._receive.call_count, int(scene == "ccc-disable-reject")
                )
                self.assertEqual(
                    steps.peer.publish.call_count, steps.plan.actions.count("publish")
                )

    def test_rejection_never_releases_after_lost_capture_or_authority(self):
        for missing in (True, False):
            steps = self.handoffs("ccc-enable-reject")
            steps("hold-arm")
            if missing:
                steps.peer.held.side_effect = RuntimeError("lost")
            else:
                steps.guard.side_effect = [None, RuntimeError("lost")]
            with self.assertRaisesRegex(RuntimeError, "lost"):
                steps("hold-reject")
            steps.peer.finish.assert_not_called()
            with self.assertRaises(EvidenceError):
                steps("hold-reject")
            steps.peer.publish.assert_not_called()

    def test_missing_or_reordered_marker_and_lost_authority_never_release(self):
        for action in ("hold-verify", "hold-release", "publish"):
            steps = self.handoffs("cancellation")
            with self.assertRaises(EvidenceError):
                steps(action)
            with self.assertRaises(EvidenceError):
                steps("hold-arm")
            steps.peer.arm_operation.assert_not_called()
            steps.peer.finish.assert_not_called()
        steps = self.handoffs("cancellation")
        steps("hold-arm")
        with self.assertRaises(EvidenceError):
            steps.finish(self.inputs)
        steps("hold-verify")
        steps.guard.side_effect = RuntimeError("retired")
        with self.assertRaisesRegex(RuntimeError, "retired"):
            steps("hold-release")
        steps.peer.finish.assert_not_called()

    def test_publishing_is_single_use_after_connection_even_if_the_reply_is_lost(self):
        steps = self.handoffs("indication")
        steps.peer.publish.side_effect = TimeoutError
        with self.assertRaises(TimeoutError):
            steps("publish")
        with self.assertRaises(EvidenceError):
            steps("publish")
        steps.peer.publish.assert_called_once_with("indications", steps.end)
        steps = self.handoffs("notification")
        steps.peer._receive.return_value = {"event": "finished"}
        with self.assertRaises(EvidenceError):
            steps("publish")
        steps.peer.publish.assert_not_called()

    def test_inventory_can_be_replayed_and_rejects_extra_files(self):
        result = {"scope": mobile.SCOPE, "status": "failed"}
        probe._seal(self.root, result)
        self.assertEqual(
            probe.inventory(self.root),
            strict_json((self.root / "manifest.json").read_bytes()),
        )
        (self.root / "unexpected").touch()
        with self.assertRaises(EvidenceError):
            probe.inventory(self.root)

    def test_cli_deferred_rejection_after_publish_preserves_link_and_waits_for_release(
        self,
    ):
        with patch.object(mobile.native.os, "set_blocking"):
            peer = mobile.native.NativePeer(
                Mock(), self.profile, "host", "gatt", deferred_ms=15000
            )
        # The first notification already consumed Connected and advanced the database.
        peer.generation = 13
        peer.publications = [{"status_sha256": "8" * 64}]
        peer._send = Mock()
        peer._receive = Mock(
            side_effect=[
                {"event": "armed", "sequence": 1},
                {"event": "held", "sequence": 1, "ticket_sha256": "a" * 64},
            ]
        )
        deadline = time.monotonic() + 10
        ticket = peer.arm_operation("ccc", "updates", b"\x01\0", bytes(2), deadline)
        peer._send.assert_called_once_with(
            {
                "op": "fault",
                "operation": "ccc",
                "role": "updates",
                "decision": "reject",
                "defer": True,
                "before": "0100",
                "requested": "0000",
                "arm_ms": 5000,
                "hold_ms": 15000,
            },
            deadline,
        )
        peer.held(ticket, deadline)
        peer._send.assert_called_once()
        with self.assertRaises(EvidenceError):
            peer.finish(ticket, False, deadline)
        peer._send.assert_called_once()
        peer._receipt = Mock(
            return_value=ticket
            | {
                "status_sha256": "f" * 64,
                "generation": 13,
                "database_epoch": 14,
                "att_code": 14,
                "outcome": "rejected",
            }
        )
        self.assertEqual(peer.finish(ticket, True, deadline), "f" * 64)
        peer._send.assert_called_with(
            {"op": "release", "ticket_sha256": "a" * 64}, deadline
        )
        self.assertEqual(peer._send.call_count, 2)

    def test_matrix_requires_continuity_and_distinct_hosts_runs_and_operations(self):
        cases = [
            (p, s, n)
            for p in ("ios", "android")
            for s in ("rn", "tauri", "flutter")
            for n in probe.NATIVE_BASE
        ]
        rows = []
        runs = []
        for i, (platform, surface, scene) in enumerate(cases):
            case = {"platform": platform, "surface": surface, "scene": scene}
            runs.append(
                case | {"directory": str(i), "manifest_sha256": f"{100 + i:064x}"}
            )
            rows.append(
                (
                    case | {"generation": 2 * i + 1, "closed": 2 * i + 3},
                    {
                        "device": platform,
                        "app_id": surface,
                        "session_id": str(uuid.uuid4()),
                        "run_id": str(uuid.uuid4()),
                        "app_tree_sha256": "a" * 64,
                        "apk_sha256": "b" * 64,
                    },
                    [{"status_sha256": f"{200 + i:064x}"}],
                )
            )
        edges = [{"file": f"edge-{i}", "sha256": f"{300 + i:064x}"} for i in range(19)]
        index = {
            "scope": "nrfix-native-mobile-matrix-v1",
            "runs": runs,
            "boundaries": edges,
            "worker_sha256": "c" * 64,
        }
        args = SimpleNamespace(directory=self.root, index=self.root / "index.json")

        def replay(item):
            i = int(item.directory.name)
            self.assertEqual(
                item.swd[:4],
                [
                    self.root / edges[i]["file"],
                    edges[i]["sha256"],
                    self.root / edges[i + 1]["file"],
                    edges[i + 1]["sha256"],
                ],
            )
            return rows[i]

        self.enterContext(patch.object(mobile, "_verified", side_effect=replay))

        def verify():
            args.index.write_text(json.dumps(index))
            args.pin = mobile.sha256_file(args.index)
            return mobile.verify_matrix(args)

        self.assertEqual(verify()["runs"], 18)
        with (
            patch.dict(index, scope="nrfix-native-mobile-matrix-v2"),
            self.assertRaisesRegex(EvidenceError, "incomplete"),
        ):
            verify()
        rows[1][2].append(rows[0][2][0].copy())
        with self.assertRaisesRegex(EvidenceError, "reused native receipt"):
            verify()
        rows[1][2].pop()
        for obj, change in (
            (index, {"runs": runs[:-1]}),
            (edges[1], {"sha256": edges[0]["sha256"]}),
            (runs[0], {"directory": "../other"}),
            (runs[1], {"scene": runs[0]["scene"]}),
            (rows[1][0], {"generation": 7}),
            (rows[1][1], {"device": "other"}),
            (rows[1][1], {"run_id": rows[0][1]["session_id"]}),
            (rows[1][1], {"app_tree_sha256": "d" * 64}),
            (rows[1][2][0], rows[0][2][0]),
        ):
            with (
                self.subTest(keys=list(change)),
                patch.dict(obj, change),
                self.assertRaises(EvidenceError),
            ):
                verify()

    def test_failed_cleanup_seals_a_failure_and_cannot_publish_a_pass(self):
        args = SimpleNamespace(
            output=self.root / "failed",
            surface="rn",
            platform="ios",
            scene="notification",
        )
        with (
            patch.object(mobile, "_execute", side_effect=RuntimeError("private")),
            redirect_stderr(StringIO()),
        ):
            self.assertEqual(mobile.run_cli(args), 1)
        result = json.loads((args.output / "result.json").read_bytes())
        self.assertEqual(result["errors"], "RuntimeError")
        self.assertEqual(result["status"], "failed")
        self.assertNotIn("private", str(result))
        self.assertTrue((args.output / "manifest.json").is_file())
        with self.assertRaises(FileExistsError):
            mobile.run_cli(args)

    def test_rejected_disable_binds_both_publications_and_the_intermediate_epoch(self):
        plan = self.plan("ccc-disable-reject")
        ticket = {
            "role": plan.role,
            "operation": "ccc",
            "sequence": 1,
            "after": "0100",
            "ticket_sha256": "a" * 64,
        }
        terminal = ticket | {
            "generation": 13,
            "database_epoch": 14,
            "att_code": 14,
            "outcome": "rejected",
            "status_sha256": "b" * 64,
        }
        pubs = [
            {
                "role": plan.role,
                "generation": 13,
                "sequence": seq,
                "database_before": 12 + seq,
                "database_after": 13 + seq,
                "status_sha256": pin * 64,
                "delivery": "notify",
                "value": self.profile.notification_value.hex(),
                "transmission": {
                    "pdu_sequence": seq,
                    "observation": seq,
                    "pdu_ms": 100 * seq,
                    "completed_ms": 100 * seq + 10,
                },
            }
            for seq, pin in ((1, "c"), (2, "d"))
        ]
        close = self.closed()
        close["advertising"]["connection"]["database_epoch"] = 15
        facts = {
            "ticket": ticket | {"before": "0100", "requested": "0000"},
            "terminals": [terminal],
            "publications": pubs,
            "handoffs": list(plan.actions),
            "close": close,
        }
        self.assertEqual(
            mobile.verify_fixture(plan, self.inputs, facts)["generation"], 13
        )
        for obj, change in (
            (facts["ticket"], {"before": "0000"}),
            (facts["ticket"], {"requested": "0100"}),
            (terminal, {"database_epoch": 13}),
            (terminal, {"database_epoch": 15}),
            (terminal, {"after": "0000"}),
            (terminal, {"outcome": "hold-expired"}),
            (terminal, {"att_code": 0}),
            (pubs[1], {"status_sha256": terminal["status_sha256"]}),
            (pubs[1]["transmission"], {"pdu_sequence": 1}),
            (pubs[1]["transmission"], {"pdu_ms": 105}),
            (pubs[0]["transmission"], {"observation": 2}),
            (facts, {"publications": pubs[:1]}),
            (facts, {"handoffs": sorted(plan.actions)}),
        ):
            with (
                self.subTest(change=change),
                patch.dict(obj, change),
                self.assertRaises(EvidenceError),
            ):
                mobile.verify_fixture(plan, self.inputs, facts)

    def test_binding_requires_the_same_ticket_and_exact_idle_transition(self):
        plan = self.plan("cancellation")
        ticket = {
            "ticket_sha256": "7" * 64,
            "role": plan.role,
            "after": plan.before.hex(),
            "sequence": 1,
            "operation": "read",
        }
        terminal = ticket | {
            "status_sha256": "6" * 64,
            "generation": 13,
            "database_epoch": 13,
            "att_code": 0,
            "outcome": "read-completed",
        }
        close = self.closed()
        facts = {
            "handoffs": list(plan.actions),
            "ticket": ticket,
            "terminals": [terminal],
            "publications": [],
            "close": close,
        }
        self.assertEqual(
            mobile.verify_fixture(plan, self.inputs, facts)["generation"], 13
        )
        self.check_ticket_drift(plan, facts, ticket, terminal, close)

    def closed(self):
        return {
            "generation": 15,
            "disconnects": 7,
            "records": 2,
            "evictions": 0,
            "idle": True,
            "observation_enabled": False,
            "manifest_sha256": "1" * 64,
            "image_sha256": "2" * 64,
            "profile_sha256": "3" * 64,
            "profile_bin_sha256": "4" * 64,
            "snapshot_sha256": "8" * 64,
            "advertising": {
                "opening_generation": 13,
                "requested_ms": 60000,
                "observed_ms": 2300,
                "restarts": 1,
                "opening_snapshot_sha256": "5" * 64,
                "connection": {
                    "generation": 13,
                    "database_epoch": 13,
                    "mtu": 23,
                    "binding_sha256": "9" * 64,
                },
            },
        }

    def check_ticket_drift(self, plan, facts, ticket, terminal, close):
        for obj, change in (
            (ticket, {"ticket_sha256": "b" * 64}),
            (terminal, {"sequence": True}),
            (terminal, {"after": "ff"}),
            (terminal, {"status_sha256": "7" * 64}),
            (close, {"generation": 16}),
            (close, {"idle": False}),
            (close["advertising"], {"restarts": 2}),
            (facts, {"publications": [{}]}),
            (facts, {"terminals": [terminal, deepcopy(terminal)]}),
            (facts, {"handoffs": plan.actions[:-1]}),
        ):
            with (
                self.subTest(change=change),
                patch.dict(obj, change),
                self.assertRaises(EvidenceError),
            ):
                mobile.verify_fixture(plan, self.inputs, facts)
