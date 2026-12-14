"""Offline restoration experiment through the CLI, with no physical transports."""

from __future__ import annotations

import hashlib
import io
import json
import plistlib
import signal
import tempfile
import time
import unittest
import uuid
from contextlib import redirect_stderr, redirect_stdout
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from tests.peripherals.nrftest_fixture import profile

from tools.rf import probe_ios_restore as restore


class RestorationTests(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.output = root / "output"
        self.device = "00000000-1234567890ABCDEF"
        self.app = root / "Test.app"
        self.app.mkdir()
        (self.app / "Info.plist").write_bytes(
            plistlib.dumps({"UIBackgroundModes": ["bluetooth-central"]})
        )
        self.digest = restore.fingerprint(self.app)
        self.argv = [
            "--surface",
            "tauri",
            "--platform",
            "ios",
            "--probe",
            "restore",
            "--device",
            self.device,
            "--output",
            str(self.output),
            "--app",
            str(self.app),
            "--app-tree-sha256",
            self.digest,
            "--dk-a-identity",
            "usb:A",
            "--authorize-install",
            "--authorize-fixture-start",
            "--authorize-owned-crash",
        ]
        self.clock = time.monotonic()
        self.enterContext(patch.object(time, "monotonic", lambda: self.clock))
        self.enterContext(patch.object(time, "sleep", self.advance))
        self.calls = []
        self.bundle = restore.probe_tauri.ios_app_id()
        self.core = str(uuid.uuid4())
        self.boot_id = str(uuid.uuid4())
        self.executable = "file:///private/var/app/installed/Test.app/Test"
        self.pid = 41
        self.new_pid = 42
        self.signal_pid = None
        self.missing = set()
        self.callback_changes = {}
        self.phone = Mock(run_id=str(uuid.uuid4()), document={"status": "held"})
        self.phone.finish_observation.side_effect = self.finish
        self.candidate = Mock(
            install_receipt=root / "install.json", launch_receipt=root / "launch.json"
        )
        self.candidate.finalize.side_effect = lambda *a, **kw: setattr(
            self, "pid", None
        )
        self.candidate.identity = restore.sdk.IosAppIdentity(
            self.device,
            self.core,
            self.phone.run_id,
            self.bundle,
            self.pid,
            str(uuid.uuid4()),
            self.executable,
            self.receipt(
                self.candidate.install_receipt,
                ["devicectl", "device", "install", "app", "--device", self.device],
            ),
            self.receipt(
                self.candidate.launch_receipt,
                ["devicectl", "device", "process", "launch", "--device", self.device],
            ),
        )
        self.checkpoint = Mock(side_effect=lambda **_: self.calls.append("checkpoint"))
        self.candidate.bind_native.return_value = self.checkpoint
        self.session = SimpleNamespace(
            session_id=self.phone.run_id,
            phone=self.phone,
            candidate=self.candidate,
            attempt=self.output / "session",
            app_id=self.bundle,
            deadline=self.clock + 360,
            scenes_run=0,
            frozen=self.app,
            app_tree_sha256=self.digest,
        )
        self.peer = Mock()
        self.peer.target = SimpleNamespace(
            session_id="a",
            resource_identity="usb:A",
            advertising_policy="one-shot",
            contract=Mock(),
            profile_path=root / "frozen-profile.json",
        )
        self.profile = profile.multifunction_profile("a")
        self.load_profile = self.enterContext(
            patch.object(
                restore.fixture_session,
                "load_session_profile",
                return_value=self.profile,
            )
        )
        self.link = bytes.fromhex("01010203040506")
        self.peer.fixture._single_observed_peer.return_value = self.link
        self.peer.fixture.drop_peer.side_effect = self.drop
        self.peer.fixture.settle_no_peer.side_effect = lambda **_: self.calls.append(
            "disconnected"
        )
        self.peer.fixture.advertising_state.return_value.advertising = False
        self.peer.fixture.peer_present.return_value = False
        self.peer.fixture.withdraw_advertising.side_effect = lambda **_: (
            self.calls.append("withdraw")
        )
        self.peer.fixture.resume_advertising.side_effect = self.resume
        self.peer.close.side_effect = lambda _: self.calls.append("close DK")
        self.prepare = self.enterContext(
            patch.object(
                restore,
                "prepare_peers",
                return_value={"a": (self.peer.target, Mock())},
            )
        )
        self.enterContext(patch.object(restore, "start_peer", return_value=self.peer))
        self.open = self.enterContext(
            patch.object(restore.probe, "_open", side_effect=self.open_session)
        )
        self.ipc = self.enterContext(
            patch.object(restore.app_ipc, "run_harness_plan", side_effect=self.plan)
        )
        self.background = self.enterContext(
            patch.object(
                restore.app_ipc,
                "background_app",
                side_effect=lambda *a, **kw: self.calls.append("background"),
            )
        )
        self.enterContext(
            patch.object(restore.sdk, "run_logged", side_effect=self.command)
        )

    def advance(self, seconds):
        self.clock += seconds

    def open_session(self, args, host):
        self.assertIs(host, restore.probe.HOSTS["tauri"])
        self.assertEqual(args.app_tree_sha256, self.digest)
        self.session.attempt.mkdir()
        return self.session

    def finish(self, primary, *, finalize_owned):
        try:
            finalize_owned()
        except (RuntimeError, TimeoutError) as error:
            self.phone.document["status"] = "quarantined"
            return [str(error)]
        self.calls.append("release phone")
        self.phone.document["status"] = "released"
        return []

    def receipt(self, path, arguments, **values):
        data = {
            "info": {
                "arguments": arguments,
                "outcome": "success",
                "commandType": ".".join(arguments[:4]),
            },
            "result": {"deviceIdentifier": self.core, **values},
        }
        path.write_text(json.dumps(data))
        return hashlib.sha256(path.read_bytes()).hexdigest()

    def plan(self, **options):
        self.assertFalse(options["launch"])
        plan = options["plan"]
        self.plan_document = plan
        self.run_id = plan["run_id"]
        self.assertEqual(str(uuid.UUID(self.run_id)), self.run_id)
        self.assertTrue(plan["sequenced_handoffs"])
        steps = plan["steps"]
        self.assertEqual(steps[-5]["action"], "withdraw")
        self.assertEqual(steps[-4]["text"], "Connect")
        self.assertEqual(steps[-4]["within_text"], self.profile.local_name)
        self.assertEqual(
            [s["contains"] for s in steps if s.get("id") == "advertisement"],
            [self.profile.local_name],
        )
        self.assertEqual(steps[-3]["id"], "pending-operation")
        self.assertGreater(steps[-3]["timeout_ms"], 0)
        self.assertEqual(steps[-2]["contains"], "connecting")
        self.assertEqual(steps[-1]["op"], "background")
        self.assertEqual(steps[0]["action"], "hold-arm")
        options["on_handoff"]("hold-arm")
        options["on_handoff"]("withdraw")
        self.calls.append("pending")
        options["on_background"](steps[-1]["for"])
        self.fail("acknowledged final handoff")

    def resume(self, *, expect_adoption, deadline):
        self.assertTrue(expect_adoption)
        self.assertEqual(deadline, self.clock + 60)
        self.calls.append("resume")
        self.pid = self.new_pid

    def drop(self, *, deadline):
        self.assertEqual(self.pid, 42)
        self.assertEqual(self.phone.document["status"], "held")
        self.assertTrue(self.clock < deadline <= self.session.deadline)
        self.calls.append("drop")
        return self.link

    def command(self, cmd, *, timeout, **_kwargs):
        def arg(flag):
            return cmd[cmd.index(flag) + 1]

        self.assertEqual(arg("--device"), self.device)
        self.assertTrue(0 < timeout <= 5)
        action = cmd[4]
        self.calls.append(action)
        values = {}
        if action == "signal":
            self.assertEqual(arg("--pid"), "41")
            self.assertEqual(arg("--signal"), str(int(signal.SIGABRT)))
            self.assertEqual(arg("--timeout"), "5")
            self.pid = self.signal_pid
            if getattr(self, "interrupt_signal", False):
                raise TimeoutError("unknown signal outcome")
        elif action == "processes":
            rows = [{"processIdentifier": 1, "executable": "file:///sbin/launchd"}]
            if self.pid:
                rows.append(
                    {"processIdentifier": self.pid, "executable": self.executable}
                )
            values["runningProcesses"] = rows
        elif action == "terminate":
            self.assertEqual(arg("--pid"), "42")
            self.pid = None
        elif action == "to":
            self.assertEqual(arg("--destination"), restore.ARM)
            marker = json.loads(Path(arg("--source")).read_bytes())
            self.assertEqual(set(marker), {"run_id", "expires_unix_ms"})
            self.assertEqual(marker["run_id"], self.run_id)
            self.assertIs(type(marker["expires_unix_ms"]), int)
            if marker["expires_unix_ms"]:
                self.assertGreater(marker["expires_unix_ms"], time.time() * 1000)
            self.marker = marker
        elif action == "from" and arg("--source") == restore.app_ipc.PLAN_NAME:
            Path(arg("--destination")).write_text(json.dumps(self.plan_document))
        elif action == "from" and arg("--source") == restore.ARM:
            Path(arg("--destination")).write_text(json.dumps(self.marker))
        elif action == "from":
            phase = "boot" if arg("--source").endswith("-boot.json") else "callback"
            self.assertEqual(
                arg("--source"),
                f"Documents/bleng-restoration-{self.run_id}-{phase}.json",
            )
            if phase in self.missing:
                return SimpleNamespace(returncode=1)
            record = {
                "run_id": self.run_id,
                "boot_id": self.boot_id,
                "pid": 42,
                "retained_peer_count": 0,
            }
            if phase == "callback":
                record.update(retained_peer_count=1)
                record.update(self.callback_changes)
            Path(arg("--destination")).write_text(json.dumps(record))
        else:
            self.fail(f"unexpected command {cmd}")
        self.receipt(Path(arg("--json-output")), cmd[1:], **values)
        return SimpleNamespace(returncode=0)

    def execute(self, success=False):
        with redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
            code = restore.main(self.argv)
        result = json.loads((self.output / "result.json").read_bytes())
        self.assertEqual(code, 0 if success else 1, result)
        self.assertEqual(result["status"], "passed" if success else "failed")
        self.assertEqual(result["host_gate_status"], "pending")
        self.assertTrue((self.output / "manifest.json").is_file())
        self.assertLessEqual(self.calls.count("signal"), 1)
        return result

    def test_wrong_frozen_advertisement_fails_before_install(self):
        self.load_profile.return_value = replace(
            self.profile, local_name=self.profile.local_name + "-other"
        )
        self.assertIn("selector", self.execute()["error"])
        self.open.assert_not_called()
        self.ipc.assert_not_called()

    def test_restore_and_close_only_verified_boot(self):
        result = self.execute(success=True)
        self.assertEqual(self.prepare.call_args.args[-1], {"a": "usb:A"})
        self.load_profile.assert_called_once_with(
            self.peer.target.contract, self.peer.target.profile_path
        )
        self.assertEqual(
            self.calls,
            [
                "checkpoint",
                "withdraw",
                "pending",
                "to",
                "background",
                "checkpoint",
                "from",
                "processes",
                "signal",
                "processes",
                "resume",
                "from",
                "processes",
                "from",
                "processes",
                "from",
                "from",
                "processes",
                "drop",
                "disconnected",
                "processes",
                "from",
                "from",
                "processes",
                "terminate",
                "processes",
                "release phone",
                "close DK",
            ],
        )
        self.assertEqual(result["callback"]["retained_peer_count"], 1)
        self.assertIn("peer_disconnected", result)
        self.assertIn("passive_close_verified", result)
        self.candidate.finalize.assert_not_called()
        self.candidate.retire.assert_called_once()

    def test_requires_explicit_scope_before_any_lease(self):
        for argv in [
            self.argv[:-1],
            [*self.argv, "--dk-b-identity", "usb:B"],
            [*self.argv, "--timeout", "nan"],
            ["--surface", "rn", *self.argv[2:]],
        ]:
            with self.assertRaises(SystemExit), redirect_stderr(io.StringIO()):
                restore.main(argv)
        self.prepare.assert_not_called()
        self.open.assert_not_called()

    def test_unbound_launch_uses_candidate_cleanup_after_budget_expiry(self):
        self.candidate.identity = None
        self.session.deadline = self.clock - 1
        failure = TimeoutError("expired before binding")
        self.candidate.require_scan_handoff.side_effect = failure
        result = self.execute()
        self.assertIn("expired before binding", result["error"])
        self.assertEqual(result["phone"], "released")
        self.assertEqual(result["cleanup_errors"], [])
        self.candidate.finalize.assert_called_once_with(
            failure,
            deadline=self.clock + restore.ios_runner.MAX_CLEANUP_SECONDS,
            release_retained=True,
        )
        self.candidate.retire.assert_not_called()
        self.candidate.bind_native.assert_not_called()
        self.assertEqual(self.calls, ["release phone"])

    def test_failed_proof_cannot_override_candidate_quarantine(self):
        self.candidate.identity = None
        self.candidate.bind_native.side_effect = RuntimeError("binding failed")
        self.candidate.finalize.side_effect = RuntimeError("authority invalidated")
        result = self.execute()
        self.assertIn("binding failed", result["error"])
        self.assertEqual(result["phone"], "quarantined")
        self.assertEqual(result["cleanup_errors"], ["authority invalidated"])
        self.candidate.finalize.assert_called_once()
        self.assertEqual(self.calls, [])

    def test_unbound_launch_with_changed_session_refuses_cleanup(self):
        self.candidate.identity = None
        self.phone.run_id = str(uuid.uuid4())
        self.candidate.bind_native.side_effect = RuntimeError("binding interrupted")
        self.assertEqual(self.execute()["phone"], "quarantined")
        self.candidate.finalize.assert_not_called()
        self.assertEqual(self.calls, [])

    def test_advertising_readback_refuses_crash(self):
        self.peer.fixture.advertising_state.return_value.advertising = True
        self.execute()
        self.assertNotIn("to", self.calls)
        self.assertNotIn("signal", self.calls)
        self.candidate.finalize.assert_called_once()

    def test_early_scene_receipt_never_authorizes_signal(self):
        self.ipc.side_effect = lambda **_: {"verdict": "passed"}
        self.assertIn("early_receipt", self.execute())
        self.assertNotIn("signal", self.calls)

    def test_checkpoint_after_background_must_still_prove_boot(self):
        self.checkpoint.side_effect = [None, RuntimeError("changed boot")]
        self.assertIn("changed boot", self.execute()["error"])
        self.background.assert_called_once()
        self.assertNotIn("signal", self.calls)

    def test_another_session_blocks_signal_and_cleanup(self):
        self.background.side_effect = lambda *a, **kw: setattr(
            self.session, "scenes_run", 1
        )
        self.assertEqual(self.execute()["phone"], "quarantined")
        self.assertNotIn("signal", self.calls)
        self.candidate.finalize.assert_not_called()

    def test_pending_window_expired(self):
        self.background.side_effect = lambda *a, **kw: self.advance(10)
        self.execute()
        self.assertNotIn("signal", self.calls)

    def test_interrupted_signal_is_never_retried(self):
        self.interrupt_signal = True
        result = self.execute()
        self.assertIn("unknown signal outcome", result["error"])
        self.assertEqual(self.calls.count("signal"), 1)
        self.assertNotIn("resume", self.calls)
        self.assertNotIn("terminate", self.calls)
        self.assertTrue(result["marker_expired"])

    def test_plan_swapped_in_background(self):
        def swap(*args, **kwargs):
            self.plan_document = dict(self.plan_document, run_id=str(uuid.uuid4()))

        self.background.side_effect = swap
        result = self.execute()
        self.assertIn("another session", result["error"])
        self.assertEqual(result["phone"], "quarantined")
        self.candidate.finalize.assert_not_called()
        self.assertNotIn("signal", self.calls)

    def test_absence_required_before_resuming(self):
        self.signal_pid = 43
        self.assertIn("before verified absence", self.execute()["error"])
        self.assertNotIn("resume", self.calls)
        self.assertNotIn("terminate", self.calls)

    def test_missing_app_is_safe_partial_result(self):
        self.new_pid = None
        self.missing.add("boot")
        start = self.clock
        result = self.execute()
        self.assertEqual(self.clock - start, 60)
        self.assertEqual(result["app_cleanup"], "absent")
        self.assertEqual(self.marker["expires_unix_ms"], 0)
        self.assertEqual(result["phone"], "released")
        self.assertNotIn("terminate", self.calls)

    def test_boot_without_callback_is_partial_and_does_not_own_process(self):
        self.missing.add("callback")
        result = self.execute()
        self.assertIn("boot_verified", result)
        self.assertNotIn("callback_verified", result)
        self.assertEqual(result["phone"], "quarantined")
        self.assertNotIn("terminate", self.calls)

    def test_wrong_callback_does_not_prove_ownership(self):
        self.callback_changes["boot_id"] = str(uuid.uuid4())
        self.assertIn("callback", self.execute())
        self.assertNotIn("terminate", self.calls)

    def test_replacement_after_callback_is_never_chased(self):
        self.peer.check.side_effect = lambda: (
            setattr(self, "pid", 43) if self.calls.count("from") >= 3 else None
        )
        result = self.execute()
        self.assertIn("callback_verified", result)
        self.assertTrue(result["cleanup_errors"])
        self.assertNotIn("terminate", self.calls)

        self.peer.fixture.drop_peer.assert_not_called()

    def test_refuses_ambiguous_peer(self):
        self.peer.fixture._single_observed_peer.side_effect = RuntimeError("two peers")
        self.assertIn("two peers", self.execute()["error"])
        self.peer.fixture.drop_peer.assert_not_called()
        self.peer.close.assert_called_once()

    def test_peer_changes_during_restored_process_check(self):
        self.peer.fixture._single_observed_peer.side_effect = [self.link, bytes(7)]
        self.assertIn("peer changed", self.execute()["error"])
        self.peer.fixture.drop_peer.assert_not_called()

    def test_fixture_identity_changed(self):
        self.peer.target.resource_identity = "usb:B"
        self.assertIn("unexpected DK-A fixture", self.execute()["error"])
        self.peer.fixture.drop_peer.assert_not_called()

    def test_drop_must_confirm_the_same_peer(self):
        self.peer.fixture.drop_peer.side_effect = [bytes(7)]
        result = self.execute()
        self.assertIn("different peer", result["error"])
        self.assertNotIn("peer_disconnected", result)
        self.peer.fixture.drop_peer.assert_called_once()

    def test_unconfirmed_disconnect_fails_even_if_passive_close_succeeds(self):
        self.peer.fixture.settle_no_peer.side_effect = TimeoutError("still connected")
        result = self.execute()
        self.assertIn("still connected", result["error"])
        self.assertNotIn("peer_disconnected", result)
        self.assertIn("passive_close_verified", result)
        self.peer.fixture.drop_peer.assert_called_once()

    def test_passive_close_still_required_after_drop(self):
        self.peer.close.side_effect = RuntimeError("missing passive close receipt")
        result = self.execute()
        self.assertIn("peer_disconnected", result)
        self.assertNotIn("passive_close_verified", result)
        self.assertTrue(result["cleanup_errors"])

    def test_refuses_ambiguous_inventory_or_other_install(self):
        row = {"processIdentifier": 41, "executable": self.executable}
        for rows in (
            [],
            [row, row],
            [row, dict(row, processIdentifier=42)],
            [dict(row, executable="file:///other/Test.app/Test")],
            [dict(row, bundleIdentifier="different")],
        ):
            with self.assertRaises(RuntimeError):
                restore._process(rows, self.candidate.identity)

    def test_strict_callback_fields(self):
        boot = {
            "run_id": str(uuid.uuid4()),
            "pid": 42,
            "boot_id": self.boot_id,
            "retained_peer_count": 0,
        }
        callback = dict(boot, retained_peer_count=1)
        for changes in (
            {"pid": 41},
            {"pid": True},
            {"boot_id": self.candidate.identity.boot_id},
            {"run_id": str(uuid.uuid4())},
            {"retained_peer_count": True},
            {"retained_peer_count": 0},
        ):
            with self.assertRaises(RuntimeError):
                restore._validate(
                    callback | changes, boot["run_id"], self.candidate.identity, boot
                )
