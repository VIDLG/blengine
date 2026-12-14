"""Offline iOS system-loss admission, handoff, and cleanup tests."""

from __future__ import annotations

import contextlib
import io
import json
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from tests.peripherals.nrftest_fixture import profile

from tools.rf import probe_ios_loss as loss
from tools.scenes import receipts


def _receipt(plan: dict) -> dict:
    observed = (
        profile.multifunction_profile("a")
        .characteristic_for_role("read-only")
        .initial_value.hex()
    )
    facts = [
        {"phase": "open", "link": "a", "hex": observed},
        {"handoff": "hold-verify"},
        {
            "phase": "recover",
            "link": "re-adopted",
            "hex": observed,
            "terminal": "unrequested",
            "differentConnection": True,
            "adapter": [
                {"state": "poweredOff"},
                {
                    "state": "poweredOn",
                    "scanAuthorization": "authorized",
                    "connectionAuthorization": "authorized",
                },
            ],
        },
        {"phase": "close", "zero": True},
    ]
    return {
        "schema_version": 1,
        "driver": receipts.REACT_NATIVE.driver_for("ios"),
        "run_id": plan["run_id"],
        "scene": "ios-system-loss",
        "verdict": "passed",
        "failure": None,
        "steps": [
            {
                "index": i,
                "step": step.copy(),
                "op": step["op"],
                "ok": True,
                "observed": facts[i],
            }
            for i, step in enumerate(plan["steps"])
        ],
    }


class IosLossTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.output = self.root / "probe"
        self.xctestrun = self.root / "settings.xctestrun"
        self.xctestrun.touch()
        self.args = [
            "--surface",
            "rn",
            "--platform",
            "ios",
            "--probe",
            "radio",
            "--device",
            "offline",
            "--output",
            str(self.output),
            "--app",
            "host.app",
            "--app-tree-sha256",
            "c" * 64,
            "--dk-a-identity",
            "jlink:42",
            "--xctestrun",
            str(self.xctestrun),
            "--authorize-install",
            "--authorize-fixture-start",
            "--authorize-settings-cycle",
        ]
        self.events = []
        self.clock = time.monotonic()
        self.enterContext(patch.object(time, "monotonic", lambda: self.clock))
        self.settings = self.enterContext(
            patch.object(
                loss.settings_probe,
                "run_settings",
                autospec=True,
                side_effect=lambda **kwargs: self.events.append("settings"),
            )
        )
        self.phone = Mock(document={})
        self.phone.finish_observation.side_effect = self.finish
        self.candidate = Mock()
        self.identity = loss.sdk.IosAppIdentity(
            "offline",
            "core",
            "session",
            "example.host",
            123,
            "boot",
            "file:///private/var/Host.app/Host",
            "a" * 64,
            "b" * 64,
        )
        self.candidate.identity = self.identity
        self.checkpoint = self.candidate.bind_native.return_value
        self.checkpoint.side_effect = lambda **kw: self.events.append("checkpoint")
        self.session = SimpleNamespace(
            candidate=self.candidate,
            phone=self.phone,
            app_id=self.identity.bundle_id,
            session_id="session",
            attempt=self.output / "session" / "session",
            frozen=self.root / "host.app",
            app_tree_sha256="c" * 64,
            deadline=self.clock + loss._arguments(self.args).timeout,
        )
        self.fingerprint = self.enterContext(
            patch.object(loss, "fingerprint", return_value=self.session.app_tree_sha256)
        )
        self.open = self.enterContext(
            patch.object(loss.probe, "_open", side_effect=self.open_session)
        )
        self.lease = Mock(identity="jlink:42")
        self.enterContext(
            patch.object(
                loss.desktop_session,
                "resolve_inputs",
                return_value=Mock(port="offline"),
            )
        )
        self.enterContext(
            patch.object(
                loss.resource_lease,
                "identity_for_port",
                return_value=self.lease.identity,
            )
        )
        self.enterContext(
            patch.object(
                loss.resource_lease,
                "port_lease",
                return_value=contextlib.nullcontext(self.lease),
            )
        )
        self.enterContext(patch.object(loss, "preflight_fixture"))
        self.prepare = self.enterContext(
            patch.object(
                loss.fixture_session,
                "prepare_session",
                return_value=Mock(
                    resource_identity=self.lease.identity, session_id="dk-a"
                ),
            )
        )
        self.profile = profile.multifunction_profile("a")
        self.load_profile = self.enterContext(
            patch.object(
                loss.fixture_session, "load_session_profile", return_value=self.profile
            )
        )
        self.start = self.enterContext(patch.object(loss.probe_fixture, "start_peer"))
        self.peer = self.start.return_value
        self.peer.fixture.peer_present.side_effect = [False, True]
        self.peer.close.side_effect = lambda path: self.events.append("peer closed")
        self.ipc = self.enterContext(
            patch.object(
                loss.app_ipc,
                "run_harness_plan",
                autospec=True,
                side_effect=self.run_ipc,
            )
        )
        self.activate = self.enterContext(
            patch.object(
                loss.app_ipc,
                "activate_app",
                autospec=True,
                side_effect=lambda *a, **kw: self.events.append("activate"),
            )
        )
        self.running = {
            "processIdentifier": 123,
            "executable": self.identity.executable,
        }
        self.other = {"processIdentifier": 5, "executable": "file:///usr/bin/other"}
        self.rows = [self.running, self.other]
        self.sdk = self.enterContext(
            patch.object(loss.sdk, "run_logged", side_effect=self.inventory)
        )

    def open_session(self, args, host):
        self.session.attempt.mkdir(parents=True)
        return self.session

    def finish(self, primary, *, finalize_owned):
        try:
            finalize_owned()
        except RuntimeError as error:
            self.phone.document["status"] = "quarantined"
            return [str(error)]
        self.phone.document["status"] = "released"
        self.events.append("released")
        return []

    def inventory(self, command, **kwargs):
        self.assertEqual(command[1:5], ["devicectl", "device", "info", "processes"])
        path = Path(command[-1])
        self.events.append(path.stem)
        path.write_text(
            json.dumps(
                {
                    "info": {
                        "arguments": command[1:],
                        "commandType": ".".join(command[1:5]),
                        "outcome": "success",
                    },
                    "result": {
                        "deviceIdentifier": "core",
                        "runningProcesses": self.rows,
                    },
                }
            )
        )

    def run_ipc(self, *, on_handoff, plan, **kwargs):
        on_handoff("hold-verify")
        self.events.append("ACK")
        return _receipt(plan)

    def invoke(self, code=1, probe="radio"):
        self.args[self.args.index("--probe") + 1] = probe
        with (
            contextlib.redirect_stdout(io.StringIO()),
            contextlib.redirect_stderr(io.StringIO()) as err,
        ):
            self.assertEqual(loss.main(self.args), code, err.getvalue())
        result = json.loads((self.output / "result.json").read_text())
        self.assertEqual(result["status"], "failed" if code else "passed")
        self.assertTrue((self.output / "manifest.json").is_file())
        return result

    def test_cli_rejects_unapproved_inputs_before_preparation(self):
        for args in (
            self.args[:-1],
            self.args + ["--dk-b-identity", "jlink:43"],
            self.args + ["--timeout", "nan"],
            self.args + ["--timeout", "250"],
            ["--surface", "flutter", *self.args[2:]],
            [*self.args[:3], "android", *self.args[4:]],
        ):
            with (
                self.subTest(args=args),
                contextlib.redirect_stderr(io.StringIO()),
                self.assertRaises(SystemExit),
            ):
                loss.main(args)
        self.assertFalse(self.output.exists())
        self.prepare.assert_not_called()
        self.open.assert_not_called()

    def test_persistent_a_and_same_boot_recovery(self):
        result = self.invoke(0)
        self.assertEqual(
            self.prepare.call_args.kwargs["advertising_policy"], "persistent"
        )
        target = self.prepare.return_value
        self.load_profile.assert_called_once_with(target.contract, target.profile_path)
        self.lease.require.assert_called_once_with("jlink", "42")
        self.assertIs(self.open.call_args.args[1], loss.probe.HOSTS["rn"])
        options = self.ipc.call_args.kwargs
        self.assertIs(options["launch"], False)
        self.assertLess(
            options["timeout"] + loss.ios_runner.MAX_CLEANUP_SECONDS,
            self.session.deadline - self.clock,
        )
        plan = options["plan"]
        self.assertIs(plan["sequenced_handoffs"], True)
        self.assertEqual(
            [s.get("phase", s.get("action")) for s in plan["steps"]],
            ["open", "hold-verify", "recover", "close"],
        )
        read = self.profile.characteristic_for_role("read-only")
        self.assertEqual(
            [s["target"] for s in plan["steps"] if "target" in s],
            [
                {
                    "nameA": self.profile.local_name,
                    "readUuid": read.uuid,
                    "expectedHex": read.initial_value.hex(),
                }
            ],
        )
        self.assertIn("target", plan["steps"][0])
        self.assertNotIn("target", plan)
        durations = [s["timeout_ms"] / 1000 for s in plan["steps"]]
        self.assertEqual([durations[0], *durations[2:]], [30, 45, 10])
        self.assertGreater(options["timeout"], sum(durations))
        settings = self.settings.call_args.kwargs
        window = settings["deadline"] - self.clock
        self.assertGreaterEqual(window, loss.settings_probe.SETTINGS_SECONDS)
        self.assertGreaterEqual(durations[1] - window, 60 + 40)
        self.settings.assert_called_once_with(
            device="offline",
            run_id=result["run_id"],
            action="cycle-radio",
            xctestrun=self.xctestrun,
            output=self.output,
            require_owner=settings["require_owner"],
            deadline=settings["deadline"],
        )
        self.phone.require_owner.reset_mock()
        self.candidate.require_scan_authority.reset_mock()
        settings["require_owner"]()
        self.phone.require_owner.assert_called_once()
        self.candidate.require_scan_authority.assert_called_once()
        self.assertEqual(
            self.events[self.events.index("settings") : self.events.index("ACK") + 1],
            ["settings", "before-activation", "activate", "checkpoint", "ACK"],
        )
        self.candidate.finalize.assert_called_once()
        self.assertEqual(self.events[-2:], ["released", "peer closed"])

    def test_setup_cannot_spend_cleanup_reserve(self):
        self.session.deadline = self.clock + loss._MIN_SESSION_SECONDS - 1
        result = self.invoke()
        self.assertIn("insufficient time", result["error"])
        self.ipc.assert_not_called()
        self.settings.assert_not_called()
        self.candidate.finalize.assert_called_once()
        self.assertEqual(self.events[-2:], ["released", "peer closed"])

    def test_slow_settings_preserves_reactivation_and_ack_time(self):
        def slow_settings(**kwargs):
            self.clock += 290
            kwargs["require_owner"]()

        self.settings.side_effect = slow_settings
        result = self.invoke(0)
        self.assertTrue(result["handoff_completed"])
        self.assertEqual(result["host_gate_status"], "pending")
        self.assertIn("ACK", self.events)

    def test_delayed_request_does_not_restart_handoff_clock(self):
        def delayed(**options):
            self.clock += options["plan"]["steps"][1]["timeout_ms"] / 1000
            return self.run_ipc(**options)

        self.ipc.side_effect = delayed
        self.assertIn("deadline", self.invoke()["error"])
        self.settings.assert_not_called()
        self.activate.assert_not_called()
        self.assertNotIn("ACK", self.events)
        self.assertEqual(self.events[-2:], ["released", "peer closed"])

    def test_late_settings_cannot_spend_activation_reserve(self):
        def late(**kwargs):
            self.clock = kwargs["deadline"]

        self.settings.side_effect = late
        self.assertIn("deadline", self.invoke()["error"])
        self.activate.assert_not_called()
        self.assertNotIn("ACK", self.events)
        self.assertEqual(self.events[-2:], ["released", "peer closed"])

    def test_late_identity_cannot_authorize_ack(self):
        def late_checkpoint(*, deadline):
            if "activate" in self.events:
                self.clock = deadline

        self.checkpoint.side_effect = late_checkpoint
        self.assertIn("deadline", self.invoke()["error"])
        self.assertNotIn("ACK", self.events)
        self.assertEqual(self.events[-2:], ["released", "peer closed"])

    def test_disconnected_peer_blocks_settings(self):
        self.peer.fixture.peer_present.side_effect = [False, False]
        self.assertIn("not connected", self.invoke()["error"])
        self.settings.assert_not_called()
        self.activate.assert_not_called()
        self.peer.close.assert_called_once()

    def test_duplicate_handoff_never_repeats_settings(self):
        def duplicate(**options):
            self.run_ipc(**options)
            return self.run_ipc(**options)

        self.ipc.side_effect = duplicate
        self.assertIn("unexpected", self.invoke()["error"])
        self.settings.assert_called_once()

    def test_receipt_without_handoff_cannot_pass(self):
        self.ipc.side_effect = lambda **options: _receipt(options["plan"])
        self.assertIn("missing Settings", self.invoke()["error"])
        self.settings.assert_not_called()
        self.assertTrue((self.output / "receipt.json").exists())

    def test_permission_death_proven_before_release(self):
        self.rows = [self.other]

        def retire():
            proof = json.loads((self.session.attempt / "absence.json").read_text())
            self.assertTrue(proof["absent"])
            self.assertEqual(proof["identity"]["boot_id"], "boot")
            self.events.append("retired")

        self.candidate.retire.side_effect = retire
        result = self.invoke(probe="permission")
        self.assertEqual(self.settings.call_args.kwargs["action"], "cycle-permission")
        self.assertEqual(result["classification"], "permission_process_death")
        self.assertEqual(result["cleanup_errors"], [])
        self.assertEqual(
            self.events[-4:],
            ["cleanup-processes", "retired", "released", "peer closed"],
        )
        self.assertNotIn("ACK", self.events)
        self.activate.assert_not_called()
        self.candidate.finalize.assert_not_called()

    def test_expired_scene_can_still_prove_absence_under_cleanup_budget(self):
        def expire(**kwargs):
            self.rows = [self.other]
            self.session.deadline = time.monotonic() - 1
            self.candidate.require_scan_authority.side_effect = TimeoutError(
                "scene expired"
            )

        self.settings.side_effect = expire
        result = self.invoke(probe="permission")
        self.assertIn("scene expired", result["error"])
        self.assertTrue(result["process_absence_confirmed"])
        self.assertIn("released", self.events)
        self.activate.assert_not_called()

    def test_changed_candidate_blocks_absence_release(self):
        self.rows = [self.other]
        self.fingerprint.return_value = "d" * 64
        result = self.invoke(probe="permission")
        self.assertTrue(result["cleanup_errors"])
        self.assertNotIn("released", self.events)
        self.candidate.retire.assert_not_called()

    def test_replacement_is_never_activated_or_terminated(self):
        self.rows = [self.other, dict(self.running, processIdentifier=234)]
        result = self.invoke(probe="permission")
        self.assertTrue(result["cleanup_errors"])
        self.assertNotIn("classification", result)
        self.assertEqual(self.phone.document["status"], "quarantined")
        self.assertNotIn("ACK", self.events)
        self.activate.assert_not_called()
        self.candidate.finalize.assert_not_called()
        self.candidate.retire.assert_not_called()

    def test_empty_inventory_cannot_prove_death(self):
        self.rows = []
        result = self.invoke(probe="permission")
        self.assertNotIn("classification", result)
        self.assertNotIn("released", self.events)
        self.activate.assert_not_called()

    def test_boot_change_after_activation_blocks_ack(self):
        self.checkpoint.side_effect = [None, None, RuntimeError("boot changed")]
        self.assertIn("boot changed", self.invoke()["error"])
        self.activate.assert_called_once()
        self.assertNotIn("ACK", self.events)

    def test_cleanup_failure_prevents_pass(self):
        self.peer.close.side_effect = RuntimeError("close failed")
        self.assertIn("close failed", self.invoke()["cleanup_errors"][0])

    def test_rejects_tampered_target_even_when_echo_and_reads_agree(self):
        for key in ("nameA", "readUuid", "expectedHex", "nameB"):
            plan = loss.build_plan("run")
            target = plan["steps"][0]["target"]
            target[key] = target["expectedHex"] + "00"
            receipt = _receipt(plan)
            for index in (0, 2):
                receipt["steps"][index]["observed"]["hex"] = target["expectedHex"]
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                loss.verify_receipt(plan, receipt)

    def test_rejects_target_outside_open_or_missing_from_echo(self):
        plan = loss.build_plan("run")
        target = plan["steps"][0]["target"]
        for location in (plan, *plan["steps"][1:]):
            with patch.dict(location, target=target), self.assertRaises(RuntimeError):
                loss.verify_receipt(plan, _receipt(plan))
        receipt = _receipt(plan)
        del receipt["steps"][0]["step"]["target"]
        with self.assertRaises(RuntimeError):
            loss.verify_receipt(plan, receipt)

    def test_rejects_incomplete_recovery_evidence(self):
        plan = loss.build_plan("run")
        for index, change in (
            (0, {"hex": "00"}),
            (1, {"handoff": "other"}),
            (2, {"terminal": "requested"}),
            (2, {"adapter": [{"state": "poweredOn"}]}),
            (2, {"differentConnection": False}),
            (3, {"zero": 1}),
        ):
            receipt = _receipt(plan)
            receipt["steps"][index]["observed"].update(change)
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                loss.verify_receipt(plan, receipt)
