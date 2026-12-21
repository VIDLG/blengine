"""Cross-run invariants on top of individually verified held operations."""

import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from tools.io.evidence_io import EvidenceError
from tools.rf import pyo3_held as held


def pin(data):
    return hashlib.sha256(data).hexdigest()


class MatrixTests(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.args = SimpleNamespace(
            directory=root,
            index=root / "index.json",
            source=root,
            wheel=root / "wheel",
            image=root / "image",
            binding=(root, "d" * 64),
            read_central=root / "reader",
            gatt_central=root / "gatt",
        )
        self.index = {
            "scope": held.MATRIX_SCOPE,
            "first_generation": 3,
            "worker_sha256": "f" * 64,
            "runs": [],
            "swd": [pin(bytes([i])) for i in range(13)],
        }
        self.rows = []
        for action, role in (
            ("write", None),
            ("read", None),
            ("enable", "updates"),
            ("disable", "updates"),
            ("disable", "indications"),
            ("enable", "indications"),
        ):
            for scene in ("held-cancel", "held-timeout"):
                i = len(self.rows)
                name = f"run-{i}"
                (root / name).mkdir()
                report = {"scope": held.SCOPE, "session_id": name, "target": action}
                result = {
                    "binding_scope": "operation+idle-boundaries",
                    "binding_verified": True,
                    "target": action,
                    "scene": scene,
                    "ccc_role": role,
                }
                receipt = {
                    "before": self.idle(i),
                    "after": self.idle(i + 1),
                    "expiry": {
                        "ticket_sha256": pin(f"t{i}".encode()),
                        "status_sha256": pin(f"s{i}".encode()),
                    },
                }
                self.rows.append((result, receipt))
                self.store(name, report)

    @staticmethod
    def idle(i):
        return {"generation": 3 + i * 2, "snapshot_sha256": pin(f"idle{i}".encode())}

    def store(self, name, report):
        data = json.dumps(report).encode()
        (self.args.directory / name / "passed.json").write_bytes(data)
        self.index["runs"].append([name, pin(data)])

    def replay(self, args, report):
        i = int(args.directory.name.split("-")[1])
        self.assertEqual(
            args.central,
            self.args.read_central
            if report["target"] == "read"
            else self.args.gatt_central,
        )
        self.assertEqual(args.binding, self.args.binding)
        for j in (0, 1):
            self.assertEqual(args.swd[2 * j].name, f"swd-{3 + (i + j) * 2}.json")
            self.assertEqual(args.swd[2 * j + 1], self.index["swd"][i + j])
        self.assertEqual(args.swd[4], self.index["worker_sha256"])
        return self.rows[i]

    def check(self):
        data = json.dumps(self.index).encode()
        self.args.index.write_bytes(data)
        self.args.pin = pin(data)
        return held.verify_matrix(self.args, self.replay)

    def test_complete_matrix_uses_consecutive_boundaries(self):
        result = self.check()
        self.assertEqual(
            (
                result["runs"],
                result["boundaries"],
                result["generation"],
                result["closed"],
            ),
            (12, 13, 3, 27),
        )
        self.assertEqual(result["snapshot_sha256"], self.idle(12)["snapshot_sha256"])
        self.args.index.write_bytes(b"{}")
        with self.assertRaises(EvidenceError):
            held.verify_matrix(self.args, self.replay)

    def test_individually_valid_runs_cannot_hide_missing_cases_or_drift(self):
        outcome, receipt = self.rows[1]
        for target, edits in (
            (outcome, {"scene": "held-cancel"}),
            (outcome, {"binding_scope": "idle-boundaries"}),
            (receipt["before"], {"snapshot_sha256": "a" * 64}),
            (receipt["before"], {"generation": 11}),
            (
                receipt["expiry"],
                {"ticket_sha256": self.rows[0][1]["expiry"]["status_sha256"]},
            ),
        ):
            with (
                self.subTest(edits=edits),
                patch.dict(target, edits),
                self.assertRaises(EvidenceError),
            ):
                self.check()

    def test_invalid_indices_rejected_before_replay(self):
        entries = self.index["runs"]
        for edits in (
            {"runs": entries[:-1]},
            {"swd": self.index["swd"][:-1]},
            {"first_generation": True},
            {"unexpected": 0},
            {"runs": [["../run-0", "a" * 64], *entries[1:]]},
            {"runs": [["run-0", "a" * 64], *entries[1:]]},
        ):
            with (
                self.subTest(keys=tuple(edits)),
                patch.dict(self.index, edits),
                self.assertRaises(EvidenceError),
            ):
                self.check()

    def test_duplicate_session_rejected_even_with_distinct_case_and_hash(self):
        self.index["runs"].pop()
        self.store(
            "run-11", {"scope": held.SCOPE, "session_id": "run-0", "target": "enable"}
        )
        with self.assertRaisesRegex(EvidenceError, "reused matrix session"):
            self.check()
