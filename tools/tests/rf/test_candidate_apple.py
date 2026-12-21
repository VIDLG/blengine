"""Offline comparison boundaries. No test in this module may acquire a real lease."""

from __future__ import annotations

import hashlib
import json
import tempfile
import unittest
import uuid
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from tests.peripherals.nrf52840.candidate_peer import CandidatePeer
from tools.fixture_runtime import pinned_wheel
from tools.io.evidence_io import EvidenceError
from tools.rf import candidate_apple as radio
from tools.rf import candidate_compare as pair


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def store(path, obj):
    raw = json.dumps(obj).encode()
    path.write_bytes(raw)
    return digest(raw)


class PeerTests(unittest.TestCase):
    def test_link_change_blocks_even_the_same_role_on_the_same_peer(self):
        host = Mock()
        api = SimpleNamespace(Mode=SimpleNamespace(CONNECTED=3))
        peer = CandidatePeer(api, host, Mock(), str(uuid.uuid4()))
        state = {
            "mode": 3,
            "boot": b"boot",
            "generation": 1,
            "peer": b"peer",
            "handles": (1, 2),
        }
        host.state.return_value = SimpleNamespace(**state)
        peer.connected()
        for change in (
            {"generation": 2},
            {"boot": b"other"},
            {"peer": b"other"},
            {"handles": (2, 1)},
        ):
            with (
                self.subTest(change=change),
                self.assertRaisesRegex(EvidenceError, "link changed"),
            ):
                host.state.return_value = SimpleNamespace(**(state | change))
                peer.publish("updates", 0)
        host.publish.assert_not_called()

    def test_no_untrusted_host_import_on_wrong_pin_or_preloaded_module(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            (root / "manifest.json").write_bytes(b"{}")
            with patch.object(radio.importlib, "import_module") as load:
                with (
                    self.assertRaisesRegex(ValueError, "external pin"),
                    radio._admit(root, "1" * 64, "a", "candidate"),
                ):
                    self.fail("wrong pin accepted")
                with (
                    patch.dict(radio.sys.modules, {"candidate_wire": Mock()}),
                    self.assertRaisesRegex(ValueError, "preloaded"),
                    radio._admit(root, "1" * 64, "a", "candidate"),
                ):
                    self.fail("foreign decoder accepted")
                load.assert_not_called()

    def test_rejection_and_read_completion_are_not_interchangeable(self):
        host = Mock()
        peer = CandidatePeer(Mock(), host, Mock(), str(uuid.uuid4()))
        for reject in (True, False):
            host.status.return_value = SimpleNamespace(
                rejected=not reject, rejection=None, read_completed=reject
            )
            with self.subTest(reject=reject), self.assertRaises(EvidenceError):
                peer.finish(Mock(), reject, radio.time.monotonic() + 2)


class PairTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.manifest = self.root / "manifest.json"
        self.image = "1" * 64
        self.host_pin = store(self.manifest, {"image_sha256": self.image})
        name = "multifunction-rf-v2-a.json"
        profile = (pair._PROFILES / name).read_bytes()
        self.initial = next(
            c["initial_value_hex"]
            for c in json.loads(profile)["services"][0]["characteristics"]
            if c["role"] == "read-only"
        )
        self.reference = json.loads(
            (pair._PROFILES.parent / "contracts" / name).read_bytes()
        )["image_sha256"]
        _, version, pin = pinned_wheel()
        self.common = {
            "scope": "nrfix-apple-comparison",
            "scene": "cancellation",
            "slot": "a",
            "host_manifest_sha256": self.host_pin,
        }
        self.inputs = {
            "profile_sha256": digest(profile),
            "central_sha256": "2" * 64,
            "sdk": {"version": version, "sha256": pin},
        }
        self.current, self.pin = self.fixture("candidate")
        self.old, self.old_pin = self.fixture("zephyr-v2")

    def fixture(self, protocol):
        root = self.root / protocol
        root.mkdir()
        session = str(uuid.uuid4())
        candidate = protocol == "candidate"
        attempt = self.common | {"protocol": protocol}
        store(root / "attempt.json", attempt)
        binding = {
            "session_id": session,
            "boot": ("3" if candidate else "4") * 32,
            "resource_identity": "jlink:123",
        }
        close = (
            {"generation": 3, "idle": True, "restarts": 1}
            if candidate
            else {
                "resource_identity": "jlink:123",
                "boot_nonce": binding["boot"],
                "supported_settings": 1024,
                "current_settings": 0,
                "resources_closed": True,
                "advertising_inactive": True,
            }
        )
        log = b"test cancels_only_the_queued_read ... ok\ntest result: ok. 1 passed\n"
        (root / "host.log").write_bytes(log)
        for name in ("armed", "discovered", "held", "cancelled", "disposed"):
            (root / name).write_text(session)
        passed = (
            attempt
            | self.inputs
            | {
                "session_id": session,
                "image_sha256": self.image if candidate else self.reference,
                "resume": {"before": 0, "after": 1},
                "log_sha256": digest(log),
                "binding_sha256": store(root / "binding.json", binding),
                "close_sha256": store(
                    root / "close.json", close | {"session_id": session}
                ),
                "facts": {
                    "discovered": {
                        "ticket_sha256": digest(session.encode()),
                        "role": "read-only",
                        "before": self.initial,
                        "request": "",
                    }
                },
            }
        )
        return root, store(root / "passed.json", passed)

    def compare(self):
        return pair.compare(
            self.current, self.pin, self.old, self.old_pin, self.manifest
        )

    def test_paired_runs_and_independent_digest(self):
        result = self.compare()
        self.assertEqual(result["scope"], "nrfix-apple-pair")
        self.assertNotIn("resource_identity", result)
        self.pin = self.old_pin
        with self.assertRaisesRegex(EvidenceError, "changed passed.json"):
            self.compare()

    def test_wrong_dk_or_reused_boot_rejected_even_with_fresh_pins(self):
        binding = json.loads((self.current / "binding.json").read_bytes())
        passed = json.loads((self.current / "passed.json").read_bytes())
        for change in ({"resource_identity": "jlink:456"}, {"boot": "4" * 32}):
            passed["binding_sha256"] = store(
                self.current / "binding.json", binding | change
            )
            self.pin = store(self.current / "passed.json", passed)
            with self.subTest(change=change), self.assertRaises(EvidenceError):
                self.compare()

    def test_wrong_central_image_and_counter_evidence(self):
        passed = json.loads((self.current / "passed.json").read_bytes())
        for change in (
            {"central_sha256": "a" * 64},
            {"image_sha256": "a" * 64},
            {"image_sha256": self.reference},
            {"resume": {"before": 0, "after": True}},
            {"resume": {"before": 0, "after": 2}},
        ):
            self.pin = store(self.current / "passed.json", passed | change)
            with self.subTest(change=change), self.assertRaises(EvidenceError):
                self.compare()

    def test_foreign_marker_and_stale_close_are_rejected(self):
        (self.current / "held").write_text(str(uuid.uuid4()))
        with self.assertRaisesRegex(EvidenceError, "foreign held"):
            self.compare()
        (self.current / "close.json").write_bytes(b"{}")
        with self.assertRaisesRegex(EvidenceError, "changed close.json"):
            self.compare()

    def test_gatt_requires_four_distinct_terminals_and_matching_indication_epoch(self):
        profile = json.loads(
            (pair._PROFILES / "multifunction-rf-v2-a.json").read_bytes()
        )
        facts = {
            name: {
                "role": role,
                "before": before,
                "request": value,
                "status_sha256": digest(name.encode()),
            }
            for name, role, before, value in (
                ("reject-write", "read-write", "5a", "530c"),
                ("reject-read", "read-only", self.initial, ""),
                ("reject-enable", "updates", "0000", "0100"),
                ("reject-disable", "updates", "0100", "0000"),
            )
        }
        facts.update(notification=[1, 2, 2], indication=[2, 4, 3])
        report = {"protocol": "candidate", "scene": "gatt", "facts": facts}
        pair._check_facts(report, profile)
        for change in (
            {"indication": [2, 3, 3]},
            {"indication": [2, 4, 4]},
            {"notification": [True, 2, 2]},
            {
                "reject-write": facts["reject-write"]
                | {"status_sha256": facts["reject-read"]["status_sha256"]}
            },
        ):
            with self.subTest(change=change), self.assertRaises(EvidenceError):
                pair._check_facts(report | {"facts": facts | change}, profile)
