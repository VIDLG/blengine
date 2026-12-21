"""Exercise the Apple retirement coordinator without launching any processes."""

import hashlib
import json
import os
import signal
import subprocess
import tempfile
import unittest
import uuid
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from nrfix.profile import ProfileSnapshot

from tools.fixture_runtime import pinned_wheel
from tools.io import host_command
from tools.io.digest import sha256_file
from tools.io.evidence_io import EvidenceError, canonical
from tools.rf import apple_watchdog, candidate_apple, candidate_replay
from tools.rf import native_retirement as scene


def store(path, value):
    path.write_bytes(canonical(value))
    return sha256_file(path)


class RetirementTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        host = self.root / "archive"
        host.mkdir()
        profile = candidate_replay._PROFILES / "multifunction-rf-v2-a.json"
        self.plan = ProfileSnapshot(profile.read_bytes()).plan
        sdk, _, _ = pinned_wheel()
        files = {}
        for name in candidate_replay._PAYLOAD | {
            sdk.name,
            "dk_access.py",
            "candidate_wire.py",
        }:
            raw = b"raise AssertionError('never execute archived code')"
            if name == sdk.name:
                raw = sdk.read_bytes()
            elif name == "profile.bin":
                raw = bytes.fromhex(sha256_file(profile))
            (host / name).write_bytes(raw)
            files[name] = sha256_file(host / name)
        image = {"image_sha256": "1" * 64, "profile_sha256": sha256_file(profile)}
        manifest = self.root / "candidate.json"
        dk = store(manifest, image | {"profile_bin_sha256": files["profile.bin"]})
        pin = store(
            host / "manifest.json",
            {
                "schema_version": 8,
                "artifact_sha256": dk,
                "image_sha256": image["image_sha256"],
                "files": files,
            },
        )
        binary = self.root / "native"
        binary.write_bytes(b"synthetic CLI")
        central = self.root / "central"
        central.write_bytes(b"synthetic Central")
        central.chmod(0o700)
        self.out = self.root / "run"
        self.private = self.root / "run.private"
        self.apple = self.private / "apple"
        self.witness = self.private / "witness.json"
        self.args = SimpleNamespace(
            source=host,
            slot="a",
            pin=pin,
            snapshot="2" * 64,
            output=self.out,
            candidate_manifest=(manifest, dk),
            native=(binary, sha256_file(binary)),
            central=(central, sha256_file(central)),
        )
        self.offline = SimpleNamespace(
            source=host,
            binary=binary,
            central=central,
            manifest=manifest,
            directory=self.out,
            binding=None,
        )
        self.before = image | {
            "manifest_sha256": dk,
            "snapshot_sha256": self.args.snapshot,
            "generation": 7,
            "disconnects": 2,
            "records": 10,
            "evictions": 2,
            "idle": True,
            "observation_enabled": False,
        }
        self.after = self.before | {
            "generation": 9,
            "disconnects": 3,
            "snapshot_sha256": "3" * 64,
        }
        self.record = {
            "version": 1,
            "connected": True,
            "manifest": dk,
            "opening": self.args.snapshot,
            "generation": 7,
            "continuity": [12] * 32,
            "challenge": [99] * 16,
            "binding": hashlib.sha256(
                b"nrfix:gatt:v1\0jlink:123\0"
                + bytes([9]) * 16
                + (7).to_bytes(4, "little")
            ).hexdigest(),
        }
        self.proof = {
            "scope": "nrfix-connected-retirement-v1",
            "opening_generation": 7,
            "opening_snapshot_sha256": self.args.snapshot,
            "lease_expired": True,
            "restarts": 1,
            "final_inspection": self.after.copy(),
        }
        board = SimpleNamespace(port="private-port", probe_serial="private-serial")
        self.device = self.enterContext(
            patch.object(
                scene.native,
                "_device",
                return_value=(board, profile.read_bytes(), self.plan),
            )
        )
        self.trace = []
        self.expiry = False
        self.owner = Mock(returncode=None)
        self.owner.poll.return_value = None
        self.owner.wait.side_effect = self.wait_owner
        self.exit_code = -15
        self.owner_output = b""
        self.central = Mock(returncode=0)
        self.central.poll.return_value = None
        self.central.communicate.side_effect = self.communicate
        self.start = self.enterContext(
            patch.object(host_command, "start", side_effect=self.start_central)
        )
        self.enterContext(patch.object(host_command, "stop"))
        self.spawn = self.enterContext(
            patch.object(subprocess, "Popen", side_effect=self.spawn_cli)
        )
        self.signal = apple_watchdog._signal
        self.enterContext(
            patch.object(apple_watchdog, "_signal", side_effect=self.release)
        )

    def wait_expiry(self):
        self.expiry = self.args.wait_expiry = True
        self.after["generation"] = 8
        self.proof.update(
            scope="nrfix-connected-expiry-v1",
            restarts=0,
            final_inspection=self.after.copy(),
        )
        self.clock = self.enterContext(
            patch.object(scene.time, "monotonic", return_value=100.0)
        )
        self.disconnected_at = 220.25
        self.finished_at = 220.5

    def spawn_cli(self, argv, *, stdin, stdout, stderr, start_new_session):
        action = argv[1]
        self.assertTrue(start_new_session)
        self.assertEqual(stdin, subprocess.DEVNULL)
        self.assertEqual(sha256_file(Path(argv[0])), self.args.native[1])
        self.assertEqual(sha256_file(Path(argv[7])), self.args.candidate_manifest[1])
        self.assertEqual(
            argv[2:10],
            [
                "--port",
                "private-port",
                "--probe-serial",
                "private-serial",
                "--manifest",
                argv[7],
                "--pin",
                self.args.candidate_manifest[1],
            ],
        )
        stderr.write(b"private-serial")
        if action == "serve-once":
            self.assertEqual(self.trace, ["inspect"])
            self.assertEqual(
                argv[10:],
                [
                    "--expect-snapshot",
                    self.args.snapshot,
                    "--witness",
                    str(self.witness),
                    "--seconds",
                    "45",
                ],
            )
            self.witness.touch(exist_ok=False, mode=0o600)
            stdout.write(self.owner_output)
            stdout.flush()
            return self.owner
        if action == "retirement":
            self.assertEqual(self.trace[-1], "Apple reaped")
            pin = sha256_file(self.witness)
            self.assertEqual(
                argv[10:],
                [
                    "--witness",
                    str(self.witness),
                    "--witness-pin",
                    pin,
                    "--wait-seconds",
                    "132",
                ],
            )
            row = self.proof | {"witness_sha256": pin}
        else:
            self.assertEqual((action, argv[10:]), ("inspect", []))
            if self.trace:
                self.assertEqual(self.trace[-1], "retirement")
            row = self.after if self.trace else self.before
        child = Mock()

        def finish(*, timeout):
            self.trace.append(action)
            stdout.write(canonical(row))
            child.returncode = 0
            return 0

        child.wait.side_effect = finish
        return child

    def start_central(self, argv, *, env):
        self.assertEqual(
            argv,
            [
                str(self.args.central[0]),
                "--ignored",
                "--exact",
                scene.pyo3_apple.TEST,
                "--nocapture",
            ],
        )
        self.assertEqual(Path(env["BLENG_RF_COORDINATION"]), self.apple)
        self.assertEqual(env["BLENG_RF_READ_ONCE"], "1")
        self.assertEqual(env["BLENG_RF_WAIT_OWNER_EXIT"], "1")
        self.assertEqual(env.get("BLENG_RF_WAIT_EXPIRY"), "1" if self.expiry else None)
        self.assertNotIn("BLENG_RF_STREAM", env)
        self.session = env["BLENG_RF_SESSION"]
        (self.apple / "read-verified").write_text(self.session)
        store(self.witness, self.record)
        self.trace.append("read")
        return self.central

    def wait_owner(self, *, timeout):
        self.assertFalse((self.apple / "owner-exited").exists())
        if self.owner.send_signal.called:
            self.owner.send_signal.assert_called_once_with(signal.SIGTERM)
            self.assertEqual(self.trace[-1], "read")
            self.trace.append("owner reaped")
        self.owner.returncode = self.exit_code
        self.owner.poll.return_value = self.exit_code
        return self.exit_code

    def release(self, root, name, session):
        self.assertEqual(
            (root, name, session), (self.apple, "owner-exited", self.session)
        )
        self.assertEqual(self.trace[-1], "owner reaped")
        self.signal(root, name, session)
        self.trace.append(name)
        if self.expiry:
            self.clock.return_value = self.disconnected_at
            (root / "expiry-disconnected").write_text(session)
        (root / "disposed").write_text(session)

    def communicate(self, *, timeout):
        if (self.apple / "disposed").exists():
            self.trace.append("Apple reaped")
        log = (
            b"connected: private-identity\nread-only=[52, 45, 41, 44, 5f, 31]\n"
            b"owner-exited\ndisconnecting\ndisconnect accepted\ndisconnected\ndisposed\n"
            b"test drives_the_multifunction_fixture ... ok\n"
            b"test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.00s\n"
        )
        if self.expiry:
            self.clock.return_value = self.finished_at
            log = log.replace(
                b"disconnecting\ndisconnect accepted\n",
                b"test drives_the_multifunction_fixture has been running for over 60 seconds\nexpiry-result=CBErrorDomain/7\nexpiry-disconnected\n",
            ).replace(b"2.00s", b"120.40s")
        return log, None

    def exercise(self):
        result = scene.run(self.args)
        self.assertEqual(
            self.trace,
            [
                "inspect",
                "read",
                "owner reaped",
                "owner-exited",
                "Apple reaped",
                "retirement",
                "inspect",
            ],
        )
        self.assertEqual(
            (result["generation"], result["closed"]), (7, 8 if self.expiry else 9)
        )
        self.assertEqual(
            result["scope"], scene.EXPIRY_SCOPE if self.expiry else scene.SCOPE
        )
        self.offline.pin = result.pop("sha256")
        self.assertEqual(scene.verify(self.offline), result)
        self.assertEqual(self.spawn.call_count, 4)
        self.device.assert_called_once()
        return json.loads((self.out / "passed.json").read_bytes())

    def test_sequential_reaping_and_private_logs(self):
        with patch.dict(
            os.environ, BLENG_RF_STREAM="indication", BLENG_RF_WAIT_EXPIRY="1"
        ):
            report = self.exercise()
        self.assertEqual(report["scope"], "nrfix-native-apple-retirement-v1")
        close = json.loads((self.out / "close.json").read_bytes())
        self.assertEqual(
            set(close),
            {
                "session_id",
                "before",
                "owner",
                "owner-exited",
                "disconnect",
                "retirement",
                "after",
            },
        )
        self.assertEqual(self.private.stat().st_mode & 0o777, 0o700)
        self.assertEqual(report["witness_sha256"], sha256_file(self.witness))
        self.assertIn(b"private-identity", (self.apple / "host.log").read_bytes())
        public = b"".join(path.read_bytes() for path in self.out.iterdir())
        for needle in (
            b"challenge",
            b"continuity",
            b"private-",
            b"jlink:",
            str(self.root).encode(),
        ):
            self.assertNotIn(needle, public)
        self.private.rename(self.root / "sealed")
        self.assertFalse(scene.verify(self.offline)["binding_verified"])
        with self.assertRaises(FileExistsError):
            scene.run(self.args)
        self.assertFalse((self.out / "failed.json").exists())

    def test_ordinary_central_drops_inherited_wait(self):
        self.start.side_effect = None
        self.start.return_value = self.central
        peer = SimpleNamespace(profile=self.plan, session_id=str(uuid.uuid4()))
        drive = Mock()
        with (
            patch.dict(
                os.environ, BLENG_RF_WAIT_OWNER_EXIT="1", BLENG_RF_WAIT_EXPIRY="1"
            ),
            patch.object(scene.time, "monotonic", return_value=100),
        ):
            candidate_apple.run_central(
                peer,
                self.args.central[0],
                self.root,
                scene.pyo3_apple.TEST,
                drive,
                extra_env={"BLENG_RF_READ_ONCE": "1"},
            )
        self.assertEqual(drive.call_args.args[-1], 190)
        self.assertNotIn("BLENG_RF_WAIT_OWNER_EXIT", self.start.call_args.kwargs["env"])
        self.assertNotIn("BLENG_RF_WAIT_EXPIRY", self.start.call_args.kwargs["env"])

    def test_expiry_waits_for_peer_before_reacquiring_and_verifies_offline(self):
        self.wait_expiry()
        with (
            patch.dict(
                os.environ, BLENG_RF_WAIT_EXPIRY="0", BLENG_RF_STREAM="indication"
            ),
            patch.object(
                apple_watchdog, "_wait_marker", wraps=apple_watchdog._wait_marker
            ) as wait,
        ):
            report = self.exercise()
        self.assertEqual(report["scope"], "nrfix-native-apple-expiry-v1")
        self.assertEqual(
            [(call.args[1], call.args[-1]) for call in wait.call_args_list[-2:]],
            [("expiry-disconnected", 245), ("disposed", 245)],
        )
        close = json.loads((self.out / "close.json").read_bytes())
        self.assertEqual(close["expiry-disconnected"], report["session_id"])
        self.assertEqual(close["expiry_result"], "CBErrorDomain/7")
        self.assertEqual(
            close["disconnect"],
            ["owner-exited", "expiry-disconnected", "disconnected", "disposed"],
        )
        self.assertEqual(
            (close["disconnected_ms"], close["elapsed_ms"]), (120250, 120500)
        )
        self.assertNotIn(b"disconnect accepted", (self.apple / "host.log").read_bytes())
        self.assertNotIn(b"private-identity", (self.out / "host.log").read_bytes())
        self.private.rename(self.root / "sealed")
        self.assertEqual(scene.verify(self.offline)["closed"], 8)

    def test_early_expiry_cannot_be_hidden_by_slow_disposal(self):
        self.wait_expiry()
        self.disconnected_at = 219.9
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertEqual(self.spawn.call_count, 2)
        self.assertFalse((self.out / "passed.json").exists())

    def test_expiry_rejects_late_central_exit(self):
        self.wait_expiry()
        self.finished_at = 236.0
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertEqual(self.spawn.call_count, 2)

    def test_expiry_rejects_active_disconnect_log_before_reacquisition(self):
        self.wait_expiry()

        def mixed(*, timeout):
            log, _ = self.communicate(timeout=timeout)
            return log.replace(
                b"owner-exited\n", b"owner-exited\ndisconnecting\ndisconnect accepted\n"
            ), None

        self.central.communicate.side_effect = mixed
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertEqual(self.spawn.call_count, 2)

    def test_expiry_rejects_foreign_marker(self):
        self.wait_expiry()

        def foreign(root, name, session):
            self.release(root, name, session)
            (root / "expiry-disconnected").write_text(str(uuid.uuid4()))

        with (
            patch.object(apple_watchdog, "_signal", side_effect=foreign),
            self.assertRaisesRegex(RuntimeError, "foreign"),
        ):
            scene.run(self.args)
        self.assertEqual(self.spawn.call_count, 2)

    def test_expiry_rejects_rehashed_active_proof_wrong_timing_or_nonidle_inspection(
        self,
    ):
        self.wait_expiry()
        report = self.exercise()
        close = json.loads((self.out / "close.json").read_bytes())
        proof = close["retirement"]
        for target, change in (
            (close, {"disconnect": scene.DISCONNECT}),
            (close, {"expiry-disconnected": str(uuid.uuid4())}),
            (close, {"expiry_result": "CBErrorDomain/6"}),
            (close, {"expiry_result": "CBATTErrorDomain/7"}),
            (close, {"elapsed_ms": 120000}),
            (close, {"elapsed_ms": 135001}),
            (close, {"elapsed_ms": 120500.0}),
            (close, {"disconnected_ms": 119999}),
            (close, {"disconnected_ms": True}),
            (close["owner"], {"connected": False}),
            (proof, {"scope": "nrfix-connected-retirement-v1"}),
            (proof, {"lease_expired": False}),
            (proof, {"restarts": 1}),
            (proof, {"restarts": False}),
            (proof["final_inspection"], {"idle": False}),
            (proof["final_inspection"], {"generation": 9}),
        ):
            with (
                self.subTest(change=change),
                patch.dict(target, change),
                self.assertRaises(EvidenceError),
            ):
                report["close_sha256"] = store(self.out / "close.json", close)
                self.offline.pin = store(self.out / "passed.json", report)
                scene.verify(self.offline)

    def test_expiry_cannot_be_relabelled_as_active_disconnect(self):
        self.wait_expiry()
        report = self.exercise()
        attempt = json.loads((self.out / "attempt.json").read_bytes())
        attempt["scope"] = report["scope"] = scene.SCOPE
        report["attempt_sha256"] = store(self.out / "attempt.json", attempt)
        self.offline.pin = store(self.out / "passed.json", report)
        with self.assertRaises(EvidenceError):
            scene.verify(self.offline)

    def test_expiry_requires_one_generation_and_one_disconnect_even_when_inspections_agree(
        self,
    ):
        self.wait_expiry()
        report = self.exercise()
        close = json.loads((self.out / "close.json").read_bytes())
        for change in ({"generation": 9}, {"disconnects": 2}, {"idle": False}):
            with (
                self.subTest(change=change),
                patch.dict(close["after"], change),
                patch.dict(close["retirement"]["final_inspection"], change),
                self.assertRaises(EvidenceError),
            ):
                report["close_sha256"] = store(self.out / "close.json", close)
                self.offline.pin = store(self.out / "passed.json", report)
                scene.verify(self.offline)

    def test_expiry_rejects_rehashed_short_rust_log(self):
        self.wait_expiry()
        report = self.exercise()
        path = self.out / "host.log"
        path.write_bytes(path.read_bytes().replace(b"120.40s", b"2.00s"))
        report["log_sha256"] = sha256_file(path)
        self.offline.pin = store(self.out / "passed.json", report)
        with self.assertRaises(EvidenceError):
            scene.verify(self.offline)

    def test_repinning_both_scopes_cannot_relabel_an_active_receipt(self):
        report = self.exercise()
        attempt = json.loads((self.out / "attempt.json").read_bytes())
        for scope in (scene.EXPIRY_SCOPE, "unsupported"):
            attempt["scope"] = report["scope"] = scope
            report["attempt_sha256"] = store(self.out / "attempt.json", attempt)
            self.offline.pin = store(self.out / "passed.json", report)
            with self.assertRaises(EvidenceError):
                scene.verify(self.offline)

    def test_old_witness_is_never_adopted(self):
        self.private.mkdir()
        pin = store(self.witness, self.record)
        with self.assertRaises(FileExistsError):
            scene.run(self.args)
        self.assertEqual(sha256_file(self.witness), pin)
        self.spawn.assert_not_called()

    def test_wrong_generation_never_signals_or_reacquires(self):
        self.record["generation"] += 1
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.owner.send_signal.assert_not_called()
        self.owner.wait.assert_called_once()
        self.assertEqual(self.spawn.call_count, 2)
        self.assertFalse((self.out / "passed.json").exists())
        self.assertTrue((self.out / "attempt.json").exists())
        self.assertNotIn(b"private", (self.out / "failed.json").read_bytes())

    def test_only_complete_connected_witness_is_eligible(self):
        for change in (
            {"connected": False},
            {"connected": 1},
            {"version": True},
            {"generation": 7.0},
            {"opening": "a" * 64},
            {"manifest": "b" * 64},
            {"binding": "0" * 64},
            {"challenge": [0] * 16},
            {"continuity": [1] * 31},
            {"challenge": [True] * 16},
            {"continuity": [256] * 32},
            {"unexpected": "private"},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                scene._witness(canonical(self.record | change), self.before)

    def check_failed_exit(self):
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertEqual(self.spawn.call_count, 2)
        self.assertFalse((self.apple / "owner-exited").exists())
        self.assertFalse((self.out / "passed.json").exists())

    def test_normal_exit_is_not_retirement(self):
        self.exit_code = 0
        self.check_failed_exit()

    def test_other_signal_cannot_release_apple(self):
        self.exit_code = -9
        self.check_failed_exit()

    def test_stdout_cannot_release_apple(self):
        self.owner_output = b"\n"
        self.check_failed_exit()

    def test_foreign_read_marker_never_signals(self):
        def start(argv, *, env):
            child = self.start_central(argv, env=env)
            (self.apple / "read-verified").write_text(str(uuid.uuid4()))
            return child

        self.start.side_effect = start
        with self.assertRaisesRegex(RuntimeError, "foreign"):
            scene.run(self.args)
        self.owner.send_signal.assert_not_called()

    def test_early_disposal_never_signals(self):
        def start(argv, *, env):
            child = self.start_central(argv, env=env)
            (self.apple / "disposed").write_text(self.session)
            return child

        self.start.side_effect = start
        self.check_failed_exit()
        self.owner.send_signal.assert_not_called()

    def test_witness_changed_at_reap_cannot_release_apple(self):
        def replace(*, timeout):
            store(self.witness, self.record | {"challenge": [5] * 16})
            return self.wait_owner(timeout=timeout)

        self.owner.wait.side_effect = replace
        self.check_failed_exit()

    def test_empty_then_partial_witness_is_not_a_signal(self):
        def start(argv, *, env):
            child = self.start_central(argv, env=env)
            self.witness.write_bytes(b"")
            return child

        chunks = iter((b'{"version":1,', canonical(self.record)))

        def progress(_):
            self.owner.send_signal.assert_not_called()
            self.witness.write_bytes(next(chunks))

        self.start.side_effect = start
        with patch.object(scene.time, "sleep", side_effect=progress):
            self.exercise()

    def test_disconnection_without_command_acceptance_stops_before_reacquisition(self):
        def fail(*, timeout):
            log, _ = self.communicate(timeout=timeout)
            return log.replace(b"disconnect accepted\n", b""), None

        self.central.communicate.side_effect = fail
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertEqual(self.spawn.call_count, 2)
        self.assertFalse((self.out / "passed.json").exists())

    def test_stale_opening_never_serves(self):
        self.before["snapshot_sha256"] = "b" * 64
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertEqual(self.trace, ["inspect"])
        self.start.assert_not_called()

    def test_rehashed_log_cannot_add_private_lines_or_change_the_read(self):
        report = self.exercise()
        path = self.out / "host.log"
        original = path.read_bytes()
        for altered in (
            b"private-identity\n" + original,
            original.replace(b"52,", b"51,"),
        ):
            path.write_bytes(altered)
            report["log_sha256"] = sha256_file(path)
            self.offline.pin = store(self.out / "passed.json", report)
            with self.assertRaises(EvidenceError):
                scene.verify(self.offline)

    def test_rehashed_documents_do_not_justify_another_lifecycle(self):
        report = self.exercise()
        close = json.loads((self.out / "close.json").read_bytes())
        proof = close["retirement"]
        for target, change in (
            (close, {"owner-exited": str(uuid.uuid4())}),
            (close, {"disconnect": ["disposed"]}),
            (close["owner"], {"returncode": 0}),
            (close["owner"], {"stdout_bytes": 1}),
            (close["owner"], {"connected": 1}),
            (close["before"], {"evictions": 1}),
            (proof, {"lease_expired": False}),
            (proof, {"restarts": True}),
            (proof, {"witness_sha256": "f" * 64}),
            (proof, {"opening_generation": 8}),
            (proof, {"scope": "nrfix-advertising-retirement-v1"}),
            (proof, {"scope": "nrfix-connected-expiry-v1"}),
            (proof, {"opening_snapshot_sha256": "b" * 64}),
            (proof, {"extra": 1}),
            (proof["final_inspection"], {"advertising": {}}),
            (close["after"], {"profile_bin_sha256": "1" * 64}),
            (close["after"], {"snapshot_sha256": "a" * 64}),
        ):
            with (
                self.subTest(change=change),
                patch.dict(target, change),
                self.assertRaises(EvidenceError),
            ):
                report["close_sha256"] = store(self.out / "close.json", close)
                self.offline.pin = store(self.out / "passed.json", report)
                scene.verify(self.offline)

    def test_agreeing_final_inspections_still_require_exact_deltas(self):
        report = self.exercise()
        close = json.loads((self.out / "close.json").read_bytes())
        for change in (
            {"generation": 8},
            {"disconnects": 2},
            {"records": 11, "evictions": 3},
            {"image_sha256": "5" * 64},
            {"observation_enabled": True},
            {"idle": False},
            {"snapshot_sha256": self.before["snapshot_sha256"]},
        ):
            with (
                self.subTest(change=change),
                patch.dict(close["after"], change),
                patch.dict(close["retirement"]["final_inspection"], change),
                self.assertRaises(EvidenceError),
            ):
                report["close_sha256"] = store(self.out / "close.json", close)
                self.offline.pin = store(self.out / "passed.json", report)
                scene.verify(self.offline)

    def test_binding_requires_independent_session_on_the_same_boot(self):
        report = self.exercise()
        reference = self.root / "reference"
        reference.mkdir()
        session = str(uuid.uuid4())
        attempt = {
            "scope": "nrfix-apple-comparison",
            "protocol": "candidate",
            "scene": "cancellation",
            "slot": "a",
            "host_manifest_sha256": self.args.pin,
        }
        store(reference / "attempt.json", attempt)
        for name in ("discovered", "armed", "held", "cancelled", "disposed"):
            (reference / name).write_text(session)
        (reference / "host.log").write_text(
            "test cancels_only_the_queued_read ... ok\ntest result: ok. 1 passed\n"
        )
        previous = attempt | {
            "session_id": session,
            "resume": {"before": 0, "after": 1},
            "log_sha256": sha256_file(reference / "host.log"),
            "close_sha256": store(
                reference / "close.json",
                {"session_id": session, "generation": 7, "restarts": 1, "idle": True},
            ),
            "facts": {
                "discovered": {
                    "role": "read-only",
                    "before": "524541445f31",
                    "request": "",
                    "ticket_sha256": "d" * 64,
                }
            },
            **{key: report[key] for key in ("sdk", "image_sha256", "profile_sha256")},
        }
        for boot in ("09", "08"):
            previous["binding_sha256"] = store(
                reference / "binding.json",
                {
                    "session_id": session,
                    "resource_identity": "jlink:123",
                    "boot": boot * 16,
                },
            )
            self.offline.binding = (
                reference,
                store(reference / "passed.json", previous),
            )
            if boot == "09":
                self.assertTrue(scene.verify(self.offline)["binding_verified"])
            else:
                with self.assertRaises(EvidenceError):
                    scene.verify(self.offline)
