"""Offline managed probe tests. No real phone, port enumeration or serial I/O."""

from __future__ import annotations

import contextlib
import hashlib
import io
import json
import tempfile
import time
import unittest
import uuid
from copy import deepcopy
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import ANY, Mock, patch

from tests.peripherals.nrftest_fixture import profile as nrf_profile
from tests.peripherals.nrftest_fixture.fault_control import Decision, Phase

from tools.platform.android.candidate import PinnedCleanup
from tools.rf import (
    cli,
    probe,
    probe_fixture,
    probe_native,
    probe_permission,
    probe_tauri,
)
from tools.scenes import receipts


def pair_receipt(plan: dict) -> dict:
    read = nrf_profile.multifunction_profile("a").characteristic_for_role("read-only")
    value = f'char {read.uuid} read "{read.initial_value.decode()}" ({read.initial_value.hex(" ")})Read'
    return {
        "run_id": plan["run_id"],
        "driver": "tauri",
        "scene": plan["scene"],
        "mode": "dashboard",
        "verdict": "passed",
        "resources": {
            "connections": 0,
            "pending_io": 0,
            "callbacks": 0,
            "peripherals": 0,
        },
        "steps": [
            {
                "index": i,
                "ok": True,
                "op": step["op"],
                "step": step.copy(),
                "observed": {"texts": [value]}
                if step.get("as") in ("first_value", "surviving_value")
                else {},
            }
            for i, step in enumerate(plan["steps"])
        ],
        "observations": {
            "first_link": "connection 2",
            "second_link": "connection 3",
            "surviving_link": "connection 3",
            "first_value": value,
            "surviving_value": value,
        },
    }


def native_receipt(plan: dict, driver: str) -> dict:
    read = nrf_profile.multifunction_profile("a").characteristic_for_role("read-only")
    records = []
    for index, step in enumerate(plan["steps"]):
        if step["op"] == "handoff":
            observed = {"handoff": step["action"]}
        else:
            phase = step["phase"]
            observed = {"phase": phase}
            if phase == "open":
                observed.update(a="link-1", b="link-2")
            if phase in ("readA", "leaveA"):
                observed["link"] = "link-1"
            if phase in ("finishB", "survivorB"):
                observed["link"] = "link-2"
            if phase in ("readA", "finishB", "survivorB"):
                observed["hex"] = read.initial_value.hex()
            if phase == "close":
                observed["zero"] = True
        records.append(
            {
                "index": index,
                "op": step["op"],
                "step": deepcopy(step),
                "ok": True,
                "observed": observed,
                "elapsed_ms": 1,
            }
        )
    return {
        "schema_version": receipts.SCHEMA_VERSION,
        "driver": driver,
        "run_id": plan["run_id"],
        "scene": plan["scene"],
        "verdict": "passed",
        "failure": None,
        "steps": records,
        "observations": {},
    }


