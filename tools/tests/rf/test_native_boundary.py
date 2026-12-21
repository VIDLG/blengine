"""Synthetic Python reference, RustBuild and one-shot DK process. No hardware."""

import subprocess
import tempfile
import time
import unittest
import uuid
from builtins import ExceptionGroup
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from tools.io import capture
from tools.io.digest import sha256_file
from tools.io.evidence_io import EvidenceError, canonical, strict_json
from tools.rf import candidate_compare, candidate_replay, managed_native, native_compare
from tools.rf.native_boundary import BoundaryVerifier, verify_edge
from tools.tests.support.apple_gatt import digest


def _store(path, document):
    path.write_bytes(canonical(document) + b"\n")
    return sha256_file(path)


class BoundaryTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.image = self.root / "image"
        self.reference = self.root / "reference"
        self.output = self.root / "edge.json"
        self.image.mkdir()
        self.reference.mkdir()
        profile = candidate_replay._PROFILES / "multifunction-rf-v2-a.json"
        projection = bytes.fromhex(sha256_file(profile))
        (self.root / "profile.bin").write_bytes(projection)
        (self.image / "profile.bin").write_bytes(projection)
        (self.image / "image.bin").write_bytes(b"BIN!")
        (self.image / "image.elf").write_bytes(b"ELF!")
        self.manifest = {
            "image_sha256": digest(b"identity"),
            "profile_sha256": sha256_file(profile),
            "profile_bin_sha256": digest(projection),
            "bin_sha256": digest(b"BIN!"),
            "elf_sha256": digest(b"ELF!"),
            "flash_span": 4,
            "inputs": {"rustflags": []},
        }
        program = self.root / "nrfix"
        program.write_bytes(b"scripted CLI")
        program.chmod(0o500)
        source = self.root / "source"
        source.write_bytes(b"worker")
        self.worker = source, sha256_file(source)
        self.snapshot = digest(b"opening")
        self.inputs = {
            "slot": "a",
            "sdk": {"version": "0.2.0", "sha256": digest(b"sdk")},
            "host_manifest_sha256": digest(b"host"),
            "candidate_manifest_sha256": _store(
                self.image / "manifest.json", self.manifest
            ),
            "native_sha256": sha256_file(program),
            "opening_snapshot_sha256": self.snapshot,
            **{
                key: self.manifest[key]
                for key in ("image_sha256", "profile_sha256", "profile_bin_sha256")
            },
        }
        staged = self.root / "candidate.json"
        _store(staged, self.manifest)
        self.peer = SimpleNamespace(
            inputs=self.inputs,
            program=program,
            manifest=staged,
            board=SimpleNamespace(
                name="dk_a",
                port="private-endpoint",
                probe_serial="123",
                profile=profile,
            ),
        )
        self.report = self.make_reference(strict_json(profile.read_bytes()))
        self.binding = (
            self.reference,
            _store(self.reference / "passed.json", self.report),
        )
        self.record = self.receipt(self.snapshot, 13)
        self.raw = canonical(self.record) + b"\n"
        self.stderr = b""
        self.child = Mock()
        self.child.wait.return_value = 0
        self.spawn = self.enterContext(
            patch.object(subprocess, "Popen", side_effect=self.launch)
        )
        self.deadline = time.monotonic() + 30

    def make_reference(self, profile):
        root = self.reference
        session = str(uuid.uuid4())
        attempt = {
            "scope": "nrfix-apple-comparison",
            "protocol": "candidate",
            "slot": "a",
            "host_manifest_sha256": self.inputs["host_manifest_sha256"],
            "scene": "cancellation",
        }
        _store(root / "attempt.json", attempt)
        for name in ("armed", "discovered", "held", "cancelled", "disposed"):
            (root / name).write_text(session)
        (root / "host.log").write_bytes(
            b"test cancels_only_the_queued_read ... ok\ntest result: ok. 1 passed\n"
        )
        self.device = {
            "resource_identity": "jlink:123",
            "boot": "09" * 16,
            "session_id": session,
        }
        close = {"session_id": session, "generation": 3, "idle": True, "restarts": 1}
        return attempt | {
            "session_id": session,
            "resume": {"before": 0, "after": 1},
            "sdk": self.inputs["sdk"],
            "image_sha256": self.inputs["image_sha256"],
            "profile_sha256": self.inputs["profile_sha256"],
            "log_sha256": sha256_file(root / "host.log"),
            "binding_sha256": _store(root / "binding.json", self.device),
            "close_sha256": _store(root / "close.json", close),
            "facts": {
                "discovered": {
                    "role": "read-only",
                    "request": "",
                    "before": candidate_compare._initial_read(profile),
                    "ticket_sha256": digest(b"ticket"),
                }
            },
        }

    def receipt(self, snapshot, generation, *, boot=9):
        binding = digest(
            b"nrfix:gatt:v1\0jlink:123\0"
            + bytes([boot]) * 16
            + generation.to_bytes(4, "little")
        )
        state = {
            "manifest_sha256": self.inputs["candidate_manifest_sha256"],
            "image_sha256": self.inputs["image_sha256"],
            "profile_sha256": self.inputs["profile_sha256"],
            "profile_bin_sha256": self.inputs["profile_bin_sha256"],
            "snapshot_sha256": snapshot,
            "generation": generation,
            "disconnects": 6,
            "records": 10,
            "evictions": 2,
            "idle": True,
            "observation_enabled": False,
        }
        return {
            "scope": "nrfix-native-dk-v1",
            "action": "verify",
            "worker_sha256": self.worker[1],
            "original_bin_sha256": digest(b"BIN!"),
            "readback_sha256": digest(b"BIN!"),
            "checked_flash_bytes": 4,
            "checkpoints": 1,
            "before_binding_sha256": binding,
            "after_binding_sha256": binding,
            "before": state,
            "after": state.copy(),
        }

    def verifier(self, **options):
        self.private = Path(
            self.enterContext(tempfile.TemporaryDirectory(dir=self.root))
        )
        return BoundaryVerifier(
            self.peer, self.image, self.worker, self.binding, self.private, **options
        )

    def launch(self, command, *, stdin, stdout, stderr, start_new_session):
        self.assertEqual(stdin, subprocess.DEVNULL)
        self.assertTrue(start_new_session)
        stdout.write(self.raw)
        stderr.write(self.stderr)
        return self.child

    def replay(self, pin, **options):
        return verify_edge(
            self.inputs,
            self.image,
            self.binding,
            self.worker[1],
            self.snapshot,
            self.output,
            pin,
            **options,
        )

    def idle(self, record):
        return self.device | {
            "scope": "nrfix-native-idle-binding-v1",
            "inspection": record["before"],
            "opening_binding_sha256": record["before_binding_sha256"],
        }

    def store_idle(self, proof):
        path = self.root / "idle.private"
        path.touch(mode=0o600)
        self.binding = path, _store(path, proof)
        return path

    def test_idle_binding_is_explicit_and_checks_each_real_boundary(self):
        python = self.binding
        pin = _store(self.output, self.record)
        with self.assertRaises(EvidenceError):
            self.replay(pin, binding_kind="rust-idle-v1")
        self.store_idle(self.idle(self.record))
        with self.assertRaises(EvidenceError):
            self.replay(pin)
        self.assertEqual(self.replay(pin, binding_kind="rust-idle-v1"), self.record)
        self.output.unlink()
        verifier = self.verifier(binding_kind="rust-idle-v1")
        verifier.check(self.snapshot, self.output, self.deadline)
        with self.assertRaises(EvidenceError):
            verifier.require_fresh(self.device["session_id"], str(uuid.uuid4()))
        later = digest(b"later")
        self.raw = canonical(self.receipt(later, 15, boot=8)) + b"\n"
        with self.assertRaises(EvidenceError):
            verifier.check(later, self.root / "next", self.deadline)
        self.assertFalse((self.root / "next").exists())
        # A repinned Python report cannot smuggle in the private Rust proof either.
        self.report["binding_sha256"] = _store(
            python[0] / "binding.json", self.idle(self.record)
        )
        self.binding = python[0], _store(python[0] / "passed.json", self.report)
        with self.assertRaises(EvidenceError):
            self.replay(pin)

    def test_swd_counters_cannot_drop_back_to_an_earlier_proof(self):
        earlier = self.receipt(digest(b"earlier"), 11)
        earlier["before"]["disconnects"] = 4
        self.store_idle(self.idle(earlier))
        verifier = self.verifier(binding_kind="rust-idle-v1")
        verifier.check(self.snapshot, self.output, self.deadline)
        later = digest(b"later")
        record = self.receipt(later, 15)
        for side in ("before", "after"):
            record[side]["disconnects"] = 5
        self.raw = canonical(record) + b"\n"
        with self.assertRaises(EvidenceError):
            verifier.check(later, self.root / "next", self.deadline)

    def test_repinning_cannot_repair_a_foreign_or_noncanonical_idle_proof(self):
        proof = self.idle(self.record)
        for change in (
            {"scope": "nrfix-apple-comparison"},
            {"extra": None},
            {"session_id": "00000000-0000-1000-8000-000000000001"},
            {"session_id": "AAAAAAAA-0000-4000-8000-000000000001"},
            {"session_id": uuid.uuid4().hex},
            {"resource_identity": "jlink:0123"},
            {"resource_identity": "jlink:0"},
            {"resource_identity": "jlink:１２３"},
            {"resource_identity": "jlink:124"},
            {"boot": "0" * 32},
            {"boot": "AB" * 16},
            {"boot": "09" * 15},
            {"opening_binding_sha256": "a" * 64},
        ):
            with self.subTest(change=change), self.assertRaises(EvidenceError):
                self.store_idle(proof | change)
                self.verifier(binding_kind="rust-idle-v1")
        state = proof["inspection"]
        for change in (
            {"advertising": None},
            {"extra": {}},
            {"idle": 1},
            {"observation_enabled": 0},
            {"observation_enabled": True},
            {"records": 10.0},
            {"evictions": 1},
            {"disconnects": True},
            {"generation": 13.0},
            {"snapshot_sha256": "0" * 64},
            *(
                {key: "a" * 64}
                for key in (
                    "manifest_sha256",
                    "image_sha256",
                    "profile_sha256",
                    "profile_bin_sha256",
                )
            ),
        ):
            with self.subTest(change=change), self.assertRaises(EvidenceError):
                self.store_idle(proof | {"inspection": state | change})
                self.verifier(binding_kind="rust-idle-v1")
        for key in state:
            self.store_idle(
                proof | {"inspection": {k: v for k, v in state.items() if k != key}}
            )
            with self.subTest(missing=key), self.assertRaises(EvidenceError):
                self.verifier(binding_kind="rust-idle-v1")
        self.store_idle(proof)
        for target, change in (
            (self.inputs, {"slot": "b"}),
            (vars(self.peer.board), {"probe_serial": "456"}),
            (self.inputs, {"session_id": proof["session_id"]}),
            (self.inputs, {"run_id": proof["session_id"]}),
        ):
            with patch.dict(target, change), self.assertRaises(EvidenceError):
                self.verifier(binding_kind="rust-idle-v1")
        self.spawn.assert_not_called()

    def test_private_idle_proof_refuses_links_permissions_and_ambiguous_json(self):
        path = self.store_idle(self.idle(self.record))
        raw = path.read_bytes()
        link = self.root / "alias"
        link.symlink_to(path)
        parent = self.root / "alias-dir"
        parent.symlink_to(self.root)
        pin = self.binding[1]
        for binding in (
            (link, pin),
            (parent / path.name, pin),
            (path, "f" * 64),
            (self.root, pin),
        ):
            with (
                patch.object(self, "binding", binding),
                self.assertRaises(EvidenceError),
            ):
                self.verifier(binding_kind="rust-idle-v1")
        link.unlink()
        link.hardlink_to(path)
        with self.assertRaises(EvidenceError):
            self.verifier(binding_kind="rust-idle-v1")
        link.unlink()
        for mode in (0o640, 0o604, 0o700):
            path.chmod(mode)
            with self.assertRaises(EvidenceError):
                self.verifier(binding_kind="rust-idle-v1")
        path.chmod(0o600)
        for data in (
            raw + b" " * 8192,
            raw + raw,
            raw.replace(b'"idle":true', b'"idle":true,"idle":true'),
            raw.replace(b'"disconnects":6', b'"disconnects":-0'),
            b'{"invalid":NaN}',
        ):
            path.write_bytes(data)
            self.binding = path, sha256_file(path)
            with self.assertRaises(EvidenceError):
                self.verifier(binding_kind="rust-idle-v1")
        self.spawn.assert_not_called()

    def test_idle_proof_must_precede_or_equal_the_exact_first_swd_before_phone(self):
        earlier = self.receipt(digest(b"earlier"), 11)
        self.store_idle(self.idle(earlier))
        pin = _store(self.output, self.record)
        self.assertEqual(self.replay(pin, binding_kind="rust-idle-v1"), self.record)
        for record, change in (
            (self.receipt(digest(b"future"), 14), {}),
            (self.receipt(digest(b"different"), 13), {}),
            (self.record, {"disconnects": 5}),
            (earlier, {"records": 11, "evictions": 3}),
            (earlier, {"disconnects": 7}),
            (self.receipt(digest(b"earlier"), 11, boot=8), {}),
        ):
            proof = self.idle(record)
            self.store_idle(proof | {"inspection": proof["inspection"] | change})
            with self.subTest(change=change), self.assertRaises(EvidenceError):
                self.replay(pin, binding_kind="rust-idle-v1")
        self.store_idle(self.idle(self.receipt(digest(b"future"), 14)))
        output = self.root / "batch"
        args = SimpleNamespace(
            output=output,
            binding=self.binding,
            binding_kind="rust-idle-v1",
            native=(self.peer.program, self.inputs["native_sha256"]),
            frozen_host=None,
            image=(self.image, self.inputs["candidate_manifest_sha256"]),
            worker=self.worker,
            platform="ios",
            app_tree_sha256="a" * 64,
            snapshot=self.snapshot,
            dk_a_identity=self.device["resource_identity"],
            timeout=60,
        )
        output.mkdir()
        with (
            patch.object(
                managed_native.native_mobile, "_peers", return_value=(self.peer, None)
            ),
            patch.object(managed_native.native_mobile, "_admit"),
            patch.object(managed_native.probe, "_open") as phone,
        ):
            batch = managed_native._Batch(args, self.root)
            with self.assertRaises(EvidenceError):
                batch.run()
            self.assertEqual(batch.stage, "initial-readback")
            self.spawn.assert_called_once()
            phone.assert_not_called()
            self.assertEqual(list((output / "boundaries").iterdir()), [])

    def test_a_future_python_close_also_fails_the_initial_readback(self):
        close = self.reference / "close.json"
        self.report["close_sha256"] = _store(
            close, strict_json(close.read_bytes()) | {"generation": 14}
        )
        self.binding = (
            self.reference,
            _store(self.reference / "passed.json", self.report),
        )
        with self.assertRaises(EvidenceError):
            self.verifier().check(self.snapshot, self.output, self.deadline)
        self.assertFalse(self.output.exists())

    def test_two_edges_use_exact_current_pins_and_only_the_private_worker(self):
        verifier = self.verifier()
        self.worker[0].unlink()
        record, pin = verifier.check(self.snapshot, self.output, self.deadline)
        self.assertEqual(record, self.record)
        self.assertEqual(pin, sha256_file(self.output))
        self.assertEqual(strict_json(self.output.read_bytes()), record)
        self.assertEqual(self.replay(pin), record)
        self.spawn.assert_called_once()
        command = self.spawn.call_args.args[0]
        self.assertEqual(command[:3], [str(self.peer.program), "dk", "verify"])
        options = dict(zip(command[3::2], command[4::2], strict=True))
        worker = Path(options["--worker"])
        self.assertEqual(worker.parent, self.private)
        self.assertEqual(sha256_file(worker), self.worker[1])
        self.assertEqual(len(command), 17)
        self.assertEqual(
            options,
            {
                "--worker": str(worker),
                "--worker-pin": self.worker[1],
                "--current": str(self.image),
                "--current-pin": self.inputs["candidate_manifest_sha256"],
                "--port": self.peer.board.port,
                "--probe-serial": "123",
                "--expect-snapshot": self.snapshot,
            },
        )
        next_snapshot = digest(b"closed")
        next_record = self.receipt(next_snapshot, 15)
        self.raw = canonical(next_record) + b"\n"
        second = self.root / "next.json"
        after, last_pin = verifier.check(next_snapshot, second, self.deadline)
        self.assertEqual(after, next_record)
        self.assertIn(next_snapshot, self.spawn.call_args.args[0])
        self.assertEqual(self.inputs["opening_snapshot_sha256"], self.snapshot)
        native_compare.verify_boundaries(
            {"before": record["before"], "after": after["after"]},
            self.device,
            (self.output, pin, second, last_pin, self.worker[1]),
            self.image,
            self.inputs["candidate_manifest_sha256"],
        )
        self.assertEqual(self.spawn.call_count, 2)

    def test_admission_rejects_foreign_peer_pins_or_failed_reference_before_spawn(self):
        for target, change in (
            (vars(self.peer.board), {"probe_serial": "321"}),
            (vars(self.peer.board), {"name": "dk_b"}),
            (self.inputs, {"slot": "b"}),
            (self.inputs, {"profile_sha256": "f" * 64}),
            (self.inputs, {"profile_bin_sha256": "f" * 64}),
            (self.inputs, {"candidate_manifest_sha256": "f" * 64}),
            (self.inputs, {"image_sha256": "f" * 64}),
            (self.inputs, {"host_manifest_sha256": "f" * 64}),
            (self.inputs, {"sdk": self.inputs["sdk"] | {"sha256": "f" * 64}}),
            (self.inputs, {"session_id": self.device["session_id"]}),
        ):
            with (
                self.subTest(keys=list(change)),
                patch.dict(target, change),
                self.assertRaises(EvidenceError),
            ):
                self.verifier()
        for field in ("worker", "binding"):
            with (
                patch.object(self, field, (getattr(self, field)[0], "e" * 64)),
                self.assertRaises(EvidenceError),
            ):
                self.verifier()
        (self.reference / "failed.json").touch()
        with self.assertRaises(EvidenceError):
            self.verifier()
        self.spawn.assert_not_called()

    def test_resealed_edge_rejects_wrong_boot_generation_flash_worker_and_counters(
        self,
    ):
        state = self.record["before"]
        for change in (
            {"action": "reset"},
            {"action": "install"},
            {"scope": "other"},
            {"worker_sha256": digest(b"other")},
            {"checkpoints": True},
            {"checkpoints": 2},
            {"original_bin_sha256": self.inputs["image_sha256"]},
            {"readback_sha256": self.inputs["image_sha256"]},
            {"checked_flash_bytes": 5},
            {"after_binding_sha256": "f" * 64},
            {"extra": "private-endpoint"},
            self.receipt(self.snapshot, 13, boot=8),
            {"after": state | {"disconnects": 7}},
            {"after": state | {"records": 11, "evictions": 3}},
        ):
            with self.subTest(keys=list(change)), self.assertRaises(EvidenceError):
                self.replay(_store(self.output, self.record | change))
        for change in (
            {"generation": 15},
            {"generation": True},
            {"idle": 1},
            {"idle": False},
            {"observation_enabled": True},
            {"records": -1},
            {"evictions": 1},
            {"disconnects": 6.0},
            {"snapshot_sha256": digest(b"different")},
            {"profile_bin_sha256": "e" * 64},
            {"manifest_sha256": "e" * 64},
            {"image_sha256": "e" * 64},
            {"profile_sha256": "e" * 64},
        ):
            row = self.record | {"before": state | change, "after": state | change}
            with self.subTest(keys=list(change)), self.assertRaises(EvidenceError):
                self.replay(_store(self.output, row))
        self.spawn.assert_not_called()

    def test_replay_checks_external_pins_and_actual_rustbuild_bytes(self):
        pin = _store(self.output, self.record)
        self.assertEqual(self.replay(pin), self.record)
        with self.assertRaises(EvidenceError):
            self.replay("a" * 64)
        for path in (
            self.image / "image.bin",
            self.image / "profile.bin",
            self.image / "image.elf",
            self.reference / "binding.json",
        ):
            original = path.read_bytes()
            path.write_bytes(b"FAKE")
            with self.subTest(file=path.name), self.assertRaises(EvidenceError):
                self.replay(pin)
            path.write_bytes(original)
        self.spawn.assert_not_called()

    def test_failed_or_ambiguous_cli_never_publishes_or_retries(self):
        valid = self.raw
        for status, raw, stderr in (
            (1, valid, b""),
            (0, valid, b"private-endpoint"),
            (0, valid + valid, b""),
            (0, valid.rstrip(), b""),
            (0, b"x" * 10000 + b"\n", b""),
            (0, b'{"action":"verify",' + valid[1:], b""),
            (0, canonical(self.record | {"action": "install"}) + b"\n", b""),
            (0, canonical(self.receipt(self.snapshot, 13, boot=7)) + b"\n", b""),
        ):
            self.raw, self.stderr = raw, stderr
            self.child.wait.return_value = status
            self.spawn.reset_mock()
            verifier = self.verifier()
            with self.subTest(status=status, length=len(raw)):
                for _ in range(2):
                    with self.assertRaises(EvidenceError):
                        verifier.check(self.snapshot, self.output, self.deadline)
                self.spawn.assert_called_once()
                self.assertFalse(self.output.exists())

    def test_cli_or_private_worker_drift_before_or_during_check_is_fatal(self):
        for cli in (True, False):
            for during in (True, False):
                verifier = self.verifier()
                path = self.peer.program if cli else next(self.private.iterdir())
                original = path.read_bytes()

                def replace(*, timeout=None, target=path):
                    target.unlink()
                    target.write_bytes(b"changed")
                    return 0

                self.spawn.reset_mock()
                if during:
                    self.child.wait.side_effect = replace
                else:
                    replace()
                with (
                    self.subTest(cli=cli, during=during),
                    self.assertRaises(EvidenceError),
                ):
                    verifier.check(self.snapshot, self.output, self.deadline)
                self.assertEqual(self.spawn.call_count, int(during))
                self.assertFalse(self.output.exists())
                path.write_bytes(original)
                path.chmod(0o500)

    def test_private_and_output_must_be_fresh_even_if_another_writer_races(self):
        with self.assertRaises(EvidenceError):
            BoundaryVerifier(
                self.peer, self.image, self.worker, self.binding, self.root
            )
        verifier = self.verifier()
        self.output.touch()
        with self.assertRaises(EvidenceError):
            verifier.check(self.snapshot, self.output, self.deadline)
        self.spawn.assert_not_called()
        self.output.unlink()

        def race(*, timeout):
            self.output.write_bytes(b"foreign")
            return 0

        self.child.wait.side_effect = race
        with self.assertRaises(EvidenceError):
            verifier.check(self.snapshot, self.output, self.deadline)
        self.assertEqual(self.output.read_bytes(), b"foreign")
        self.spawn.assert_called_once()

    def test_expiry_blocks_spawn_and_late_receipts(self):
        verifier = self.verifier()
        for deadline, error in ((0, TimeoutError), (float("inf"), EvidenceError)):
            with self.assertRaises(error):
                verifier.check(self.snapshot, self.output, deadline)
        self.spawn.assert_not_called()
        with patch.object(time, "monotonic", return_value=10) as clock:

            def late(*, timeout):
                self.assertEqual(timeout, 2)
                clock.return_value = 12
                return 0

            self.child.wait.side_effect = late
            with self.assertRaises(TimeoutError):
                verifier.check(self.snapshot, self.output, 12)
        self.assertFalse(self.output.exists())

    def test_expiry_at_commit_retracts_only_the_new_receipt(self):
        verifier = self.verifier()
        link = capture.os.link
        with patch.object(time, "monotonic", return_value=10) as clock:

            def expired(source, destination):
                link(source, destination)
                clock.return_value = 12

            with (
                patch.object(capture.os, "link", side_effect=expired),
                self.assertRaises(TimeoutError),
            ):
                verifier.check(self.snapshot, self.output, 12)
        self.assertFalse(self.output.exists())
        self.spawn.assert_called_once()

    def test_cleanup_error_preserves_both_failures_without_arguments(self):
        verifier = self.verifier()
        port = self.peer.board.port
        self.child.wait.side_effect = subprocess.TimeoutExpired([port], 1)
        with (
            patch(
                "tools.rf.native_boundary.host_command.stop", side_effect=OSError(port)
            ),
            self.assertRaises(ExceptionGroup) as caught,
        ):
            verifier.check(self.snapshot, self.output, self.deadline)
        primary, cleanup = caught.exception.exceptions
        self.assertIsInstance(primary, TimeoutError)
        self.assertIsInstance(cleanup, EvidenceError)
        self.assertNotIn(port, str(primary) + str(cleanup))
        self.assertFalse(self.output.exists())
        self.spawn.assert_called_once()

    def test_timeout_stops_owned_group_and_redacts_private_arguments(self):
        verifier = self.verifier()
        self.child.wait.side_effect = subprocess.TimeoutExpired(
            [self.peer.board.port], 1
        )
        log = StringIO()
        with (
            patch("tools.rf.native_boundary.host_command.stop") as stop,
            redirect_stdout(log),
            redirect_stderr(log),
            self.assertRaises(TimeoutError) as caught,
        ):
            verifier.check(self.snapshot, self.output, self.deadline)
        stop.assert_called_once_with(self.child, grace=2)
        self.assertNotIn(self.peer.board.port, str(caught.exception))
        self.assertEqual(log.getvalue(), "")
        self.assertFalse(self.output.exists())
        self.spawn.assert_called_once()
