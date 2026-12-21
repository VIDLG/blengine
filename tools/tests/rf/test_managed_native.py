"""Native RF entry, phone ownership and publication across a managed batch."""

import json
import tempfile
import time
import unittest
from builtins import BaseExceptionGroup
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import ANY, Mock, call, patch

from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.rf import (
    cli,
    managed_evidence,
    managed_native,
    native_mobile,
    probe,
    sequence,
)
from tools.tests.support.ios_session_evidence import SESSION_ID, write_json

OPENING = "a" * 64
AFTER_SCAN = "b" * 64
AFTER_IO = "c" * 64
APP_PIN = "d" * 64
PINS = {
    "--native": "1" * 64,
    "--frozen-host": "2" * 64,
    "--image": "3" * 64,
    "--worker": "4" * 64,
    "--binding": "5" * 64,
}


class ManagedNativeTests(unittest.TestCase):
    def stub(self, owner, name, **options):
        return self.enterContext(patch.object(owner, name, **options))

    def setUp(self):
        self.base = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.root = self.base / "output"
        self.stdout = self.enterContext(redirect_stdout(StringIO()))
        self.stderr = self.enterContext(redirect_stderr(StringIO()))
        self.events = []
        self.bad_snapshot = None
        self.peer = SimpleNamespace(
            inputs={"slot": "a", "opening_snapshot_sha256": OPENING}
        )
        self.peers = self.stub(native_mobile, "_peers", return_value=(self.peer, None))
        self.admit = self.stub(native_mobile, "_admit")
        self.verifier = self.stub(managed_native, "BoundaryVerifier")
        self.check = self.verifier.return_value.check
        self.check.side_effect = self.readback

        self.phone = Mock(device="test-phone", run_id=SESSION_ID)
        self.candidate = Mock()
        self.recheck = self.candidate.bind_native.return_value
        self.recheck.side_effect = lambda *, deadline: self.events.append("checkpoint")
        self.session = SimpleNamespace(
            session_id=SESSION_ID,
            attempt=self.root / "session" / SESSION_ID,
            app_id="dev.test.host",
            phone=self.phone,
            candidate=self.candidate,
            deadline=time.monotonic() + 1200,
            scenes_run=0,
        )
        self.open = self.stub(probe, "_open", side_effect=self.open_phone)
        self.close = self.stub(probe, "_close", side_effect=self.release_phone)
        self.execute = self.stub(
            native_mobile, "execute_managed_child", side_effect=self.child
        )
        # Keep the real selection, layout and session checks before publication.
        self.replay = self.stub(
            managed_evidence, "_replay", side_effect=self.replay_children
        )

    def open_phone(self, args, host):
        self.events.append("open")
        self.candidate.require_scan_handoff.return_value = {
            "platform": args.platform,
            "sha256": APP_PIN,
            "evidence_directory": str(self.session.attempt / "candidate"),
        }
        return self.session

    def release_phone(self, session, permission):
        self.events.append("release")
        write_json(session.attempt / "session.json", {"status": "released"})

    def readback(self, snapshot, path, deadline):
        self.events.append(("read", snapshot))
        if snapshot == self.bad_snapshot:
            raise TimeoutError("private readback failure")
        receipt = {"snapshot": snapshot}
        return receipt, publish_new_json(path, receipt)

    def child(self, args, inputs, peer, profile, session, guard, checkpoint, deadline):
        self.events.append((args.scene, args.snapshot))
        checkpoint()
        return [args.scene], {"scan": AFTER_SCAN, "io": AFTER_IO}[args.scene]

    def replay_children(self, index, args, root, edges, *, collect=None):
        self.assertIsNone(collect)
        self.events.append("verify")
        self.assertFalse((root / "index.json").exists())
        return 1, len(edges), self.check.call_args.args[0]

    def mobile_args(self, mode, platform="ios"):
        argv = [
            mode,
            "--surface",
            "rn",
            "--platform",
            platform,
            "--device",
            self.phone.device,
            "--output",
            str(self.root),
            "--authorize-install",
            "--authorize-fixture-start",
        ]
        if platform == "ios":
            return [*argv, "--app", "test.app", "--app-tree-sha256", APP_PIN]
        return [
            *argv,
            "--apk",
            "test.apk",
            "--apk-sha256",
            APP_PIN,
            "--authorize-bluetooth-permissions",
            "--use-root",
        ]

    def native_args(self, mode="sequence", platform="ios"):
        argv = [
            *self.mobile_args(mode, platform),
            "--fixture-backend",
            "native",
            "--dk-a-identity",
            "jlink:13",
            "--authorize-verify-flash",
            "--snapshot",
            OPENING,
        ]
        for flag, pin in PINS.items():
            argv.extend([flag, str(self.base / flag[2:]), pin])
        return argv + (
            ["--scene", "scan"] if mode == "scene" else ["--only", "io,scan"]
        )

    def rejected(self, argv, flag):
        with (
            redirect_stderr(StringIO()) as errors,
            self.assertRaises(SystemExit) as exit_,
        ):
            cli.main(argv)
        self.assertEqual(exit_.exception.code, 2)
        self.assertIn(flag, errors.getvalue())
        self.assertFalse(self.root.exists())
        self.peers.assert_not_called()
        self.open.assert_not_called()

    def failure(self):
        self.assertFalse((self.root / "index.json").exists())
        self.assertNotIn("index_sha256", self.stdout.getvalue())
        self.assertNotIn("scene_sequence=passed", self.stdout.getvalue())
        failure = json.loads((self.root / "failed.json").read_bytes())
        self.assertEqual(failure["status"], "failed")
        return failure

    def result(self, run):
        directory = self.root / run["scene"] / run["run_id"]
        self.assertEqual(
            sha256_file(directory / "manifest.json"), run["manifest_sha256"]
        )
        return json.loads((directory / "result.json").read_bytes())

    def test_scene_requires_an_explicit_backend_and_zephyr_rejects_native_inputs(self):
        legacy = self.stub(cli.ios_runner, "_run_parsed", return_value=7)
        argv = [
            *self.mobile_args("scene"),
            "--fixture-contract",
            "contract.json",
            "--fixture-profile",
            "profile.json",
            "--fixture-port",
            "test-port",
            "--fixture-resource-identity",
            "jlink:13",
        ]
        self.rejected(argv, "--fixture-backend")
        backend = ["--fixture-backend=zephyr-v2", "--reference-only"]
        self.assertEqual(cli.main(argv + backend), 7)
        self.rejected(argv + backend + ["--snapshot", OPENING], "--snapshot")
        self.rejected(
            argv + backend + ["--binding-kind=rust-idle-v1"], "--binding-kind"
        )
        self.assertEqual(legacy.call_count, 1)

    def test_standalone_probe_cannot_select_a_managed_binding(self):
        self.rejected(
            [
                *self.mobile_args("probe"),
                "--probe",
                "native",
                "--scene",
                "scan",
                "--dk-a-identity",
                "jlink:13",
                "--binding-kind=rust-idle-v1",
            ],
            "--binding-kind",
        )

    def test_native_rejects_mixed_or_ambiguous_arguments_before_admission(self):
        for extra in (
            ["--surface=flutter"],
            ["--platform", "ios"],
            ["--fixture-backend=zephyr-v2"],
            ["--fixture-backend", "native"],
            ["--fixture-port", "test-port"],
            ["--dk-b-identity", "jlink:14"],
            ["--scene", "scan"],
            ["--only=io"],
            ["--snapshot", AFTER_SCAN],
            ["--binding-kind=other"],
            ["--binding-kind=rust-idle-v1", "--binding-kind", "rust-idle-v1"],
            ["--binding-kind=rust-idle-v1", "--zephyr", "other"],
            ["--binding-kind=rust-idle-v1", "--dk-b-identity", "jlink:14"],
        ):
            with self.subTest(extra=extra):
                self.rejected(self.native_args() + extra, extra[0].split("=")[0])
        for mode in ("manual-bonding", "probe"):
            with self.subTest(mode=mode):
                self.rejected(
                    [*self.mobile_args(mode), "--fixture-backend", "native"],
                    "--fixture-backend",
                )

    def test_readback_consent_and_every_external_pin_are_required(self):
        for flag in (
            "--authorize-verify-flash",
            "--snapshot",
            "--app-tree-sha256",
            "--apk-sha256",
            *PINS,
        ):
            with self.subTest(flag=flag):
                argv = self.native_args(
                    platform="android" if flag == "--apk-sha256" else "ios"
                )
                start = argv.index(flag)
                if flag in PINS:
                    del argv[start + 2]
                    self.rejected(argv, flag)
                size = 1 if flag == "--authorize-verify-flash" else 2
                del argv[start : start + size]
                self.rejected(argv, flag)

    def test_explicit_native_android_scene_uses_pinned_inputs(self):
        self.assertEqual(
            cli.main(self.native_args("scene", "android")), 0, self.stderr.getvalue()
        )
        self.peers.assert_called_once_with(
            ANY,
            [str(self.base / "native"), PINS["--native"]],
            (
                [str(self.base / "frozen-host"), PINS["--frozen-host"]],
                [str(self.base / "image"), PINS["--image"]],
                OPENING,
            ),
        )
        self.admit.assert_called_once_with(self.peer, "jlink:13")
        self.verifier.assert_called_once_with(
            self.peer,
            self.base / "image",
            [str(self.base / "worker"), PINS["--worker"]],
            [str(self.base / "binding"), PINS["--binding"]],
            ANY,
        )
        index = json.loads((self.root / "index.json").read_bytes())
        self.assertEqual(index["mode"], "scene")
        self.assertEqual(
            index["selection"], {"scene": "scan", "tier": None, "only": None}
        )
        self.assertEqual(self.result(index["runs"][0])["apk_sha256"], APP_PIN)
        self.close.assert_called_once_with(self.session, None)

    def test_explicit_rust_identity_uses_the_managed_runner_and_marks_every_result(
        self,
    ):
        for mode, platform in (("scene", "android"), ("sequence", "ios")):
            with self.subTest(mode=mode):
                self.root = self.base / mode
                self.session.attempt = self.root / "session" / SESSION_ID
                argv = self.native_args(mode, platform) + [
                    "--binding-kind",
                    "rust-idle-v1",
                ]
                self.assertEqual(cli.main(argv), 0, self.stderr.getvalue())
                self.assertEqual(
                    self.verifier.call_args.kwargs, {"binding_kind": "rust-idle-v1"}
                )
                self.assertEqual(
                    self.replay.call_args.args[1].binding_kind, "rust-idle-v1"
                )
                index = json.loads((self.root / "index.json").read_bytes())
                self.assertEqual(index["scope"], "nrfix-native-managed-session-v2")
                self.assertEqual(index["binding_kind"], "rust-idle-v1")
                summary = json.loads(self.stdout.getvalue().splitlines()[-1])
                for row in (summary, *(self.result(run) for run in index["runs"])):
                    self.assertEqual(row["binding_kind"], "rust-idle-v1")
                    self.assertEqual(row["binding_sha256"], PINS["--binding"])
                    self.assertIs(row["apple_rf_reference_verified"], False)
                    self.assertNotIn("resource_identity", row)
        self.assertEqual(self.open.call_count, 2)
        self.assertEqual(self.check.call_count, 5)

    def test_sequence_binds_one_process_and_hands_each_verified_snapshot_to_the_next_scene(
        self,
    ):
        self.assertEqual(cli.main(self.native_args()), 0, self.stderr.getvalue())
        self.open.assert_called_once_with(ANY, probe.HOSTS["rn"])
        self.close.assert_called_once_with(self.session, None)
        self.assertEqual(self.session.scenes_run, 2)
        self.assertEqual(
            self.events,
            [
                ("read", OPENING),
                "open",
                "checkpoint",
                ("scan", OPENING),
                "checkpoint",
                ("read", AFTER_SCAN),
                "checkpoint",
                ("io", AFTER_SCAN),
                "checkpoint",
                ("read", AFTER_IO),
                "release",
                "verify",
            ],
        )
        path = self.root / "index.json"
        index = json.loads(path.read_bytes())
        summary = json.loads(self.stdout.getvalue().splitlines()[-1])
        self.assertEqual(summary["index_sha256"], sha256_file(path))
        self.assertEqual(index["session_id"], SESSION_ID)
        self.assertEqual(index["selection"]["only"], "io,scan")
        journal = list(
            map(json.loads, (self.root / "progress.jsonl").read_bytes().splitlines())
        )
        timings = [row for row in journal if row["event"] == "phase"]
        self.assertEqual(
            [row["phase"] for row in timings],
            ["staging", "initial-readback", "open-phone"]
            + ["admission", "execution", "readback"] * 2
            + ["release-phone", "verify-session"],
        )
        self.assertTrue(all(row["duration_ms"] >= 0 for row in timings))
        self.assertEqual(journal[-1]["event"], "managed")
        self.assertEqual(journal[-1]["status"], "passed")
        self.assertGreaterEqual(
            journal[-1]["duration_ms"], sum(row["duration_ms"] for row in timings)
        )
        self.assertNotIn("duration_ms", index)
        self.assertNotIn("duration_ms", summary)
        self.assertEqual(
            index["boundaries"],
            [sha256_file(self.root / "boundaries" / f"{i:02d}.json") for i in range(3)],
        )
        runs = index["runs"]
        self.assertEqual([run["scene"] for run in runs], ["scan", "io"])
        self.assertNotEqual(runs[0]["run_id"], runs[1]["run_id"])
        handoffs = []
        checkpoints = []
        for run, opening, invocation in zip(
            runs, (OPENING, AFTER_SCAN), self.execute.call_args_list, strict=True
        ):
            args, _, peer, profile, session, _, _, deadline = invocation.args
            self.assertIs(session, self.session)
            self.assertIs(peer, self.peer)
            self.assertIs(profile, self.admit.return_value)
            self.assertEqual(args.output, self.root / run["scene"] / run["run_id"])
            result = self.result(run)
            self.assertEqual(result["session_id"], SESSION_ID)
            self.assertEqual(result["opening_snapshot_sha256"], opening)
            self.assertEqual(result["app_tree_sha256"], APP_PIN)
            handoffs.append(
                call(
                    phone=self.phone,
                    run_id=run["run_id"],
                    app_id=session.app_id,
                    deadline=deadline,
                )
            )
            checkpoints.extend([call(deadline=deadline)] * 2)
        self.candidate.bind_native.assert_called_once_with(
            require_owner=self.phone.require_owner,
            deadline=self.execute.call_args_list[0].args[-1],
        )
        self.assertEqual(self.candidate.require_scan_handoff.call_args_list, handoffs)
        self.assertEqual(self.recheck.call_args_list, checkpoints)

    def test_second_scene_rechecks_the_bound_process_before_touching_the_dk(self):
        self.recheck.side_effect = [None, None, PermissionError("process changed")]
        self.assertEqual(cli.main(self.native_args()), 2)
        first, second = self.failure()["runs"]
        self.assertEqual(self.result(first)["status"], "passed")
        result = self.result(second)
        self.assertEqual(result["pending_stage"], "io/admission")
        self.assertEqual(result["errors"], "PermissionError")
        self.candidate.bind_native.assert_called_once()
        self.execute.assert_called_once()
        self.assertEqual(self.check.call_count, 2)
        self.assertEqual(self.session.scenes_run, 1)
        self.close.assert_called_once_with(self.session, None)

    def deliver(self, order):
        run_sequence = sequence.run_sequence
        self.stub(
            sequence,
            "run_sequence",
            side_effect=lambda **kw: run_sequence(**(kw | {"order": order})),
        )
        self.assertEqual(cli.main(self.native_args()), 2)
        self.close.assert_called_once_with(self.session, None)
        self.replay.assert_not_called()
        return self.failure()

    def test_out_of_order_dispatch_stops_before_binding_or_running_a_child(self):
        failure = self.deliver(("io", "scan"))
        self.assertEqual(failure["runs"], [])
        self.assertEqual(failure["errors"], "EvidenceError")
        self.candidate.bind_native.assert_not_called()
        self.execute.assert_not_called()

    def test_passing_prefix_cannot_publish_an_incomplete_selection(self):
        failure = self.deliver(("scan",))
        self.assertEqual([run["scene"] for run in failure["runs"]], ["scan"])
        self.assertEqual(self.result(failure["runs"][0])["status"], "passed")
        self.assertIn("skipped=io", self.stderr.getvalue())

    def test_failed_initial_readback_never_opens_the_phone(self):
        self.bad_snapshot = OPENING
        self.assertEqual(cli.main(self.native_args()), 2)
        failure = self.failure()
        self.assertEqual(failure["pending_stage"], "initial-readback")
        self.assertEqual(failure["boundaries"], [])
        self.open.assert_not_called()
        self.close.assert_not_called()
        self.execute.assert_not_called()

    def stopped_child(self):
        self.assertEqual(cli.main(self.native_args()), 2)
        failure = self.failure()
        self.assertEqual([run["scene"] for run in failure["runs"]], ["scan"])
        self.assertEqual(
            failure["boundaries"], [sha256_file(self.root / "boundaries" / "00.json")]
        )
        self.assertFalse((self.root / "io").exists())
        self.execute.assert_called_once()
        self.close.assert_called_once_with(self.session, None)
        self.assertEqual(self.session.scenes_run, 0)
        self.replay.assert_not_called()
        result = self.result(failure["runs"][0])
        self.assertEqual(result["status"], "failed")
        return failure, result

    def test_child_failure_seals_the_error_and_stops_before_readback_or_next_scene(
        self,
    ):
        self.execute.side_effect = ValueError("private child failure")
        _, result = self.stopped_child()
        self.assertEqual(result["pending_stage"], "scan/execution")
        self.assertEqual(result["errors"], "ValueError")
        self.check.assert_called_once()

    def test_failed_closing_readback_keeps_trace_and_stops_before_next_scene(self):
        self.bad_snapshot = AFTER_SCAN
        _, result = self.stopped_child()
        self.assertEqual(result["pending_stage"], "scan/readback")
        self.assertEqual(result["errors"], "TimeoutError")
        self.assertEqual(result["trace"], ["scan"])
        self.assertEqual(self.check.call_count, 2)

    def test_release_failure_prevents_success_even_after_all_children_pass(self):
        self.close.side_effect = RuntimeError("private cleanup failure")
        self.assertEqual(cli.main(self.native_args()), 2)
        failure = self.failure()
        self.assertEqual(failure["pending_stage"], "release-phone")
        journal = (self.root / "progress.jsonl").read_bytes().splitlines()
        phase = json.loads(journal[-2])
        self.assertEqual(phase["event"], "finished")
        self.assertEqual(phase["status"], "passed")
        terminal = json.loads(journal[-1])
        self.assertEqual(terminal["event"], "managed")
        self.assertEqual(terminal["status"], "failed")
        self.assertGreaterEqual(terminal["duration_ms"], 0)
        self.assertNotIn(b"private", journal[-1])
        self.assertEqual(
            [self.result(run)["status"] for run in failure["runs"]],
            ["passed", "passed"],
        )
        self.close.assert_called_once_with(self.session, None)
        self.replay.assert_not_called()
        self.assertNotIn("scene_sequence=passed", self.stdout.getvalue())

    def test_release_error_preserves_the_failed_child_and_its_manifest(self):
        self.execute.side_effect = ValueError("private child failure")
        self.close.side_effect = OSError("private cleanup failure")
        failure, result = self.stopped_child()
        self.assertEqual(result["errors"], "ValueError")
        self.assertEqual(failure["errors"], ["ValueError", "OSError"])
        self.assertNotIn("private", self.stderr.getvalue())

    def test_interruption_and_release_error_survive_together(self):
        primary = KeyboardInterrupt("private interruption")
        cleanup = OSError("private cleanup failure")
        self.execute.side_effect = primary
        self.close.side_effect = cleanup
        with self.assertRaises(BaseExceptionGroup) as raised:
            cli.main(self.native_args())
        self.assertEqual(raised.exception.exceptions, (primary, cleanup))
        self.close.assert_called_once_with(self.session, None)
        failure = self.failure()
        self.assertEqual(failure["errors"], ["KeyboardInterrupt", "OSError"])
        self.assertEqual(self.result(failure["runs"][0])["errors"], "KeyboardInterrupt")
        self.assertNotIn("private", self.stderr.getvalue())

    def test_existing_root_is_untouched_even_on_failure(self):
        self.root.mkdir()
        self.assertEqual(cli.main(self.native_args()), 2)
        self.assertEqual(list(self.root.iterdir()), [])
        marker = self.root / "index.json"
        marker.write_bytes(b"previous run")
        self.assertEqual(cli.main(self.native_args()), 2)
        self.assertEqual(list(self.root.iterdir()), [marker])
        self.assertEqual(marker.read_bytes(), b"previous run")
        self.peers.assert_not_called()
        self.verifier.assert_not_called()
        self.open.assert_not_called()
