"""Cross-check a retained RESOLVE result without any DK access."""

import hashlib
import io
import json
import subprocess
import tempfile
import time
import unittest
import uuid
from builtins import ExceptionGroup
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.io.evidence_io import EvidenceError
from tools.rf import apple_watchdog, candidate_replay, native_ack


class AckTests(unittest.TestCase):
    def setUp(self):
        self.profile = json.loads(
            (candidate_replay._PROFILES / "multifunction-rf-v2-a.json").read_bytes()
        )
        self.inputs = {
            "target": "write",
            "session_id": "test-session",
            "candidate_manifest_sha256": "1" * 64,
            "image_sha256": "2" * 64,
            "profile_sha256": "3" * 64,
            "profile_bin_sha256": "4" * 64,
            "opening_snapshot_sha256": "5" * 64,
        }
        before = {
            "generation": 3,
            "records": 0,
            "evictions": 0,
            "disconnects": 1,
            "idle": True,
            "observation_enabled": False,
            "manifest_sha256": "1" * 64,
            "image_sha256": "2" * 64,
            "profile_sha256": "3" * 64,
            "profile_bin_sha256": "4" * 64,
            "snapshot_sha256": "5" * 64,
        }
        after = before | {
            "generation": 5,
            "disconnects": 2,
            "snapshot_sha256": "6" * 64,
        }
        self.proof = {
            "scope": "nrfix-resolve-observation-v1",
            "manifest_sha256": "1" * 64,
            "opening_snapshot_sha256": "5" * 64,
            "binding_sha256": "7" * 64,
            "generation": 3,
            "database_epoch": 3,
            "sequence": 1,
            "ticket_sha256": "8" * 64,
            "status_sha256": "9" * 64,
            "arm_ms": 5000,
            "hold_ms": 15000,
            "role": "read-write",
            "operation": "write",
            "before": "00",
            "requested": "530c",
            "after": "530c",
            "decision": "commit",
            "winner": "commit",
            "outcome": "committed",
            "captured": True,
            "callback": "returned",
            "att_code": 0,
            "response": "tx-completed",
            "infrastructure": "none",
            "retired": True,
            "rearmable": True,
            "references_zero": True,
            "restarts": 1,
        }
        self.row = {
            "scope": "nrfix-live-ack-v1",
            "target": "write",
            "session_id": "test-session",
            "before": before,
            "after": after,
            "reacquired": after.copy(),
            "ticket_sha256": "8" * 64,
            "arm_count": 1,
            "resolve_count": 1,
            "close_count": 0,
            "discarded_ack": True,
            "exception": "Unconfirmed",
            "cause": "Timeout",
            "pending": "NotIdle",
            "consumed": True,
            "proof": self.proof,
        }

    def check(self):
        return native_ack.validate(self.row, self.inputs, self.profile)

    def test_offline_verification_requires_the_original_handoffs_and_binding(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        session = str(uuid.uuid4())
        self.row["session_id"] = session
        inputs = self.inputs | {
            "scope": native_ack.SCOPE,
            "slot": "a",
            "session_id": session,
            "scene": "commit-write",
            "central_sha256": "a" * 64,
            "native_sha256": "b" * 64,
            "host_manifest_sha256": "c" * 64,
            "sdk": {"version": "0.2.0", "sha256": "d" * 64},
        }
        binding = {"resource_identity": "jlink:123", "boot": "09" * 16}
        self.proof["binding_sha256"] = hashlib.sha256(
            b"nrfix:gatt:v1\0jlink:123\0" + bytes([9]) * 16 + (3).to_bytes(4, "little")
        ).hexdigest()
        for marker in (
            "discovered",
            "armed",
            "held",
            "release-ready",
            "state-verified",
            "disposed",
        ):
            (root / marker).write_text(session)
        for name, value in native_ack.native_compare.handoffs(self.profile).items():
            (root / name).write_bytes(value)
        (root / "expected-before").write_bytes(b"\0")
        (root / "host.log").write_bytes(
            b"committed-write=verified\ndisconnected\ndisposed\n"
            + f"test {native_ack.pyo3_apple.TEST} ... ok\n".encode()
            + b"test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 2.05s\n"
        )
        report = inputs | {
            "attempt_sha256": publish_new_json(root / "attempt.json", inputs),
            "close_sha256": publish_new_json(root / "close.json", self.row),
            "log_sha256": sha256_file(root / "host.log"),
        }
        args = SimpleNamespace(
            directory=root,
            pin=publish_new_json(root / "passed.json", report),
            source=root,
            native=root,
            image=root,
            central=root,
            binding=Mock(),
            swd=Mock(),
        )
        self.enterContext(patch.object(native_ack, "_check", return_value=self.profile))
        reference = self.enterContext(
            patch.object(
                native_ack.native_compare, "reference_binding", return_value=binding
            )
        )
        boundaries = self.enterContext(
            patch.object(native_ack.native_compare, "verify_boundaries")
        )
        self.assertEqual(
            native_ack.verify(args)["binding_scope"], "operation+idle-boundaries"
        )
        reference.assert_called_once_with(
            inputs, self.profile, args.binding, completed=(5, [self.proof])
        )
        boundaries.assert_called_once_with(self.row, binding, args.swd, root, "1" * 64)
        with (
            patch.dict(binding, boot="08" * 16),
            self.assertRaisesRegex(EvidenceError, "boot"),
        ):
            native_ack.verify(args)
        (root / "state-verified").write_text(str(uuid.uuid4()))
        with self.assertRaisesRegex(EvidenceError, "foreign handoff"):
            native_ack.verify(args)
        (root / "state-verified").write_text(session)
        (root / "close.json").write_bytes(b"{}")
        with self.assertRaisesRegex(EvidenceError, "changed close"):
            native_ack.verify(args)
        boundaries.assert_called_once()

    def test_read_and_write_have_distinct_terminals(self):
        self.assertEqual(self.check()["outcome"], "committed")
        self.row["target"] = self.inputs["target"] = "read"
        with self.assertRaises(EvidenceError):
            self.check()
        self.proof.update(
            operation="read",
            role="read-only",
            before="524541445f31",
            requested="",
            after="524541445f31",
            outcome="read-completed",
        )
        self.assertEqual(self.check()["closed"], 5)

    def test_retries_foreign_tickets_and_unsupported_results_fail(self):
        for target, change in (
            (self.row, {"resolve_count": 2}),
            (self.row, {"arm_count": True}),
            (self.row, {"discarded_ack": 1}),
            (self.row, {"close_count": 1}),
            (self.row, {"consumed": False}),
            (self.row, {"pending": "Changed"}),
            (self.row, {"cause": "Io"}),
            (self.row, {"exception": "Cancelled"}),
            (self.row["reacquired"], {"generation": 7}),
            (self.proof, {"decision": "reject"}),
            (self.proof, {"winner": "hold-expiry"}),
            (self.proof, {"after": "00"}),
            (self.proof, {"role": "write-only"}),
            (self.proof, {"att_code": 14}),
            (self.proof, {"response": "queued"}),
            (self.proof, {"references_zero": False}),
            (self.proof, {"database_epoch": 4}),
            (self.proof, {"ticket_sha256": "a" * 64}),
            (self.proof, {"status_sha256": "8" * 64}),
            (self.proof, {"extra": 1}),
        ):
            with (
                self.subTest(change=change),
                patch.dict(target, change),
                self.assertRaises(EvidenceError),
            ):
                self.check()


class AckCoordinationTests(unittest.TestCase):
    def drive(self, write, *, ahead=None, foreign=False, exited=False):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        apple, sdk = root / "apple", root / "sdk"
        apple.mkdir()
        sdk.mkdir()
        peer = SimpleNamespace(session_id=str(uuid.uuid4()))
        central, owner = Mock(), Mock()
        central.poll.return_value = owner.poll.return_value = None
        trigger = "release-ready" if write else "cancelled"
        wait = apple_watchdog._wait_marker

        def advance(folder, name, session, participant, end):
            self.assertIs(participant, central if folder == apple else owner)
            if name == "armed":
                self.assertEqual((sdk / "arm").read_text(), session)
            if name == "held":
                self.assertEqual((apple / "armed").read_text(), session)
            if name == trigger:
                self.assertEqual((apple / "held").read_text(), session)
                self.assertFalse((sdk / "release").exists())
                if ahead:
                    side, marker = ahead
                    (root / side / marker).write_text(session)
                if exited:
                    owner.poll.return_value = 0
                if foreign:
                    (folder / name).write_text("foreign")
                    return wait(folder, name, session, participant, end)
            if name == "unconfirmed":
                self.assertEqual((sdk / "release").read_text(), session)
                # Central may already have read back and disconnected by this point.
                if write:
                    (apple / "state-verified").write_text(session)
                (apple / "disposed").write_text(session)
            if name not in ("state-verified", "disposed"):
                (folder / name).write_text(session)
            wait(folder, name, session, participant, end)

        with patch.object(apple_watchdog, "_wait_marker", side_effect=advance):
            native_ack._drive(
                peer, apple, central, time.monotonic() + 2, owner, sdk, write
            )
        return sdk

    def test_forward_only_after_the_matching_central_handoff(self):
        for write in (False, True):
            with self.subTest(write=write):
                self.assertTrue((self.drive(write) / "release").is_file())
            for early in (
                ("apple", "state-verified"),
                ("apple", "disposed"),
                ("apple", "cancelled" if write else "release-ready"),
                ("sdk", "release"),
                ("sdk", "unconfirmed"),
                ("sdk", "observed"),
            ):
                with (
                    self.subTest(write=write, early=early),
                    self.assertRaises(EvidenceError),
                ):
                    self.drive(write, ahead=early)
            with self.assertRaisesRegex(RuntimeError, "foreign"):
                self.drive(write, foreign=True)
            with self.assertRaisesRegex(EvidenceError, "exited early"):
                self.drive(write, exited=True)

    def test_startup_timeout_reaps_only_the_started_owner_and_preserves_cleanup_failure(
        self,
    ):
        for cleanup in (None, subprocess.TimeoutExpired("owner", 5)):
            work = Path(self.enterContext(tempfile.TemporaryDirectory()))
            owner = Mock(stdin=io.BytesIO())
            error = TimeoutError("missing ready")
            with (
                patch.object(subprocess, "Popen", return_value=owner),
                patch.object(apple_watchdog, "_wait_marker", side_effect=error),
                patch.object(
                    native_ack.host_command, "stop", side_effect=cleanup
                ) as stop,
                patch.object(native_ack.candidate_apple, "run_central") as central,
                self.assertRaises(
                    ExceptionGroup if cleanup else TimeoutError
                ) as raised,
            ):
                native_ack._execute(
                    work,
                    work,
                    work,
                    Mock(),
                    Mock(),
                    {
                        "session_id": "test",
                        "target": "read",
                        "candidate_manifest_sha256": "a" * 64,
                        "opening_snapshot_sha256": "b" * 64,
                    },
                    work,
                )
            central.assert_not_called()
            stop.assert_called_once_with(owner)
            if cleanup:
                self.assertEqual(raised.exception.exceptions, (error, cleanup))
            else:
                self.assertIs(raised.exception, error)