class NativeProbeTests(unittest.TestCase):
    def setUp(self):
        self.driver = receipts.REACT_NATIVE.driver_for("android")
        self.plan = probe_native.build_plan("overlap", str(uuid.uuid4()))

    def test_host_identities_and_candidate_selection(self):
        for surface, package, bundle in (
            ("rn", "dev.blengine.reactnative.host", "TEAM.bleng-rn-host"),
            (
                "flutter",
                "dev.blengine.flutter.flutter_bleng_host",
                "dev.blengine.flutter.flutterBlengHost",
            ),
            ("tauri", "dev.blengine.workbench", "dev.blengine.workbench"),
        ):
            host = probe.HOSTS[surface]
            profile = {"application_identifier": "TEAM.*"}
            self.assertEqual(host.ios_app_id(profile), bundle)
            args = SimpleNamespace(
                surface=surface,
                device="offline",
                output=Path("attempt"),
                timeout=120,
                authorize_install=True,
                authorize_fixture_start=True,
                platform="android",
                apk=Path("offline.apk"),
                apk_sha256="0" * 64,
                use_root=True,
                authorize_bluetooth_permissions=True,
            )
            with patch.object(
                probe.android_session, "open_android_session", autospec=True
            ) as start:
                probe._open(args, host)
            options = start.call_args.kwargs
            self.assertEqual(options["app_id"], package)
            self.assertEqual(options["activity"], package + ".MainActivity")
            self.assertIs(options["tauri_apk"], surface == "tauri")
            self.assertIs(options["flutter_apk"], surface == "flutter")
            self.assertIs(options["use_root"], True)
            args.platform, args.app = "ios", Path("offline.app")
            with (
                patch.object(
                    probe.ios_runner,
                    "_app_identity",
                    return_value=("other.host", "other"),
                ),
                patch.object(
                    probe.ios_runner, "development_signing", return_value=profile
                ) as signing,
                patch.object(probe.ios_runner, "open_ios_session") as install,
                self.assertRaisesRegex(ValueError, "candidate bundle"),
            ):
                probe._open(args, host)
            signing.assert_called_once_with(args.device)
            install.assert_not_called()

    def test_rn_explicit_profile_preserves_device_bundle(self):
        self.assertEqual(
            probe.HOSTS["rn"].ios_app_id({"application_identifier": "dev.exact"}),
            "dev.exact",
        )

    def test_exact_native_plans_and_receipts(self):
        for name, scene, order in (
            ("pair", "dual-link-survival", "open readA leaveA survivorB close"),
            (
                "overlap",
                "dual-att-progress",
                "open hold-arm beginB hold-verify readA hold-release finishB leaveA survivorB close",
            ),
        ):
            run_id = str(uuid.uuid4())
            expected = [
                {"op": "handoff", "action": token, "timeout_ms": 20000}
                if token.startswith("hold-")
                else {"op": "dualProbe", "phase": token}
                for token in order.split()
            ]
            a, b = (
                nrf_profile.multifunction_profile("a"),
                nrf_profile.multifunction_profile("b"),
            )
            read = a.characteristic_for_role("read-only")
            expected[0]["target"] = {
                "nameA": a.local_name,
                "nameB": b.local_name,
                "readUuid": read.uuid,
                "expectedHex": read.initial_value.hex(),
            }
            for surface, lane in (
                ("rn", receipts.REACT_NATIVE),
                ("flutter", receipts.FLUTTER),
            ):
                host = probe.HOSTS[surface]
                plan = json.loads(json.dumps(host.build_plan(name, run_id)))
                self.assertEqual(plan["scene"], scene)
                self.assertEqual(plan["run_id"], run_id)
                self.assertEqual(plan["mode"], "harness")
                self.assertIs(plan["sequenced_handoffs"], True)
                self.assertNotIn("target", plan)
                self.assertEqual(plan["steps"], expected)
                for platform in ("ios", "android"):
                    driver = lane.driver_for(platform)
                    with self.subTest(name=name, driver=driver):
                        receipt = native_receipt(plan, driver)
                        host.verify_pair(plan, receipt, driver)
                        del receipt["steps"][0]["step"]
                        with self.assertRaises(RuntimeError):
                            host.verify_pair(plan, receipt, driver)
        with self.assertRaises(ValueError):
            probe_native.build_plan("permission", str(uuid.uuid4()))

    def test_receipt_cannot_supply_its_own_target_or_read_bytes(self):
        for key in ("nameA", "nameB", "readUuid", "expectedHex", "extra"):
            plan = deepcopy(self.plan)
            target = plan["steps"][0]["target"]
            target[key] = target.get(key, "") + "00"
            receipt = native_receipt(plan, self.driver)
            for record in receipt["steps"]:
                if "hex" in record["observed"]:
                    record["observed"]["hex"] = target["expectedHex"]
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                probe_native.verify_pair(plan, receipt, self.driver)

    def test_target_only_on_open_and_echo_must_match_exactly(self):
        target = self.plan["steps"][0]["target"]
        for location in (self.plan, *self.plan["steps"][1:]):
            with patch.dict(location, target=target), self.assertRaises(RuntimeError):
                probe_native.verify_pair(
                    self.plan, native_receipt(self.plan, self.driver), self.driver
                )
        receipt = native_receipt(self.plan, self.driver)
        receipt["steps"][0]["step"]["target"]["nameB"] = target["nameA"]
        with self.assertRaises(RuntimeError):
            probe_native.verify_pair(self.plan, receipt, self.driver)
        del self.plan["steps"][0]["target"]
        with self.assertRaises(RuntimeError):
            probe_native.verify_pair(
                self.plan, native_receipt(self.plan, self.driver), self.driver
            )

    def test_receipt_cannot_legitimize_a_shortened_or_reordered_plan(self):
        for change in ("skip", "swap", "unsequenced"):
            plan = probe_native.build_plan("overlap", str(uuid.uuid4()))
            steps = plan["steps"]
            if change == "skip":
                steps.pop()
            elif change == "swap":
                steps[4], steps[5] = steps[5], steps[4]
            else:
                plan["sequenced_handoffs"] = False
            receipt = native_receipt(plan, self.driver)
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                probe_native.verify_pair(plan, receipt, self.driver)

    def test_rejects_wrong_envelope_or_step_count(self):
        for key, value in (
            ("driver", receipts.REACT_NATIVE.driver_for("ios")),
            ("driver", receipts.FLUTTER.driver_for("android")),
            ("schema_version", True),
            ("schema_version", 2),
            ("run_id", "stale"),
            ("scene", "dual-link-survival"),
            ("failure", "shutdown failed"),
            ("verdict", "failed"),
            ("verdict", "plan-error"),
            ("steps", None),
        ):
            receipt = native_receipt(self.plan, self.driver)
            receipt[key] = value
            with self.subTest(key=key, value=value), self.assertRaises(RuntimeError):
                probe_native.verify_pair(self.plan, receipt, self.driver)
        for delta in (-1, 1):
            receipt = native_receipt(self.plan, self.driver)
            steps = receipt["steps"]
            receipt["steps"] = steps[:-1] if delta < 0 else steps + steps[-1:]
            with self.subTest(delta=delta), self.assertRaises(RuntimeError):
                probe_native.verify_pair(self.plan, receipt, self.driver)

    def test_rejects_invalid_records_and_contradictory_step_echo(self):
        for key, value in (
            ("index", False),
            ("index", 0.0),
            ("index", 1),
            ("op", "read"),
            ("ok", 1),
            ("ok", False),
            ("failure", "failed"),
            ("observed", []),
            ("step", {"op": "dualProbe", "phase": "close"}),
        ):
            receipt = native_receipt(self.plan, self.driver)
            receipt["steps"][0][key] = value
            with self.subTest(key=key, value=value), self.assertRaises(RuntimeError):
                probe_native.verify_pair(self.plan, receipt, self.driver)

    def test_requires_every_phase_handoff_identity_value_and_shutdown_proof(self):
        valid = native_receipt(self.plan, self.driver)
        for index, record in enumerate(valid["steps"]):
            for key in record["observed"]:
                wrong = {
                    "phase": "unexpected",
                    "handoff": "hold-reject",
                    "link": "link-2"
                    if record["observed"].get("link") == "link-1"
                    else "link-1",
                    "a": "link-2",
                    "b": "link-1",
                    "zero": 1,
                    "hex": record["observed"].get("hex", "") + "00",
                }[key]
                values = [None, wrong]
                if key in ("a", "b"):
                    values.extend(["", "  ", 123, f" {wrong} "])
                if key == "zero":
                    values.extend([False, "true"])
                for value in values:
                    receipt = native_receipt(self.plan, self.driver)
                    observed = receipt["steps"][index]["observed"]
                    if value is None:
                        del observed[key]
                    else:
                        observed[key] = value
                    with (
                        self.subTest(index=index, key=key, value=value),
                        self.assertRaises(RuntimeError),
                    ):
                        probe_native.verify_pair(self.plan, receipt, self.driver)


