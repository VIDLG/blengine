"""Offline GATT handoffs against a scripted process. No USB, serial, lease or Cargo."""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
import uuid
from builtins import ExceptionGroup
from contextlib import nullcontext
from copy import deepcopy
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, Mock, patch

from nrfix import resource_lease

from tests.peripherals.nrf52840 import multi_fixture
from tools.fixture_runtime import pinned_wheel
from tools.io.digest import sha256_file
from tools.io.evidence_io import EvidenceError
from tools.rf import apple_watchdog, candidate_apple, candidate_replay, native_compare
from tools.rf import native_apple as native
from tools.tests.support.apple_gatt import digest as _digest
from tools.tests.support.apple_gatt import gatt_plan

# One request at a time. Deliberately coalesce held/terminal and finished/inspection.
_CHILD = r"""
import json, os, select, sys, time
from pathlib import Path
root = Path(sys.argv[1])
plan = json.loads(Path(sys.argv[2]).read_bytes())
def wait(name):
    end = time.monotonic() + 3
    while not (root / name).exists():
        assert time.monotonic() < end
        time.sleep(0.005)
wait(plan.get('first', 'reject-write'))
print('private-probe', file=sys.stderr)
print('{"event":"connected"}', flush=True)
for command, marker, responses in plan['steps']:
    assert select.select([0], [], [], 3)[0]
    line = os.read(0, 8192)
    if not line:
        (root / 'saw-eof').touch()
        sys.exit(plan['abort'])
    assert line.endswith(b'\n') and json.loads(line) == command
    if marker:
        print(json.dumps(responses.pop(0)), flush=True)
        wait('armed' if marker == 'discovered' else marker + '-armed')
    if command['op'] == 'release':
        wait('held')
        wait('cancelled')
    if command['op'] == 'finish':
        assert (root / 'central-exited').exists()
    print('\n'.join(map(json.dumps, responses)), flush=True)
sys.exit(plan['exit'])
"""


class NativeAppleTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        archive = self.root / "host-a-19"
        archive.mkdir()
        profile = candidate_replay._PROFILES / "multifunction-rf-v2-a.json"
        self.board = SimpleNamespace(
            name="dk_a",
            port="private-port",
            probe_serial="private-probe",
            profile=profile,
        )
        wheel, _, _ = pinned_wheel()
        files = {}
        for name in candidate_replay._PAYLOAD | {
            "candidate_wire.py",
            "dk_access.py",
            wheel.name,
        }:
            raw = b"raise AssertionError('do not import')"
            if name == wheel.name:
                raw = wheel.read_bytes()
            elif name == "profile.bin":
                raw = bytes.fromhex(sha256_file(profile))
            (archive / name).write_bytes(raw)
            files[name] = _digest(raw)
        host = {
            "schema_version": 8,
            "files": files,
            "artifact_sha256": "a" * 64,
            "image_sha256": "b" * 64,
        }
        program = self.root / "synthetic"
        program.write_bytes(b"synthetic native image")
        manifest = self.root / "candidate.json"
        manifest.write_text(
            json.dumps(
                {
                    "image_sha256": host["image_sha256"],
                    "profile_sha256": sha256_file(profile),
                    "profile_bin_sha256": files["profile.bin"],
                }
            )
        )
        host["artifact_sha256"] = sha256_file(manifest)
        (archive / "manifest.json").write_text(json.dumps(host))
        self.args = SimpleNamespace(
            source=archive,
            slot="a",
            scene="gatt",
            pin=sha256_file(archive / "manifest.json"),
            native=[program, sha256_file(program)],
            candidate_manifest=[manifest, sha256_file(manifest)],
            output=self.root / "evidence",
        )
        self.inspection = {
            "manifest_sha256": sha256_file(manifest),
            "image_sha256": host["image_sha256"],
            "profile_sha256": sha256_file(profile),
            "generation": 19,
            "records": 41,
            "disconnects": 8,
            "evictions": 33,
            "idle": True,
            "observation_enabled": False,
            "snapshot_sha256": "c" * 64,
            "advertising": {
                "opening_generation": 17,
                "requested_ms": 60000,
                "observed_ms": 5000,
                "restarts": 1,
                "connection": {
                    "generation": 17,
                    "database_epoch": 19,
                    "mtu": 247,
                    "binding_sha256": _digest(
                        b"nrfix:gatt:v1\x00jlink:123\x00"
                        + bytes([7]) * 16
                        + (17).to_bytes(4, "little")
                    ),
                },
                "other": "private-boot",
            },
        }
        self.plan = gatt_plan(json.loads(profile.read_bytes()), self.inspection)
        self.binary = self.root / "central"
        self.binary.write_bytes(b"synthetic Central")
        self.build = self.enterContext(
            patch.object(apple_watchdog, "_test_binary", return_value=self.binary)
        )
        self.load = self.enterContext(
            patch.object(multi_fixture, "load_devices", return_value=(self.board,))
        )
        self.mapping = self.enterContext(
            patch.object(multi_fixture, "validate_device_mappings")
        )
        self.lease = self.enterContext(
            patch.object(resource_lease, "port_lease", side_effect=AssertionError)
        )
        self.central = self.enterContext(
            patch.object(native.host_command, "start", side_effect=self.start_central)
        )
        self.popen = subprocess.Popen
        self.spawn = self.enterContext(
            patch.object(subprocess, "Popen", side_effect=self.start_native)
        )

    def start_native(self, argv, **kwargs):
        program, manifest = Path(argv[0]), Path(argv[7])
        for copy, (original, pin) in (
            (program, self.args.native),
            (manifest, self.args.candidate_manifest),
        ):
            self.assertNotEqual(copy, original)
            self.assertEqual(sha256_file(copy), pin)
        self.assertEqual(
            argv[1:],
            [
                "gatt",
                "--port",
                self.board.port,
                "--probe-serial",
                str(self.board.probe_serial),
                "--manifest",
                str(manifest),
                "--pin",
                self.args.candidate_manifest[1],
                "--seconds",
                "60",
            ],
        )
        self.assertEqual(kwargs["stderr"], subprocess.DEVNULL)
        path = self.root / "plan.json"
        path.write_text(json.dumps(self.plan))
        return self.popen(
            [sys.executable, "-I", "-c", _CHILD, str(self.args.output), str(path)],
            **kwargs,
        )

    def start_central(self, argv, *, env):
        test = candidate_apple.TESTS[self.args.scene][1]
        self.assertEqual(
            argv, [str(self.binary), "--ignored", "--exact", test, "--nocapture"]
        )
        root = self.args.output
        for command, marker, _ in self.plan["steps"]:
            if command["op"] == "fault":
                for suffix in ("", "-rejected"):
                    (root / (marker + suffix)).write_text(env["BLENG_RF_SESSION"])
        if self.args.scene == "cancellation":
            (root / "cancelled").write_text(env["BLENG_RF_SESSION"])
        for name in ("subscription-enabled", "indication-enabled", "disposed"):
            (root / name).write_text(env["BLENG_RF_SESSION"])

        def communicate(*, timeout):
            (root / "central-exited").touch()
            return f"test {test} ... ok\ntest result: ok. 1 passed\n".encode(), None

        child = Mock(returncode=0)
        child.communicate.side_effect = communicate
        child.poll.return_value = 0
        return child

    def cancellation_plan(self):
        self.args.scene = "cancellation"
        req, _, responses = self.plan["steps"][1]
        req.update(decision="commit", defer=True, hold_ms=15000)
        pin = "f" * 64
        armed, held, terminal = responses
        armed["sequence"] = 1
        held.update(sequence=1, ticket_sha256=pin)
        terminal["receipt"].update(
            sequence=1, att_code=0, outcome="read-completed", ticket_sha256=pin
        )
        self.inspection["advertising"]["connection"]["database_epoch"] = 17
        self.inspection.update(records=0, evictions=0)
        self.plan.update(
            first="discovered",
            steps=[
                (req, "discovered", [armed, held]),
                ({"op": "release", "ticket_sha256": pin}, None, [terminal]),
                self.plan["steps"][-1],
            ],
        )
        return pin, terminal

    def test_cancellation_only_releases_the_witnessed_read_after_the_marker(self):
        pin, terminal = self.cancellation_plan()
        native.run(self.args)
        data = json.loads((self.args.output / "passed.json").read_bytes())
        self.assertEqual(data["facts"]["discovered"]["ticket_sha256"], pin)
        self.assertEqual(data["terminals"], [terminal["receipt"]])
        self.assertEqual(data["publications"], [])
        self.assertEqual(data["scene"], "cancellation")
        self.build.assert_called_once_with("rf_timeout")

    def test_release_cannot_accept_a_different_terminal_ticket(self):
        _, terminal = self.cancellation_plan()
        terminal["receipt"]["ticket_sha256"] = "b" * 64
        with self.assertRaises(EvidenceError):
            native.run(self.args)
        self.assertFalse((self.args.output / "passed.json").exists())

    def paired(self):
        native.run(self.args)
        root = self.args.output
        ref = self.root / "python"
        ref.mkdir()
        run = json.loads((root / "passed.json").read_bytes())
        session = str(uuid.uuid4())
        for path in root.iterdir():
            raw = path.read_bytes()
            if raw == run["session_id"].encode():
                (ref / path.name).write_text(session)
            elif path.name in (
                "host.log",
                "requested-write",
                "expected-read",
                "expected-notification",
            ):
                (ref / path.name).write_bytes(raw)
        attempt = {key: run[key] for key in ("slot", "scene", "host_manifest_sha256")}
        attempt.update(scope="nrfix-apple-comparison", protocol="candidate")
        (ref / "attempt.json").write_text(json.dumps(attempt))
        binding = {
            "boot": "07" * 16,
            "resource_identity": "jlink:123",
            "session_id": session,
        }
        (ref / "binding.json").write_text(json.dumps(binding))
        (ref / "close.json").write_text(
            json.dumps(
                {"generation": 17, "restarts": 1, "idle": True, "session_id": session}
            )
        )
        facts = deepcopy(run["facts"])
        for name, fact in facts.items():
            if isinstance(fact, dict):
                key = "ticket_sha256" if name == "discovered" else "status_sha256"
                fact[key] = _digest(("python-" + name).encode())
        if run["scene"] == "gatt":
            facts.update(notification=[1, 2, 16], indication=[2, 4, 17])
        python = attempt | {
            k: run[k]
            for k in (
                "central_sha256",
                "image_sha256",
                "profile_sha256",
                "sdk",
                "log_sha256",
            )
        }
        python.update(
            facts=facts,
            session_id=session,
            resume={"before": 0, "after": 1},
            binding_sha256=sha256_file(ref / "binding.json"),
            close_sha256=sha256_file(ref / "close.json"),
        )
        (ref / "passed.json").write_text(json.dumps(python))

        def compare():
            return native_compare.compare(
                root,
                sha256_file(root / "passed.json"),
                ref,
                sha256_file(ref / "passed.json"),
                source=self.args.source,
                binary=self.args.native[0],
                manifest=self.args.candidate_manifest[0],
                central=self.binary,
            )

        return run, compare

    def test_rehashed_profile_tail_must_match_the_installed_projection(self):
        source = self.args.source
        projection = source / "profile.bin"
        manifest = self.args.candidate_manifest[0]
        host = json.loads((source / "manifest.json").read_bytes())
        stage = self.root / "stage"
        stage.mkdir()
        binary, _, inputs = native._stage_inputs(self.args, stage)
        inputs.update(
            central_sha256=sha256_file(self.binary),
            profile_bin_sha256=sha256_file(projection),
        )
        native_compare._inputs(inputs, source, binary, manifest, self.binary)
        projection.write_bytes(projection.read_bytes() + b"foreign tail")
        host["files"]["profile.bin"] = sha256_file(projection)
        (source / "manifest.json").write_text(json.dumps(host))
        inputs["host_manifest_sha256"] = sha256_file(source / "manifest.json")
        with self.assertRaisesRegex(EvidenceError, "foreign projection"):
            native_compare._inputs(inputs, source, binary, manifest, self.binary)
        del inputs["profile_bin_sha256"]
        with self.assertRaisesRegex(EvidenceError, "foreign projection"):
            native_compare._inputs(inputs, source, binary, manifest, self.binary)
        self.args.pin = inputs["host_manifest_sha256"]
        with self.assertRaisesRegex(EvidenceError, "foreign projection"):
            native.run(self.args)
        self.build.assert_not_called()
        self.load.assert_not_called()
        self.spawn.assert_not_called()

    def test_offline_cancellation_checks_the_held_ticket_and_handoffs(self):
        self.cancellation_plan()
        run, compare = self.paired()
        self.assertEqual(compare()["scene"], "cancellation")
        root = self.args.output
        run["terminals"][0]["ticket_sha256"] = "b" * 64
        original = (root / "passed.json").read_bytes()
        (root / "passed.json").write_text(json.dumps(run))
        with self.assertRaises(EvidenceError):
            compare()
        (root / "passed.json").write_bytes(original)
        (root / "expected-read").write_bytes(b"other")
        with self.assertRaisesRegex(EvidenceError, "Central input"):
            compare()

    def test_offline_gatt_rejects_rehashed_evidence_and_executable_drift(self):
        run, compare = self.paired()
        self.assertEqual(compare()["scene"], "gatt")
        self.spawn.assert_called_once()
        root = self.args.output
        for row, key, value in (
            (run["terminals"][0], "sequence", True),
            (run["terminals"][3], "database_epoch", 17),
            (run["terminals"][2], "att_code", 0),
            (run["terminals"][1], "status_sha256", "a" * 64),
            (run["publications"][0]["transmission"], "completed_ms", 0),
            (run["publications"][1], "delivery", "notify"),
            (
                run["publications"][1],
                "status_sha256",
                run["terminals"][1]["status_sha256"],
            ),
            (run["close"]["advertising"]["connection"], "binding_sha256", "d" * 64),
            (run["close"], "generation", 18),
        ):
            with self.subTest(key=key), patch.dict(row, {key: value}):
                (root / "close.json").write_text(json.dumps(run["close"]))
                run["close_sha256"] = sha256_file(root / "close.json")
                (root / "passed.json").write_text(json.dumps(run))
                with self.assertRaises(EvidenceError):
                    compare()
        (root / "close.json").write_text(json.dumps(run["close"]))
        run["close_sha256"] = sha256_file(root / "close.json")
        (root / "passed.json").write_text(json.dumps(run))
        self.binary.write_bytes(b"different Central")
        with self.assertRaisesRegex(EvidenceError, "executable changed"):
            compare()

    def test_one_native_lease_four_rejections_two_publications_and_verified_close(self):
        args = self.args
        argv = [
            "native_apple",
            args.source,
            "--pin",
            args.pin,
            "--slot",
            "a",
            "--native",
            *args.native,
            "--candidate-manifest",
            *args.candidate_manifest,
            "--output",
            args.output,
        ]
        with (
            patch.object(sys, "argv", list(map(str, argv))),
            patch.object(sys, "platform", "darwin"),
            patch.object(native, "rf_runtime", nullcontext),
            patch("builtins.print") as output,
        ):
            native.main()
        self.build.assert_called_once_with(candidate_apple.TESTS["gatt"][0])
        self.central.assert_called_once()
        self.spawn.assert_called_once()
        self.load.assert_called_once_with(names=("dk_a",))
        self.mapping.assert_called_once_with((self.board,))
        self.lease.assert_not_called()
        result = args.output / "passed.json"
        output.assert_called_once_with(
            f"PASS native Apple GATT passed.json SHA256 {sha256_file(result)}"
        )
        report = json.loads(result.read_bytes())
        self.assertEqual(
            [r["database_epoch"] for r in report["terminals"]], [17, 17, 17, 18]
        )
        self.assertEqual(
            [r["delivery"] for r in report["publications"]], ["notify", "indicate"]
        )
        self.assertEqual(report["close"]["generation"], 19)
        for name, key in (
            ("attempt.json", "attempt"),
            ("host.log", "log"),
            ("close.json", "close"),
        ):
            self.assertEqual(report[key + "_sha256"], sha256_file(args.output / name))
        for file in args.output.iterdir():
            self.assertNotIn(b"private-", file.read_bytes())
        with self.assertRaises(FileExistsError):
            native.run(args)
        self.spawn.assert_called_once()

    def test_projection_pin_is_required_even_for_a_receipt_without_one(self):
        with self.assertRaisesRegex(EvidenceError, "foreign projection"):
            native._check_projection({}, "1" * 64, {})
        with self.assertRaises(EvidenceError):
            native._check_projection(
                {"profile_bin_sha256": "1" * 64},
                "1" * 64,
                {"profile_bin_sha256": "2" * 64},
            )

    def test_correctly_pinned_foreign_manifest_stops_before_device_selection(self):
        path = self.args.candidate_manifest[0]
        path.write_bytes(path.read_bytes() + b"\n")
        self.args.candidate_manifest[1] = sha256_file(path)
        with self.assertRaisesRegex(EvidenceError, "host and DK manifest mismatch"):
            native.run(self.args)
        self.load.assert_not_called()
        self.spawn.assert_not_called()

    def test_bad_pins_and_configured_profile_never_start_a_child(self):
        for name, change in (
            ("host", {"pin": "1" * 64}),
            ("native", {"native": [self.args.native[0], "2" * 64]}),
            (
                "candidate",
                {"candidate_manifest": [self.args.candidate_manifest[0], "3" * 64]},
            ),
            ("slot", {"slot": "b"}),
            ("board", {}),
        ):
            if name == "board":
                self.board.profile = (
                    candidate_replay._PROFILES / "multifunction-rf-v2-b.json"
                )
            args = SimpleNamespace(
                **(vars(self.args) | change | {"output": self.root / name})
            )
            with self.subTest(name=name), self.assertRaises(EvidenceError):
                native.run(args)
        self.spawn.assert_not_called()
        self.central.assert_not_called()
        self.mapping.assert_not_called()

    def test_foreign_terminal_aborts_by_eof_and_preserves_cleanup_failure(self):
        self.plan["steps"][0][2][-1]["receipt"]["after"] = "private-boot"
        self.plan["abort"] = 5
        with self.assertRaises(ExceptionGroup) as caught:
            native.run(self.args)
        self.assertEqual(len(caught.exception.exceptions), 2)
        self.spawn.assert_called_once()
        root = self.args.output
        self.assertTrue((root / "saw-eof").is_file())
        self.assertFalse((root / "passed.json").exists())
        self.assertEqual(
            json.loads((root / "failed.json").read_bytes()),
            {"stage": "gatt", "errors": ["EvidenceError", "EvidenceError"]},
        )

    def test_strict_acks_receipts_and_exit(self):
        steps = self.plan["steps"]
        notify = steps[3][2][0]["receipt"]
        for i, (row, changes) in enumerate(
            (
                (steps[0][2][1], {"sequence": True}),
                (steps[1][2][-1]["receipt"], {"att_code": 13}),
                (
                    steps[2][2][-1]["receipt"],
                    {"status_sha256": steps[0][2][-1]["receipt"]["status_sha256"]},
                ),
                (
                    steps[1][2][-1]["receipt"],
                    {"ticket_sha256": steps[0][2][-1]["receipt"]["ticket_sha256"]},
                ),
                (notify["transmission"], {"completed_ms": 29}),
                (notify["transmission"], {"pdu_sequence": 42}),
                (notify["transmission"], {"observation": 40}),
                (self.inspection, {"evictions": 31}),
                (self.inspection["advertising"], {"observed_ms": 60000}),
                (notify, {"database_after": 19}),
                (steps[4][2][-1]["receipt"], {"generation": 18}),
                (steps[5][2][0]["receipt"], {"transmission": None}),
                (self.inspection, {"idle": 1}),
                (self.inspection["advertising"], {"restarts": True}),
                (self.inspection["advertising"]["connection"], {"database_epoch": 18}),
                (self.inspection, {"manifest_sha256": "e" * 64}),
                (self.plan, {"exit": 4}),
            )
        ):
            self.args.output = self.root / str(i)
            with (
                self.subTest(i=i),
                patch.dict(row, changes),
                self.assertRaises(EvidenceError),
            ):
                native.run(self.args)
            self.assertFalse((self.args.output / "passed.json").exists())

    def test_unresponsive_child_gets_eof_and_a_bounded_grace_before_stop(self):
        child = MagicMock()
        self.spawn.side_effect = None
        self.spawn.return_value = child
        child.poll.return_value = None

        def stalled(*, timeout):
            child.stdin.close.assert_called_once_with()
            self.assertGreater(timeout, 0)
            raise subprocess.TimeoutExpired([self.board.port], timeout)

        child.wait.side_effect = stalled
        with (
            patch.object(native.host_command, "stop") as stop,
            self.assertRaises(ExceptionGroup) as caught,
            native._native(
                self.args.native[0], self.board, *self.args.candidate_manifest
            ),
        ):
            raise RuntimeError("Central failed")
        stop.assert_called_once_with(child, grace=2)
        self.assertEqual(
            native._errors(caught.exception), ["RuntimeError", "TimeoutError"]
        )

    def test_partial_overlong_and_duplicate_key_responses_are_bounded(self):
        read, write = os.pipe()
        with (
            os.fdopen(read, "rb", buffering=0) as source,
            os.fdopen(write, "wb", buffering=0) as sink,
        ):
            peer = native.NativePeer(
                SimpleNamespace(stdin=sink, stdout=source), None, "session"
            )
            sink.write(b'{"event":')
            with self.assertRaises(TimeoutError):
                peer._receive(time.monotonic() + 0.02)
            sink.write(b'"private-boot","event":"connected"}\n')
            with self.assertRaisesRegex(ValueError, "^invalid native response JSON$"):
                peer._receive(time.monotonic() + 1)
            peer.pending = b"x" * native._LINE
            with self.assertRaisesRegex(EvidenceError, "oversized"):
                peer._receive(time.monotonic() + 1)
