"""Cross-session invariants after each independent managed batch has verified."""

import json
import tempfile
import unittest
import uuid
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from tools.io.digest import sha256_file
from tools.io.evidence_io import EvidenceError
from tools.rf import managed_evidence as managed
from tools.rf import native_mobile, sequence


class ManagedMatrixTests(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.args = SimpleNamespace(directory=root, index=root / "matrix.json")
        self.sessions = []
        self.details = []
        for platform in ("ios", "android"):
            for surface in ("flutter", "rn", "tauri"):
                name = f"{platform}-{surface}"
                i = len(self.sessions)
                directory = root / name
                directory.mkdir()
                index = {
                    "session_id": name,
                    "runs": [{"run_id": f"{name}-{s}"} for s in sequence.ORDER],
                    "boundaries": [f"edge-{i * 18 + k}" for k in range(19)],
                    "worker_sha256": "worker",
                    "platform": platform,
                    "surface": surface,
                    "number": i,
                }
                path = directory / "index.json"
                path.write_text(json.dumps(index))
                self.sessions.append(
                    {"directory": name, "index_sha256": sha256_file(path)}
                )
                common = {
                    "device": platform,
                    "app_id": name,
                    "app_tree_sha256": name,
                    "apk_sha256": name,
                    "native_sha256": "cli",
                    "host_manifest_sha256": "host",
                    "candidate_manifest_sha256": "manifest",
                    "image_sha256": "image",
                    "profile_sha256": "profile",
                    "profile_bin_sha256": "binary",
                    "sdk": "sdk",
                }
                self.details.append(
                    {
                        "common": common,
                        "snapshots": {f"state-{i}", f"mid-{i}", f"state-{i + 1}"},
                        "operations": [{"ticket_sha256": f"ticket-{i}"}],
                    }
                )
        self.validate = self.enterContext(
            patch.object(managed, "validate", side_effect=self.replay)
        )

    def replay(self, index, child, *, collect):
        self.assertEqual(child.pin, sha256_file(child.directory / "index.json"))
        i = index["number"]
        collect.update(self.details[i], snapshots=self.details[i]["snapshots"].copy())
        return {
            "mode": "sequence",
            "scenes": list(sequence.ORDER),
            "platform": index["platform"],
            "surface": index["surface"],
            "generation": 1 + i * 46,
            "closed": 47 + i * 46,
            "snapshot_sha256": f"state-{i + 1}",
        }

    def verify(self, **header):
        self.args.index.write_text(
            json.dumps(
                {"scope": managed.MATRIX_SCOPE, "sessions": self.sessions, **header}
            )
        )
        self.args.pin = sha256_file(self.args.index)
        return native_mobile.verify_matrix(self.args)

    def test_six_complete_lanes_share_five_adjacent_edges(self):
        result = self.verify()
        self.assertEqual(
            (result["sessions"], result["scenes"], result["boundaries"]), (6, 108, 109)
        )
        self.assertEqual(result["host_gate_status"], "pending")
        self.assertNotIn("device", result)

    def test_quick_evidence_is_a_separate_scope_not_a_smaller_full_matrix(self):
        with self.assertRaises(EvidenceError):
            self.verify(scope=managed.QUICK_MATRIX_SCOPE)
        order = sequence.select_tier(sequence.ORDER, "quick")
        for i, entry in enumerate(self.sessions):
            path = self.args.directory / entry["directory"] / "index.json"
            index = json.loads(path.read_bytes())
            index["selection"] = {"tier": "quick", "scene": None, "only": None}
            index["boundaries"] = [f"edge-{i * 3 + k}" for k in range(4)]
            index["runs"] = index["runs"][:3]
            path.write_text(json.dumps(index))
            entry["index_sha256"] = sha256_file(path)

        def quick(index, child, *, collect):
            return self.replay(index, child, collect=collect) | {"scenes": list(order)}

        self.validate.side_effect = quick
        result = self.verify(scope=managed.QUICK_MATRIX_SCOPE)
        self.assertEqual((result["scenes"], result["boundaries"]), (18, 19))
        self.assertEqual(result["host_gate_status"], "pending")
        with self.assertRaises(EvidenceError):
            self.verify()
        index["selection"]["only"] = ",".join(order)
        path.write_text(json.dumps(index))
        entry["index_sha256"] = sha256_file(path)
        with self.assertRaises(EvidenceError):
            self.verify(scope=managed.QUICK_MATRIX_SCOPE)

    def test_rust_matrix_is_explicit_and_excludes_standalone_and_dual_inputs(self):
        tags = {"binding_kind": "rust-idle-v1", "binding_sha256": "a" * 64}
        header = {"scope": "nrfix-native-managed-matrix-v2", **tags}
        self.args.binding = self.args.directory / "private", tags["binding_sha256"]
        with self.assertRaises(EvidenceError):
            self.verify(**header)
        self.args.binding_kind = tags["binding_kind"]

        def check(index, child, *, collect):
            managed._plan(index, child, child.directory)
            number = next(
                i
                for i, entry in enumerate(self.sessions)
                if entry["directory"] == child.directory.name
            )
            return self.replay(index | {"number": number}, child, collect=collect)

        self.validate.side_effect = check
        for i, entry in enumerate(self.sessions):
            path = self.args.directory / entry["directory"] / "index.json"
            platform, surface = entry["directory"].split("-")
            index = {
                "scope": managed.RUST_SCOPE,
                **tags,
                "status": "passed",
                "host_gate_status": "pending",
                "mode": "sequence",
                "platform": platform,
                "surface": surface,
                "session_id": str(uuid.uuid4()),
                "session_sha256": "b" * 64,
                "selection": {"scene": None, "tier": None, "only": None},
                "worker_sha256": "c" * 64,
                "runs": [
                    {
                        "scene": scene,
                        "run_id": str(uuid.uuid4()),
                        "manifest_sha256": "d" * 64,
                    }
                    for scene in sequence.ORDER
                ],
                "boundaries": [f"{i * 18 + k:064x}" for k in range(1, 20)],
            }
            path.write_text(json.dumps(index))
            entry["index_sha256"] = sha256_file(path)
        result = self.verify(**header)
        self.assertEqual(result["scope"], header["scope"])
        self.assertEqual(result["binding_kind"], tags["binding_kind"])
        self.assertIs(result["apple_rf_reference_verified"], False)
        self.assertEqual(result["boundaries"], 109)
        for change in (
            {},
            header | {"binding_kind": "other"},
            header | {"binding_sha256": "b" * 64},
            header | {"scope": managed.MATRIX_SCOPE},
            {"scope": header["scope"]},
            {"scope": next(iter(native_mobile.MATRICES))},
        ):
            with self.subTest(change=change), self.assertRaises(EvidenceError):
                self.verify(**change)
        for extra in ({"b_binding": self.args.binding}, {"zephyr": ["root", "pin"]}):
            with patch.dict(vars(self.args), extra), self.assertRaises(EvidenceError):
                self.verify(**header)
        with self.assertRaises(EvidenceError):
            native_mobile.verify_matrix(self.args, on_probe=lambda *a: None)
        # Re-pin the last session as well as the outer matrix after a substitution.
        legacy = {k: v for k, v in index.items() if k != "binding_kind"} | {
            "scope": managed.SCOPE
        }
        for changed in (
            legacy,
            index | {"binding_sha256": "e" * 64},
            index | {"binding_kind": "other"},
        ):
            path.write_text(json.dumps(changed))
            entry["index_sha256"] = sha256_file(path)
            with self.assertRaises(EvidenceError):
                self.verify(**header)

    def test_wrong_order_and_reused_evidence_fail_after_repinning(self):
        for obj, change in (
            (self.sessions[1], self.sessions[0]),
            (self.sessions[0], {"directory": "../wrong"}),
            (self.details[1]["common"], {"device": "other"}),
            (self.details[1]["common"], {"native_sha256": "other"}),
            (self.details[1], {"operations": self.details[0]["operations"]}),
            (self.details[1], {"snapshots": {"state-1", "mid-0", "state-2"}}),
            (self.details[1], {"snapshots": {"other", "state-2"}}),
        ):
            with (
                self.subTest(change=change),
                patch.dict(obj, change),
                self.assertRaises(EvidenceError),
            ):
                self.verify()
        self.sessions.reverse()
        with self.assertRaises(EvidenceError):
            self.verify()
