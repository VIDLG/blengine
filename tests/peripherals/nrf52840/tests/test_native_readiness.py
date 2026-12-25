"""Single-protocol native readiness checks run without site-packages or live hardware."""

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

HANDLES = {name: idx + 1 for idx, name in enumerate(readiness.REQUIRED_HANDLES)}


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
        self.args = ["--native", str(self.binary), self.pin]
        tables = []
        self.replies: dict[str, dict] = {}
        for i, slot in enumerate("ab", 1):
            profile = self.root / f"{slot}.json"
            profile.write_bytes(slot.encode())
            tables.append(
                f'[peripheral_nrf52840.devices.dk_{slot}]\nprobe_serial="00{i}"\n'
                f'port="private-{slot}"\nprofile="{profile.name}"\n'
            )
            pin = f"{i:064x}"
            slot_dir = self.root / slot
            slot_dir.mkdir()
            self.args += [
                "--image" if i == 1 else "--b-image",
                str(slot_dir),
                pin,
            ]
            self.replies[slot] = {
                "wire_version": 1,
                "firmware_version": 2,
                "image_sha256": f"{10 + i:064x}",
                "profile_sha256": hashlib.sha256(profile.read_bytes()).hexdigest(),
                "handles": dict(HANDLES),
                "mode": 0,
                "active_connections": 0,
                "active_fault_rules": 0,
                "active_burst_id": 0,
                "generation": 4,
                "database_epoch": 1,
                "disconnects": 0,
                "resyncs": 0,
            }
        self.config.write_text("\n".join(tables))

    def invoke(self, execute):
        with (
            patch.object(readiness.host_command, "run", side_effect=execute) as run,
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
        self.assertIn(b"--b-image", result.stdout)

    def test_only_verified_copy_runs_canonical_inspect_for_both_slots(self):
        calls = []

        def execute(argv, **options):
            copied = Path(argv[0])
            self.assertNotEqual(copied, self.binary)
            self.assertEqual(copied.read_bytes(), self.binary.read_bytes())
            self.assertEqual(argv[1], "inspect")
            self.assertNotIn("PYTHONPATH", options["env"])
            self.assertFalse(options["merge_stderr"])
            slot = "a" if "private-a" in argv else "b"
            calls.append((slot, argv))
            return subprocess.CompletedProcess(
                argv, 0, json.dumps(self.replies[slot]), ""
            )

        rc, run, output = self.invoke(execute)
        self.assertEqual(rc, 0)
        self.assertEqual([c[0] for c in calls], ["a", "b"])
        self.assertFalse(Path(run.call_args.args[0][0]).exists())
        doc = json.loads(output)
        self.assertEqual(doc["scope"], readiness.SCOPE)
        self.assertEqual(doc["native_sha256"], self.pin)
        self.assertEqual(doc["a"]["handles"]["read_write"], HANDLES["read_write"])

    def test_bad_digest_and_blank_override_stop_before_start(self):
        with patch.dict(os.environ, {"BLENG_NRF52840_DK_A_PORT": " "}):
            rc, run, _ = self.invoke(None)
            self.assertEqual(rc, 1)
            run.assert_not_called()
        self.binary.write_bytes(b"changed")
        rc, run, _ = self.invoke(None)
        self.assertEqual(rc, 1)
        run.assert_not_called()

    def test_profile_drift_and_non_idle_or_duplicate_slots_fail(self):
        def drift(argv, **options):
            slot = "a" if "private-a" in argv else "b"
            if slot == "b":
                (self.root / "b.json").write_bytes(b"changed")
            return subprocess.CompletedProcess(
                argv, 0, json.dumps(self.replies[slot]), ""
            )

        rc, _, output = self.invoke(drift)
        self.assertEqual((rc, output), (1, ""))

        request = {
            k: {
                "pin": f"{idx:064x}",
                "profile_sha256": self.replies[k]["profile_sha256"],
            }
            for idx, k in enumerate("ab", 1)
        }
        raw_a = json.dumps(self.replies["a"]).encode()
        for bad in (
            self.replies["b"] | {"mode": 1},
            self.replies["b"] | {"mode": False},
            self.replies["b"] | {"resyncs": 1},
            self.replies["b"] | {"resyncs": 0.0},
            self.replies["b"] | {"active_connections": 1},
            self.replies["b"] | {"image_sha256": self.replies["a"]["image_sha256"]},
            self.replies["b"] | {"handles": HANDLES | {"read_write": 0}},
        ):
            with self.assertRaises(EvidenceError):
                readiness._proof({"a": raw_a, "b": json.dumps(bad).encode()}, request)

    def test_host_command_error_and_timeout_redact_private_port_and_serial(self):
        def fail_start(argv, **_options):
            raise readiness.host_command.HostCommandError(
                f"command failed to start: {' '.join(argv)}"
            )

        def fail_timeout(argv, **_options):
            raise subprocess.TimeoutExpired(argv, 30)

        for side_effect in (fail_start, fail_timeout):
            with self.subTest(side_effect=side_effect.__name__):
                with (
                    patch.object(
                        readiness.host_command, "run", side_effect=side_effect
                    ),
                    redirect_stderr(StringIO()) as err,
                    redirect_stdout(StringIO()) as out,
                ):
                    rc = readiness.main(self.args)
                self.assertEqual(rc, 1)
                combined = err.getvalue() + out.getvalue()
                self.assertNotIn("private-", combined)
                self.assertNotIn("001", combined)
                self.assertIn("native_readiness=failed", combined)
