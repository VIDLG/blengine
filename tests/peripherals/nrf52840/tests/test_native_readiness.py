"""Native readiness must work before installation of the reference SDK."""

from __future__ import annotations

import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from unittest.mock import patch

from tools.io.evidence_io import EvidenceError

from .. import native_readiness as readiness


class NativeReadinessTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.config = self.root / "blengine.local.toml"
        self.enterContext(patch.object(readiness, "LOCAL_CONFIG_PATH", self.config))
        self.enterContext(patch.object(readiness, "PROJECT_ROOT", self.root))
        self.enterContext(patch.dict(os.environ, {}, clear=True))
        self.binary = self.root / "host"
        self.binary.write_bytes(b"frozen program")
        self.pin = hashlib.sha256(self.binary.read_bytes()).hexdigest()
        self.args = ["--native", str(self.binary), self.pin, "--authorize-advertising"]
        tables = []
        self.reply = {"scope": readiness.SCOPE, "overlap_ms_min": 1200}
        for i, slot in enumerate("ab", 1):
            profile = self.root / f"{slot}.json"
            profile.write_bytes(slot.encode())
            tables.append(
                f'[peripheral_nrf52840.devices.dk_{slot}]\nprobe_serial="00{i}"\n'
                f'port="private-{slot}"\nprofile="{profile.name}"\n'
            )
            pin = f"{i:064x}"
            self.args += [
                "--image" if i == 1 else "--b-image",
                str(self.root / slot),
                pin,
            ]
            self.reply[slot] = {
                "manifest_sha256": pin,
                "image_sha256": f"{10 + i:064x}",
                "profile_sha256": hashlib.sha256(profile.read_bytes()).hexdigest(),
                "profile_bin_sha256": f"{20 + i:064x}",
                "generation": 4,
                "snapshot_sha256": f"{30 + i:064x}",
                "idle": True,
                "observation_enabled": False,
                "records": 0,
                "evictions": 0,
                "disconnects": 0,
                "advertising": {
                    "opening_generation": 3,
                    "opening_snapshot_sha256": f"{40 + i:064x}",
                    "requested_ms": 2000,
                    "observed_ms": 2040,
                    "restarts": 0,
                },
            }
        self.config.write_text("\n".join(tables))

    def invoke(self, execute):
        with (
            patch.object(readiness.subprocess, "run", side_effect=execute) as run,
            redirect_stderr(StringIO()) as err,
            redirect_stdout(StringIO()) as out,
        ):
            rc = readiness.main(self.args)
        self.assertNotIn("private-", err.getvalue() + out.getvalue())
        return rc, run, out.getvalue()

    def test_sdk_and_site_packages_are_not_needed(self):
        result = subprocess.run(
            [sys.executable, "-BS", "-m", readiness.__name__, "--help"],
            capture_output=True,
            check=True,
            timeout=10,
        )
        self.assertIn(b"--authorize-advertising", result.stdout)

    def test_only_the_verified_copy_runs_and_selection_is_private(self):
        def execute(argv, **options):
            self.assertNotEqual(argv[0], self.binary)
            self.assertEqual(argv[0].read_bytes(), self.binary.read_bytes())
            self.assertEqual(argv[1:], ["dk", "readiness", "--authorize-advertising"])
            request = json.loads(options["input"])
            self.assertEqual(request["a"]["probe_serial"], "001")
            self.assertEqual(request["b"]["port"], "private-b")
            self.assertNotIn("PYTHONPATH", options["env"])
            self.assertTrue(options["timeout"] > 0)
            return subprocess.CompletedProcess(
                argv, 0, json.dumps(self.reply).encode(), b""
            )

        rc, run, output = self.invoke(execute)
        self.assertEqual(rc, 0)
        run.assert_called_once()
        self.assertFalse(run.call_args.args[0][0].exists())
        self.assertEqual(json.loads(output)["native_sha256"], self.pin)

    def test_bad_digest_and_blank_override_stop_before_start(self):
        with patch.dict(os.environ, {"BLENG_NRF52840_DK_A_PORT": " "}):
            rc, run, _ = self.invoke(None)
            self.assertEqual(rc, 1)
            run.assert_not_called()
        self.binary.write_bytes(b"changed")
        rc, run, _ = self.invoke(None)
        self.assertEqual(rc, 1)
        run.assert_not_called()

    def test_no_authorization_means_no_process(self):
        self.args.remove("--authorize-advertising")
        with (
            patch.object(readiness.subprocess, "run") as run,
            redirect_stderr(StringIO()),
            self.assertRaises(SystemExit),
        ):
            readiness.main(self.args)
        run.assert_not_called()

    def test_failed_or_uncertain_outcome_is_never_retried(self):
        for error in (
            subprocess.TimeoutExpired("private-cli", 1),
            OSError("private-error"),
        ):
            with self.subTest(error=type(error)):
                rc, run, output = self.invoke(error)
                self.assertEqual((rc, output), (1, ""))
                run.assert_called_once()

    def test_profile_drift_invalidates_an_otherwise_successful_receipt(self):
        def execute(argv, **options):
            (self.root / "b.json").write_bytes(b"changed")
            return subprocess.CompletedProcess(
                argv, 0, json.dumps(self.reply).encode(), b""
            )

        rc, run, output = self.invoke(execute)
        self.assertEqual((rc, output), (1, ""))
        run.assert_called_once()

    def test_wrong_slot_missing_overlap_and_non_idle_proofs_are_rejected(self):
        request = {
            k: {
                "pin": self.reply[k]["manifest_sha256"],
                "profile_sha256": self.reply[k]["profile_sha256"],
            }
            for k in "ab"
        }
        a, b = self.reply["a"], self.reply["b"]
        for obj, changes in (
            (self.reply, {"overlap_ms_min": True}),
            (self.reply, {"overlap_ms_min": 0}),
            (self.reply, {"overlap_ms_min": 2041}),
            (b, {"manifest_sha256": a["manifest_sha256"]}),
            (b, {"snapshot_sha256": a["snapshot_sha256"]}),
            (b, {"idle": 1}),
            (a, {"observation_enabled": True}),
            (a["advertising"], {"opening_generation": 1}),
            (b["advertising"], {"connection": {}}),
            (b["advertising"], {"restarts": False}),
        ):
            with (
                self.subTest(changes=changes),
                patch.dict(obj, changes),
                self.assertRaises(EvidenceError),
            ):
                readiness._proof(json.dumps(self.reply).encode(), request)
