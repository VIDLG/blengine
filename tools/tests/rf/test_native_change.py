"""Verify same-link table changes without opening a radio or running a host."""

import hashlib
import json
import tempfile
import unittest
import uuid
from pathlib import Path
from unittest.mock import Mock, patch

from tools.io.digest import sha256_file
from tools.io.evidence_io import EvidenceError, canonical
from tools.rf import apple_watchdog, native_change


class ServiceChangeTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.session = str(uuid.uuid4())
        self.binding = {
            "resource_identity": "jlink:123",
            "boot": "01" * 16,
            "session_id": str(uuid.uuid4()),
        }
        self.profile = {
            "services": [
                {"characteristics": [{"role": "read-only", "initial_value_hex": "41"}]}
            ]
        }
        self.attempt = {
            "scope": native_change.SCOPE,
            "session_id": self.session,
            "layout": {
                "handles": [8, 9, 24],
                "service_uuid": "5bc7c0ec-7f2f-07b2-9542-1ccda9b69994",
            },
            "candidate_manifest_sha256": "a" * 64,
            "profile_sha256": "b" * 64,
            "profile_bin_sha256": "c" * 64,
            "image_sha256": "d" * 64,
            "opening_snapshot_sha256": "e" * 64,
        }
        self.changes = [
            {
                "generation": 3,
                "database_before": i + 2,
                "database_after": i + 3,
                "sequence": i,
                "handle": 8,
                "present": i == 1,
                "status_sha256": str(i) * 64,
            }
            for i in (1, 2)
        ]
        self.close = {
            "manifest_sha256": "a" * 64,
            "profile_sha256": "b" * 64,
            "profile_bin_sha256": "c" * 64,
            "image_sha256": "d" * 64,
            "generation": 5,
            "records": 0,
            "disconnects": 1,
            "evictions": 0,
            "idle": True,
            "observation_enabled": False,
            "snapshot_sha256": "f" * 64,
            "advertising": {
                "opening_generation": 3,
                "opening_snapshot_sha256": "e" * 64,
                "requested_ms": 60000,
                "observed_ms": 200,
                "restarts": 1,
                "connection": {
                    "generation": 3,
                    "database_epoch": 5,
                    "mtu": 185,
                    "binding_sha256": hashlib.sha256(
                        b"nrfix:gatt:v1\x00jlink:123\x00"
                        + bytes([1]) * 16
                        + (3).to_bytes(4, "little")
                    ).hexdigest(),
                },
            },
        }
        for step in native_change.STEPS:
            for suffix in ("", "-confirmed", "-verified"):
                (self.root / (step + suffix)).write_text(self.session)
        (self.root / "disposed").write_text(self.session)
        (self.root / "expected-read").write_bytes(b"A")
        (self.root / "host.log").write_text(
            f"test {native_change.TEST} ... ok\ntest result: ok. 1 passed\n"
        )

    def verify(self):
        for step, change in zip(native_change.STEPS, self.changes, strict=True):
            (self.root / (step + ".json")).write_bytes(canonical(change))
        (self.root / "attempt.json").write_bytes(canonical(self.attempt))
        (self.root / "close.json").write_bytes(canonical(self.close))
        report = self.attempt | {
            "changes": self.changes,
            "attempt_sha256": sha256_file(self.root / "attempt.json"),
            "log_sha256": sha256_file(self.root / "host.log"),
            "close_sha256": sha256_file(self.root / "close.json"),
        }
        return native_change.validate(self.root, report, self.profile, self.binding)

    def test_fresh_pins_cannot_hide_wrong_transition_or_identity(self):
        self.assertTrue(self.verify()["binding_verified"])
        for row, edits in [
            (self.changes[1], {"present": True}),
            (self.changes[0], {"present": 1}),
            (self.changes[0], {"handle": 9}),
            (self.changes[1], {"generation": 4}),
            (self.changes[1], {"database_before": 3}),
            (self.changes[1], {"status_sha256": "1" * 64}),
            (self.close, {"generation": 4}),
            (self.close["advertising"], {"opening_snapshot_sha256": "4" * 64}),
            (self.binding, {"boot": "09" * 16}),
            (self.attempt["layout"], {"handles": [8, 10, 24]}),
        ]:
            with (
                self.subTest(change=edits),
                patch.dict(row, edits),
                self.assertRaises(EvidenceError),
            ):
                self.verify()
        (self.root / "change-remove-verified").write_text(str(uuid.uuid4()))
        with self.assertRaisesRegex(EvidenceError, "foreign handoff"):
            self.verify()

    def test_layout_comes_from_the_replayed_att_discovery(self):
        change = native_change.candidate_replay._service_changed("0" * 32)
        change.update(
            {key: self.attempt[key] for key in ("image_sha256", "profile_sha256")}
        )
        inputs = self.attempt | {"host_manifest_sha256": "a" * 64, "slot": "a"}
        with patch.object(
            native_change.candidate_replay,
            "replay",
            return_value={"service_changed": change},
        ):
            self.assertEqual(
                native_change._discover(self.root, inputs), self.attempt["layout"]
            )
            change["sc"][0] += 1
            with self.assertRaises(EvidenceError):
                native_change._discover(self.root, inputs)

    def test_missing_application_rediscovery_never_submits_the_removal(self):
        peer = Mock(session_id=self.session, publications=[])
        peer._receive.return_value = {"event": "connected"}
        peer._receipt.return_value = self.changes[0]
        with (
            patch.object(
                apple_watchdog, "_wait_marker", side_effect=[None, TimeoutError]
            ),
            patch.object(apple_watchdog, "_signal"),
            self.assertRaises(TimeoutError),
        ):
            native_change._drive(peer, self.root, Mock(), 100, 8)
        peer._send.assert_called_once()
        self.assertEqual(
            peer._send.call_args.args[0],
            {"op": "change-service", "handle": 8, "present": True},
        )
        self.assertEqual(
            json.loads((self.root / "change-add.json").read_bytes()), self.changes[0]
        )
        self.assertFalse((self.root / "passed.json").exists())