class MobileProbeTests(unittest.TestCase):
    def setUp(self):
        root = self.enterContext(tempfile.TemporaryDirectory())
        self.out = Path(root).resolve() / "attempt"
        self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.enterContext(contextlib.redirect_stderr(io.StringIO()))
        self.android = self.enterContext(
            patch.object(probe.android_ipc, "run_harness_plan")
        )
        self.ios = self.enterContext(patch.object(probe.ios_ipc, "run_harness_plan"))
        self.open = self.enterContext(patch.object(probe, "_open"))
        self.prepare = self.enterContext(patch.object(probe, "prepare_peers"))
        self.prepare.return_value = {
            k: (Mock(session_id=k, profile_path=Path(k)), Mock()) for k in "ab"
        }
        self.profiles = {k: nrf_profile.multifunction_profile(k) for k in "ab"}
        self.load_profile = self.enterContext(
            patch.object(
                probe.fixture_session,
                "load_session_profile",
                side_effect=lambda contract, path: self.profiles[path.name],
            )
        )
        self.start = self.enterContext(patch.object(probe, "start_peer"))
        self.a, self.b = Mock(), Mock()
        self.start.side_effect = [self.a, self.b]
        self.a.fixture.hold_phase.side_effect = [Phase.ARMED, Phase.HELD]
        self.b.fixture.hold_phase.side_effect = [Phase.ARMED, Phase.HELD, Phase.HELD]
        self.b.fixture.release_hold.return_value.phase = Phase.RETIRED
        self.owner = Mock()
        self.phone = Mock()
        self.phone.document = {"status": "passed"}
        self.phone.path = self.out / "phone.json"

        def finish_phone(primary, *, finalize_owned):
            finalize_owned()
            return []

        self.phone.finish_app_observation.side_effect = finish_phone
        self.open.return_value = probe.android_session.AndroidSceneSession(
            session_id=str(uuid.uuid4()),
            app_id="test.host",
            activity="test.host.MainActivity",
            apk_sha256="0" * 64,
            frozen=self.out / "candidate.apk",
            phone=self.phone,
            permission_scope=Mock(finished=True, document={"status": "passed"}),
            candidate=self.owner,
            attempt=self.out / "session",
            deadline=time.monotonic() + 120,
        )
        self.open.side_effect = self.open_session
        self.enterContext(
            patch.object(probe.android_session, "pace_android_scan_start")
        )

        self.perm = self.enterContext(
            patch.object(probe, "AndroidPermissionController")
        ).return_value
        self.perm.started = True
        self.perm.revoke_confirmed = self.perm.death_confirmed = True
        self.perm.finish.return_value = []
        self.perm.document = {"status": "passed"}
        self.perm.revoke_connected.return_value = {probe_permission.CONNECT: False}
        self.perm.await_permission_death.return_value = {
            "reason": 8,
            "reason_name": "PERMISSION CHANGE",
        }
        self.adb = self.enterContext(patch.object(probe_permission, "adb"))
        self.owner.identity = SimpleNamespace(
            package="test.host", pid=2, uid=3, start_ticks=4
        )
        self.adb.run_command.return_value.stdout = (
            "123.456 I am_proc_start: [0,2,3,test.host,x]"
        )

    def open_session(self, args, host):
        (self.out / "session").mkdir()
        return self.open.return_value

    def args(self, name="pair", platform="android", surface="tauri"):
        args = [
            "probe",
            "--surface",
            surface,
            "--platform",
            platform,
            "--probe",
            name,
            "--output",
            str(self.out),
            "--device",
            "offline",
            "--dk-a-identity",
            "jlink:1",
            "--authorize-fixture-start",
            "--authorize-install",
        ]
        if name == "permission":
            args.append("--authorize-revoke-connect")
            self.prepare.return_value.pop("b", None)
        else:
            args.extend(["--dk-b-identity", "jlink:2"])
        if platform == "android":
            args.extend(
                [
                    "--apk",
                    "offline.apk",
                    "--apk-sha256",
                    "0" * 64,
                    "--authorize-bluetooth-permissions",
                    "--use-root",
                ]
            )
        else:
            args.extend(["--app", "offline.app", "--app-tree-sha256", "0" * 64])
        return args

    def result(self):
        rows = json.loads((self.out / "manifest.json").read_bytes())["files"]
        self.assertIn("result.json", [r["path"] for r in rows])
        for row in rows:
            digest = hashlib.sha256((self.out / row["path"]).read_bytes()).hexdigest()
            self.assertEqual(row["sha256"], digest)
        return json.loads((self.out / "result.json").read_bytes())

    def test_explicit_authorizations_before_output_or_session(self):
        for flag in (
            "--authorize-install",
            "--authorize-fixture-start",
            "--authorize-bluetooth-permissions",
            "--authorize-revoke-connect",
            "--use-root",
        ):
            args = self.args("permission")
            args.remove(flag)
            with self.subTest(flag=flag), self.assertRaises(SystemExit):
                cli.main(args)
        with self.assertRaises(SystemExit):
            cli.main(self.args("permission", "ios"))
        self.assertFalse(self.out.exists())
        self.prepare.assert_not_called()
        self.open.assert_not_called()

    def test_android_root_and_permission_scope_checked_before_output(self):
        for surface in probe.HOSTS:
            for name in ("pair", "overlap"):
                args = self.args(name, surface=surface)
                args.remove("--use-root")
                with (
                    self.subTest(surface=surface, name=name),
                    self.assertRaises(SystemExit),
                ):
                    cli.main(args)
                with self.assertRaises(SystemExit):
                    cli.main(
                        self.args(name, surface=surface)
                        + ["--authorize-revoke-connect"]
                    )
            if surface != "tauri":
                with self.assertRaises(SystemExit):
                    cli.main(self.args("permission", surface=surface))
            ios = self.args("permission", "ios", surface)
            ios.remove("--authorize-revoke-connect")
            with self.assertRaises(SystemExit):
                cli.main(ios)
        self.assertFalse(self.out.exists())
        self.prepare.assert_not_called()
        self.open.assert_not_called()

    def test_managed_pair_uses_frozen_profiles_for_generation_and_verification(self):
        for slot, profile in self.profiles.items():
            self.profiles[slot] = replace(
                profile, local_name=profile.local_name + "-frozen"
            )
        self.android.side_effect = lambda **kw: native_receipt(
            kw["plan"], receipts.FLUTTER.driver_for("android")
        )
        self.assertEqual(cli.main(self.args(surface="flutter")), 0)
        target = self.android.call_args.kwargs["plan"]["steps"][0]["target"]
        for slot, (fixture, _) in self.prepare.return_value.items():
            self.load_profile.assert_any_call(fixture.contract, fixture.profile_path)
            self.assertEqual(
                target["name" + slot.upper()], self.profiles[slot].local_name
            )

    def test_tauri_profile_mismatch_fails_before_install(self):
        self.profiles["b"] = replace(
            self.profiles["b"], local_name=self.profiles["b"].local_name + "-other"
        )
        self.assertEqual(cli.main(self.args()), 1)
        self.assertIn("selector", self.result()["error"])
        self.open.assert_not_called()
        self.start.assert_not_called()

    def test_native_android_overlap_uses_selected_driver_and_real_handoffs(self):
        def execute(**options):
            for step in options["plan"]["steps"]:
                if step["op"] == "handoff":
                    options["on_handoff"](step["action"])
            return native_receipt(
                options["plan"], receipts.REACT_NATIVE.driver_for("android")
            )

        self.android.side_effect = execute
        self.assertEqual(cli.main(self.args("overlap", surface="rn")), 0)
        self.assertFalse(self.android.call_args.kwargs["launch"])
        self.b.fixture.require_hold_held.assert_called_once()
        self.b.fixture.release_hold.assert_called_once()
        self.a.fixture.arm_read_hold.assert_not_called()
        self.assertEqual(self.result()["status"], "passed")

    def test_native_overlap_cannot_replace_host_handoffs_with_receipt(self):
        self.android.side_effect = lambda **kw: native_receipt(
            kw["plan"], receipts.FLUTTER.driver_for("android")
        )
        self.assertEqual(cli.main(self.args("overlap", surface="flutter")), 1)
        self.assertIn("incomplete read handoffs", self.result()["error"])
        self.b.fixture.release_hold.assert_not_called()

    def test_native_driver_mismatch_seals_failed_receipt_and_cleans_up(self):
        self.android.side_effect = lambda **kw: native_receipt(
            kw["plan"], receipts.REACT_NATIVE.driver_for("android")
        )
        self.assertEqual(cli.main(self.args(surface="flutter")), 1)
        self.assertIn("driver", self.result()["error"])
        self.assertTrue((self.out / "receipt.json").is_file())
        self.a.close.assert_called_once()
        self.b.close.assert_called_once()
        self.owner.finalize.assert_called_once()

    def test_no_overwrite(self):
        self.out.mkdir()
        self.assertNotEqual(cli.main(self.args()), 0)
        self.assertEqual(list(self.out.iterdir()), [])
        self.prepare.assert_not_called()

    def test_duplicate_or_noncanonical_identity_refused_before_enumeration(self):
        with (
            contextlib.ExitStack() as stack,
            patch.object(probe_fixture.resource_lease, "identity_for_port") as usb,
        ):
            for b in ("jlink:1", "jlink:02"):
                with self.assertRaises(ValueError):
                    probe_fixture.prepare_peers(
                        stack, self.out, {"a": "jlink:1", "b": b}
                    )
            usb.assert_not_called()

    def test_port_drift_prevents_serial_open(self):
        target = Mock(port="offline", resource_identity="jlink:1")
        with (
            patch.object(
                probe_fixture.resource_lease,
                "identity_for_port",
                return_value="jlink:2",
            ),
            patch.object(probe_fixture, "DirectFixture") as direct,
            self.assertRaisesRegex(RuntimeError, "port changed"),
        ):
            probe_fixture.start_peer(target, Mock(), time.monotonic() + 30, Mock())
        direct.assert_not_called()

    def test_deadline_before_revoke_still_restores_scope(self):
        self.perm.revoke_confirmed = self.perm.death_confirmed = False
        self.open.return_value.deadline = time.monotonic() + 5
        self.android.side_effect = self.drive
        self.assertEqual(cli.main(self.args("permission")), 1)
        self.assertIn("insufficient budget", self.result()["error"])
        self.perm.revoke_connected.assert_not_called()
        self.perm.finish.assert_called_once()
        self.assert_cleanup(PinnedCleanup.STOP_LAUNCH)

    def test_wrong_exit_reason_is_sealed_as_failure(self):
        self.perm.death_confirmed = False
        self.android.side_effect = self.drive
        self.perm.await_permission_death.return_value["reason"] = 10
        self.assertEqual(cli.main(self.args("permission")), 1)
        self.assertIn("exit proof", self.result()["error"])
        self.perm.finish.assert_called_once()
        self.assert_cleanup(PinnedCleanup.REQUIRE_ABSENT)

    def test_ios_pair_attaches_and_releases(self):
        self.check_ios_pair("tauri", pair_receipt)

    def test_flutter_ios_pair_attaches_and_releases(self):
        self.check_ios_pair(
            "flutter",
            lambda plan: native_receipt(plan, receipts.FLUTTER.driver_for("ios")),
        )

    def check_ios_pair(self, surface, make_receipt):
        self.open.return_value = Mock(
            session_id="ios",
            deadline=time.monotonic() + 120,
            app_id="test.host",
            phone=self.phone,
            candidate=self.owner,
        )
        self.ios.side_effect = lambda **kw: make_receipt(kw["plan"])
        released = {"status": "released", "cleanup_errors": []}
        with patch.object(
            probe.ios_runner, "close_ios_session", return_value=released
        ) as close:
            self.assertEqual(cli.main(self.args(platform="ios", surface=surface)), 0)
        close.assert_called_once_with(self.open.return_value)
        self.assertFalse(self.ios.call_args.kwargs["launch"])
        self.assertEqual(self.result()["status"], "passed")
        self.android.assert_not_called()

    @staticmethod
    def drive(**options):
        for step in options["plan"]["steps"]:
            if step["op"] == "handoff":
                options["on_handoff"](step["action"])
        return pair_receipt(options["plan"])

    def assert_cleanup(self, mode):
        self.owner.finalize.assert_called_once_with(
            None, deadline=ANY, release_retained=True, pinned_cleanup=mode
        )
        self.phone.finish_app_observation.assert_called_once()

    def test_overlap_holds_b_across_a_read_without_retry(self):
        self.android.side_effect = self.drive
        self.assertEqual(cli.main(self.args("overlap")), 0)
        self.assertEqual(self.result()["status"], "passed")
        options = self.android.call_args.kwargs
        self.assertFalse(options["launch"])
        labels = [
            s.get("action") or s.get("as") or s.get("text")
            for s in options["plan"]["steps"]
        ]
        self.assertEqual(labels.count("Read"), 2)
        self.assertLess(labels.index("hold-verify"), labels.index("first_link"))
        self.assertLess(labels.index("first_value"), labels.index("hold-release"))
        self.assertLess(labels.index("hold-release"), labels.index("Disconnect"))
        ticket = self.b.fixture.arm_read_hold.return_value
        self.assertEqual(
            self.b.fixture.release_hold.call_args.args, (ticket, Decision.COMMIT)
        )
        self.a.fixture.arm_read_hold.assert_not_called()
        self.assert_cleanup(PinnedCleanup.STOP_LAUNCH)
        self.a.close.assert_called_once()
        self.b.close.assert_called_once()

    def test_early_retirement_fails_and_cleanup_errors_do_not_hide_failure(self):
        self.android.side_effect = self.drive
        self.b.fixture.hold_phase.side_effect = [Phase.ARMED, Phase.HELD, Phase.RETIRED]
        self.b.close.side_effect = RuntimeError("passive close failed")
        self.assertEqual(cli.main(self.args("overlap")), 1)
        result = self.result()
        self.assertIn("RETIRED", result["error"])
        self.assertIn("passive close failed", result["cleanup_errors"][0])
        self.b.fixture.release_hold.assert_not_called()
        self.a.close.assert_called_once()

    def test_failure_starting_b_closes_a_and_session(self):
        self.start.side_effect = [self.a, RuntimeError("unowned peer")]
        self.assertEqual(cli.main(self.args()), 1)
        self.assertIn("unowned peer", self.result()["error"])
        self.owner.finalize.assert_called_once()
        self.a.close.assert_called_once()
        self.android.assert_not_called()

    def test_permission_requires_held_read_and_exact_exit_without_restart(self):
        self.android.side_effect = self.drive
        self.assertEqual(cli.main(self.args("permission")), 0)
        self.assertTrue(self.result()["permission_death_confirmed"])
        self.android.assert_called_once()
        self.assertFalse(self.android.call_args.kwargs["launch"])
        self.a.fixture.require_hold_held.assert_called_once()
        self.a.fixture.release_hold.assert_not_called()
        self.perm.finish.assert_called_once_with(None)
        identity = self.perm.revoke_connected.call_args.args[0]
        self.assertEqual(identity["native_started_unix_ms"], 123456)
        self.perm.await_permission_death.assert_called_once_with(identity)
        self.assert_cleanup(PinnedCleanup.REQUIRE_ABSENT)

    def test_ordinary_receipt_cannot_substitute_for_exit(self):
        self.android.side_effect = lambda **kw: pair_receipt(kw["plan"])
        self.assertEqual(cli.main(self.args("permission")), 1)
        self.assertIn("unexpected IPC receipt", self.result()["error"])
        self.perm.revoke_connected.assert_not_called()
        self.perm.finish.assert_called_once()

    def test_replacement_blocks_stop_and_disqualifies_pass(self):
        self.android.side_effect = self.drive
        scope = self.open.return_value.permission_scope
        scope.finished = False
        scope.finish.return_value = []
        self.owner.finalize.side_effect = RuntimeError("foreign process")
        self.assertEqual(cli.main(self.args("permission")), 1)
        self.assert_cleanup(PinnedCleanup.REQUIRE_ABSENT)
        self.perm.finish.assert_called_once_with(None)
        scope.finish.assert_called_once_with(None)
        self.assertIn("foreign process", self.result()["cleanup_errors"][0])

    def test_ambiguous_start_fails_before_revoke(self):
        events = self.adb.run_command.return_value
        events.stdout += "\n" + events.stdout
        self.assertEqual(cli.main(self.args("permission")), 1)
        self.assertIn("ambiguous", self.result()["error"])
        self.perm.revoke_connected.assert_not_called()
        self.perm.finish.assert_called_once()

    def test_tauri_rejects_wrong_static_selectors_and_matching_fake_echoes(self):
        for selector, field in (
            ("advertisement", "contains"),
            ("Connect", "within_text"),
            ("Read", "within_text"),
            ("first_value", "contains"),
        ):
            plan = probe_tauri.build_plan("pair", "run")
            step = next(
                s
                for s in plan["steps"]
                if selector in (s.get("id"), s.get("text"), s.get("as"))
            )
            step[field] += "x"
            with self.subTest(selector=selector), self.assertRaises(RuntimeError):
                probe_tauri.verify_pair(plan, pair_receipt(plan))
            with (
                patch.object(
                    Path, "read_bytes", return_value=json.dumps(plan).encode()
                ),
                self.assertRaises(ValueError),
            ):
                probe_tauri.build_plan("pair", "run", self.profiles)

    def test_dashboard_requires_exact_slots_and_step_echoes(self):
        with self.assertRaises(ValueError):
            probe_tauri.build_plan("pair", "run", {"a": self.profiles["a"]})
        with self.assertRaises(ValueError):
            probe_tauri.build_plan("permission", "run", self.profiles)
        plan = probe_tauri.build_plan("pair", "run", self.profiles)
        receipt = pair_receipt(plan)
        record = next(
            r for r in receipt["steps"] if r["step"].get("as") == "first_value"
        )
        record["step"].update(optional=False, timeout_ms=None)
        probe_tauri.verify_pair(plan, receipt)
        for change in ({"optional": True}, {"contains": ""}, {"extra": True}):
            with patch.dict(record["step"], change), self.assertRaises(RuntimeError):
                probe_tauri.verify_pair(plan, receipt)

    def test_tauri_requires_exact_uuid_and_read_bytes(self):
        plan = probe_tauri.build_plan("overlap", "run")
        receipt = pair_receipt(plan)
        seen = receipt["observations"]
        row = seen["first_value"]
        observed = next(
            r["observed"]
            for r in receipt["steps"]
            if r["step"].get("as") == "first_value"
        )
        for texts in ([], [row, row], [row + "00"]):
            with patch.dict(observed, texts=texts), self.assertRaises(RuntimeError):
                probe_tauri.verify_pair(plan, receipt)
        read = self.profiles["a"].characteristic_for_role("read-only")
        for wrong in (
            row.replace(read.uuid, read.uuid + "0"),
            row.replace(")", " 00)"),
            row.replace(read.initial_value.decode(), "different"),
        ):
            with (
                patch.dict(seen, first_value=wrong),
                patch.dict(observed, texts=[wrong]),
                self.assertRaises(RuntimeError),
            ):
                probe_tauri.verify_pair(plan, receipt)

    def test_rejects_wrong_run_or_survivor_or_resources(self):
        plan = probe_tauri.build_plan("pair", str(uuid.uuid4()))
        for field in ("run_id", "resources", "surviving_link", "first_value"):
            receipt = pair_receipt(plan)
            if field in receipt:
                receipt[field] = {} if field == "resources" else "old"
            else:
                receipt["observations"][field] = "wrong"
            with self.subTest(field=field), self.assertRaises(RuntimeError):
                probe_tauri.verify_pair(plan, receipt)
