"""Producer-level Android managed-scan contract: wiring, order and cleanup ownership.

The bundle facts have their own exhaustive suites (`test_bleng_scan_evidence`). This file
answers the question those cannot: does the producer hand the prepared envelope the right
scene, the right profile-derived target and the right cleanup ownership — and does it do
that only after the fixture is live and the App installed? A wiring mistake here (a
mis-set `release_retained_app`, a target role, a stage ordered too early) is invisible to a
plan test and reaches the device as a hang, so it is pinned here instead.
"""

from __future__ import annotations

import hashlib
import json
import subprocess
import tempfile
import time
import unittest
import uuid
import zipfile
from functools import partial
from pathlib import Path
from types import SimpleNamespace
from typing import Self
from unittest.mock import ANY, Mock, patch

from nrfix.fixture.direct import AdvertisingCloseReceipt
from nrfix.profile import multifunction_profile

from tools.platform.android import adb, candidate, sdk
from tools.rf import android_runner as bleng_android_scan
from tools.rf import android_session, probe
from tools.rf.evidence import (
    IO_SCENE,
    NOTIFICATION_SCENE,
    SCAN_SCENE,
)
from tools.rf.runner import MAX_SCENE_SECONDS, PreparedScanHandoff

DEVICE = "3ac5cc09"
APP_ID = "dev.blengine.reactnative.host"
ACTIVITY = "dev.blengine.reactnative.host.MainActivity"
FIXTURE_PORT = "/dev/cu.usbmodem0010000001011"
FIXTURE_IDENTITY = "jlink:1000000101"
PROFILE = multifunction_profile("a")
# The service-data section the profile declares: a 16-bit vendor UUID and a two-byte payload.
SERVICE_DATA = ("fe00", b"\xb1\xeb")


def _release_shaped_apk(path: Path) -> str:
    """A minimal APK the real release gate accepts, with its reviewed digest."""
    with zipfile.ZipFile(path, "w") as archive:
        for name, payload in (
            ("assets/index.android.bundle", b"bundle"),
            ("classes.dex", b"dex"),
            ("lib/arm64-v8a/libbleng_ffi.so", b"so"),
            ("lib/arm64-v8a/libbleng_bridge.so", b"so"),
        ):
            archive.writestr(name, payload)
    return hashlib.sha256(path.read_bytes()).hexdigest()


class _FakePhone:
    """A phone lease that records its own lifecycle instead of touching a device."""

    def __init__(self, device: str, run_id: str, path: Path, events: list) -> None:
        self.device, self.run_id, self.path = device, run_id, path
        self.events = events
        self.document = {"status": "passed"}
        self.acquired = False

    def acquire(self) -> None:
        self.events.append("phone.acquire")
        self.acquired = True
        self.path.write_text(json.dumps(self.document), encoding="utf-8")

    def require_owner(self) -> None:
        if not self.acquired:
            raise RuntimeError("phone lease not held")

    def finish_app_observation(self, primary, *, finalize_owned) -> list[str]:
        self.events.append("phone.finish")
        finalize_owned()
        return []


class _FakePermissionScope:
    def __init__(self, events: list, **kwargs) -> None:
        self.events = events
        self.kwargs = kwargs
        self.finished = False

    def prep(self) -> None:
        self.events.append("permissions.prep")

    def finish(self, primary=None) -> list[str]:
        self.events.append("permissions.finish")
        self.finished = True
        return []


class _FakeCandidate:
    def __init__(self, events: list, **kwargs) -> None:
        self.events = events
        self.kwargs = kwargs

    def install_and_launch(self) -> None:
        self.events.append("candidate.install-launch")

    def finalize(
        self, primary, *, deadline: float, release_retained: bool
    ) -> list[str]:
        self.events.append(("candidate.finalize", release_retained))
        return []


class _FakeHost:
    def __init__(self, events: list, **kwargs) -> None:
        self.events = events
        self.kwargs = kwargs
        self.events.append(("host", sorted(kwargs)))
        self.test_apk = kwargs["test_apk"]
        self.candidate = _FakeCandidate(events)
        self.closed = False

    def prepare(self) -> None:
        self.events.append("host.prepare")

    def launch(self) -> None:
        self.events.append("host.launch")

    def close_automation(self, *, deadline: float) -> None:
        self.events.append("host.close-automation")
        self.closed = True

    def require_automation_closed(self) -> None:
        if not self.closed:
            raise RuntimeError("automation still open")


class _FakePlan:
    def __init__(self, attempt: Path, session_id: str) -> None:
        self.session_id = session_id
        self.root = attempt / "fixture"
        self.port = FIXTURE_PORT
        self.resource_identity = FIXTURE_IDENTITY
        self.profile_path = attempt / "fixture/profile.json"
        self.profile_plan = PROFILE
        self.receipt_path = attempt / "fixture/receipt.json"
        self.contract = _FakeContract()


class _FakeContract:
    local_name = PROFILE.local_name
    service_uuid = PROFILE.service_uuid
    fixture_role = "multifunction-rf"


class _FakeLease:
    def __init__(self, events: list) -> None:
        self.events = events
        self.identity = FIXTURE_IDENTITY

    def require(self, kind: str, serial: str) -> None:
        if f"{kind}:{serial}" != FIXTURE_IDENTITY:
            raise RuntimeError("lease identity mismatch")

    def __enter__(self) -> Self:
        self.events.append("lease.enter")
        return self

    def __exit__(self, *exc: object) -> None:
        self.events.append("lease.exit")


class _FakeFixture:
    def __init__(self, port, profile_path, *, lease, fixture_session, events) -> None:
        self.events = events
        self.port, self.profile_path = port, profile_path
        self.lease, self.session = lease, fixture_session
        self.started = False
        self.resources_closed = False

    def start(self, *, deadline: float, before_mutations) -> None:
        before_mutations()
        self.events.append("fixture.start")
        self.started = True

    def require_active_session(self, plan) -> None:
        if not self.started or plan is not self.session:
            raise RuntimeError("fixture session not active")

    def settle_no_peer(self, *, deadline: float) -> None:
        if not self.started:
            raise RuntimeError("fixture never started advertising")

    def stop_advertising_and_close(self, *, deadline: float):
        return AdvertisingCloseReceipt(
            session_id=self.session.session_id,
            resource_identity=self.session.resource_identity,
            boot_nonce="00" * 16,
            supported_settings=0,
            current_settings=0,
        )

    def close_resources(self) -> None:
        self.resources_closed = True


class _FakeDriver:
    def __init__(self, **kwargs) -> None:
        self.kwargs = kwargs


class AndroidManagedScanProducerTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.output = self.root / "runs"
        self.output.mkdir()
        self.events: list = []
        self.apk = self.root / "candidate.apk"
        self.apk_sha256 = _release_shaped_apk(self.apk)
        self.test_apk = self.root / "candidate-androidTest.apk"
        self.test_apk.write_bytes(b"synthetic instrumentation APK")
        self.test_apk_sha256 = hashlib.sha256(self.test_apk.read_bytes()).hexdigest()
        self.contract = self.root / "contract.json"
        self.profile = self.root / "profile.json"
        self.contract.write_text("{}", encoding="utf-8")
        self.profile.write_text("{}", encoding="utf-8")
        self.run_id = str(uuid.uuid4())
        self.fixture: _FakeFixture | None = None
        self.permission_scope: _FakePermissionScope | None = None
        self.scene_failure: BaseException | None = None
        self.scene_calls: list[dict] = []
        self.published: list[dict] = []

        self.enterContext(
            patch.object(
                bleng_android_scan,
                "preflight_fixture",
                return_value=PROFILE.service_uuid,
            )
        )
        self.enterContext(
            patch.object(
                bleng_android_scan,
                "AndroidRadioController",
                side_effect=lambda device, run_id, path: _FakePhone(
                    device, run_id, path, self.events
                ),
            )
        )
        self.enterContext(
            patch.object(bleng_android_scan, "port_lease", side_effect=self._lease)
        )
        self.enterContext(
            patch.object(
                bleng_android_scan.fixture_session,
                "prepare_session",
                side_effect=self._prepare_session,
            )
        )
        self.enterContext(
            patch.object(
                bleng_android_scan.fixture_session, "verify_receipt", return_value=None
            )
        )
        self.enterContext(
            patch.object(bleng_android_scan, "DirectFixture", side_effect=self._fixture)
        )
        self.enterContext(
            patch.object(
                bleng_android_scan,
                "AndroidBluetoothPermissionScope",
                side_effect=self._permission_scope_factory,
            )
        )
        self.enterContext(
            patch.object(
                bleng_android_scan,
                "require_release_apk",
                return_value=None,
            )
        )
        self.enterContext(
            patch.object(
                bleng_android_scan,
                "AndroidCandidateOwner",
                side_effect=lambda **kwargs: _FakeCandidate(self.events, **kwargs),
            )
        )
        self.enterContext(
            patch.object(bleng_android_scan, "InProcessAndroidSceneDriver", _FakeDriver)
        )

        self.enterContext(
            patch.object(bleng_android_scan, "run_prepared_scene", self._run_scene)
        )
        self.enterContext(
            patch.object(
                bleng_android_scan, "publish_scan_bundle", side_effect=self._publish
            )
        )

    # --- seams ---------------------------------------------------------------------

    def _lease(self, port: str, *, purpose: str) -> _FakeLease:
        self.events.append("lease.enter")
        return _FakeLease(self.events)

    def _prepare_session(self, contract, profile, directory, **kwargs) -> _FakePlan:
        self.events.append("fixture.prepare")
        directory.mkdir(parents=True, exist_ok=True)
        return _FakePlan(directory.parent, kwargs["session_id"])

    def _fixture(self, port, profile_path, *, lease, fixture_session) -> _FakeFixture:
        self.events.append("fixture.construct")
        self.fixture = _FakeFixture(
            port,
            profile_path,
            lease=lease,
            fixture_session=fixture_session,
            events=self.events,
        )
        return self.fixture

    def _permission_scope_factory(self, **kwargs) -> _FakePermissionScope:
        self.permission_scope = _FakePermissionScope(self.events, **kwargs)
        return self.permission_scope

    def _publish(
        self,
        attempt: Path,
        result: dict,
        *,
        deadline=None,
        scene=None,
        session_root=None,
    ):
        self.published.append({"attempt": attempt, "result": result, "scene": scene})
        self.events.append("bundle.publish")
        return attempt

    def _run_scene(self, **kwargs) -> Path:
        """Stand in for the prepared envelope, keeping its admission contract."""
        self.scene_calls.append(kwargs)
        handoff: PreparedScanHandoff = kwargs["handoff"]
        output: Path = kwargs["output"]
        output.mkdir(parents=True, exist_ok=True)
        if self.scene_failure is not None:
            raise self.scene_failure
        handoff._admitted = True
        handoff.cleanup_deadline = kwargs["deadline"]
        inner = {
            "scope": kwargs["scene"].inner_scope,
            "run_id": self.run_id,
            "device": DEVICE,
            "app_id": APP_ID,
            "scenario_status": "passed",
            "session_status": "passed",
            "phone_cleanup_errors": [],
            "phone_journal": {"status": "passed"},
            "fixture_close": {"session_id": self.run_id},
            "cleanup_errors": [],
            "primary_error": None,
            "cleanup_order": ["phone.finish"],
        }
        (output / "result.json").write_text(json.dumps(inner), encoding="utf-8")
        return output

    # --- actions -------------------------------------------------------------------

    def scan(self, *, scene=SCAN_SCENE, session=None) -> dict:
        path = bleng_android_scan.run_android_scene(
            surface="rn",
            device=DEVICE,
            app_id=APP_ID,
            activity=ACTIVITY,
            apk=self.apk,
            apk_sha256=self.apk_sha256,
            fixture_contract=self.contract,
            fixture_profile=self.profile,
            fixture_port=FIXTURE_PORT,
            fixture_resource_identity=FIXTURE_IDENTITY,
            output_root=self.output,
            timeout=900,
            cleanup_seconds=30,
            authorize_install=True,
            authorize_fixture_start=True,
            authorize_bluetooth_permissions=True,
            use_root=True,
            cwd=self.root,
            run_id=self.run_id,
            scene=scene,
            session=session,
        )
        self.assertEqual(path, self.output / self.run_id)
        return self.published[-1]["result"]

    # --- contract ------------------------------------------------------------------

    def test_fixture_is_live_before_the_app_is_installed_or_launched(self) -> None:
        self.scan()
        order = self.events
        self.assertLess(order.index("fixture.prepare"), order.index("fixture.start"))
        self.assertLess(
            order.index("fixture.start"), order.index("candidate.install-launch")
        )
        # No device mutation may precede the live installed-image proof.
        self.assertLess(order.index("fixture.start"), order.index("permissions.prep"))
        self.assertLess(
            order.index("fixture.start"),
            order.index(("candidate.finalize", True))
            if ("candidate.finalize", True) in order
            else len(order),
        )

    def test_single_scene_root_authorization_never_reaches_install(self) -> None:
        self.scan()
        request = json.loads((self.output / self.run_id / "request.json").read_bytes())
        self.assertIs(request["use_root"], True)
        self.assertIs(self.permission_scope.kwargs["use_root"], True)
        install = self.scene_calls[0]["candidate"].kwargs
        self.assertIs(install["use_root"], False)
        self.assertIs(install["test_only"], False)
        self.assertEqual(install["expected_sha256"], self.apk_sha256)
        self.assertEqual(install["apk"], self.output / self.run_id / "candidate.apk")

    def test_blocked_session_and_probe_installs_never_escalate(self) -> None:
        host = probe.HOSTS["tauri"]
        package, activity = host.android_app
        with zipfile.ZipFile(self.apk, "w") as archive:
            archive.writestr("AndroidManifest.xml", b"manifest")
            archive.writestr("classes.dex", b"dex")
            archive.writestr("lib/arm64-v8a/libbleng_tauri_lib.so", b"so")
        inputs = {
            "device": "offline",
            "apk": self.apk,
            "apk_sha256": hashlib.sha256(self.apk.read_bytes()).hexdigest(),
            "timeout": 120,
            "authorize_install": True,
            "authorize_fixture_start": True,
            "authorize_bluetooth_permissions": True,
            "use_root": True,
        }
        lease = partial(
            android_session.AndroidRadioController, lock_root=self.root / "locks"
        )
        self.enterContext(
            patch.object(android_session, "AndroidRadioController", lease)
        )
        self.enterContext(
            patch.object(
                android_session,
                "AndroidBluetoothPermissionScope",
                side_effect=self._permission_scope_factory,
            )
        )
        self.enterContext(patch.object(candidate, "sdk_root", return_value=self.root))
        self.enterContext(
            patch.object(adb, "adb_executable", return_value=self.root / "adb")
        )
        badging = f"package: name='{package}'\nlaunchable-activity: name='{activity}'\n"
        reads = {
            "get-state": "device\n",
            "shell am get-current-user": "0\n",
            "shell pm list users": "Users:\n UserInfo{0:Owner:13} running\n",
            "shell pm list packages -U --user 0": f"package:{package} uid:10123\n",
            "shell ps -A -o PID,UID,ARGS": "PID UID ARGS\n",
        }
        commands = []

        def run(argv, **_):
            self.assertEqual(argv[1:3], ["-s", inputs["device"]])
            args = argv[3:]
            output = reads.get(" ".join(args))
            if output is None:
                commands.append(args)
                if args[:3] == ["shell", "pm", "install"]:
                    return subprocess.CompletedProcess(
                        argv, 1, "Failure [INSTALL_FAILED_USER_RESTRICTED]\n"
                    )
            return subprocess.CompletedProcess(argv, 0, output or "")

        self.enterContext(patch.object(adb, "run_command", side_effect=run))
        aapt = self.enterContext(patch.object(candidate.host_command, "run"))
        for name in (
            "sequence",
            "pair",
            "overlap",
            "permission",
            *probe.TAURI_ANDROID_SINGLE,
        ):
            with self.subTest(name=name):
                root = self.output / name
                # Each uncertain install retains its own phone lock.
                inputs["device"] = f"offline-{name}"
                commands.clear()
                aapt.side_effect = [
                    subprocess.CompletedProcess([], 0, badging),
                    subprocess.CompletedProcess([], 0, "E: manifest\n"),
                ]
                with self.assertRaisesRegex(
                    sdk.AndroidSdkError, "APK installation failed"
                ):
                    if name == "sequence":
                        android_session.open_android_session(
                            app_id=package,
                            activity=activity,
                            output_root=root,
                            tauri_apk=True,
                            cwd=self.root,
                            **inputs,
                        )
                    else:
                        args = SimpleNamespace(
                            probe=name,
                            surface="tauri",
                            platform="android",
                            output=root,
                            **inputs,
                        )
                        probe._open(args, host)
                self.assertIs(self.permission_scope.kwargs["use_root"], True)
                self.assertTrue(self.permission_scope.finished)
                (session,) = (root / "session").iterdir()
                journal = json.loads((session / "phone.json").read_bytes())
                self.assertEqual(journal["status"], "quarantined")
                self.assertIn(
                    "installation outcome uncertain", str(journal["cleanup_errors"])
                )
                self.assertEqual(len(commands), 3, commands)
                remote = commands[0][-1]
                self.assertEqual(
                    commands,
                    [
                        ["push", str(session / "candidate.apk"), remote],
                        ["shell", "pm", "install", "-r", remote],
                        ["shell", "rm", "-f", remote],
                    ],
                )
                (path,) = (session / "candidate").glob("*-install.json")
                receipt = json.loads(path.read_bytes())
                self.assertEqual(receipt["status"], "failed")
                self.assertIs(receipt["use_root"], False)
                self.assertIs(receipt["grant"], False)
                self.assertIs(receipt["test_only"], False)

    def test_prepared_envelope_owns_scene_cleanup_for_the_in_process_lane(self) -> None:
        self.scan()
        (call,) = self.scene_calls
        # The App process *is* the instrumentation host, so the envelope must not keep it.
        self.assertIs(call["release_retained_app"], True)
        self.assertEqual(call["app_id"], APP_ID)
        self.assertEqual(call["cleanup_seconds"], 30)
        self.assertIs(call["scene"], SCAN_SCENE)
        self.assertIsInstance(call["handoff"], PreparedScanHandoff)
        self.assertEqual(call["before_phone_release"], self.permission_scope.finish)
        self.assertIs(call["progress"], None)
        # One scene-sized window inside the run budget, never an extension of it.
        self.assertGreater(call["deadline"], time.monotonic())
        self.assertLessEqual(call["deadline"] - time.monotonic(), MAX_SCENE_SECONDS)
        self.assertIsNone(call["scene_driver"].kwargs["subscription"])
        self.assertIsNone(call["scene_driver"].kwargs["gatt"])
        # The service-data section the peer really advertises is forwarded from the profile, so
        # the driver can require it in the matched advertisement instead of accepting any peer.
        self.assertEqual(
            call["scene_driver"].kwargs["expected_service_data"], SERVICE_DATA
        )
        self.assertEqual(
            call["scene_driver"].kwargs["expected_manufacturer_data"],
            PROFILE.manufacturer_data,
        )

    def test_subscription_scene_target_comes_from_the_profile_role(self) -> None:
        self.scan(scene=NOTIFICATION_SCENE)
        (call,) = self.scene_calls
        self.assertEqual(
            call["scene_driver"].kwargs["subscription"],
            {
                "uuid": PROFILE.characteristic_for_role("updates").uuid,
                "mode": "notification",
                "value": PROFILE.notification_value.hex(),
            },
        )
        self.assertIsNone(call["scene_driver"].kwargs["gatt"])

    def test_io_scene_target_carries_the_provisioned_write_payload(self) -> None:
        self.scan(scene=IO_SCENE)
        (call,) = self.scene_calls
        gatt = call["scene_driver"].kwargs["gatt"]
        self.assertEqual(
            gatt["uuid"], PROFILE.characteristic_for_role("read-write").uuid
        )
        self.assertEqual(gatt["write"], "7")
        self.assertEqual(gatt["write_no_response"], "8")
        self.assertIsNone(call["scene_driver"].kwargs["subscription"])

    def test_admitted_scene_reports_the_prepared_result_without_repeating_cleanup(
        self,
    ) -> None:
        result = self.scan()
        self.assertEqual(result["status"], "passed")
        self.assertEqual(result["host_gate_status"], "pending")
        self.assertEqual(
            (result["scenario_status"], result["session_status"]),
            ("passed", "passed"),
        )
        self.assertEqual(result["fixture_status"], "passed")
        self.assertEqual(
            result["cleanup_order"],
            [
                "scan.run-prepared",
                "scan.result",
                "fixture.close-record",
                "fixture.lease-release",
                "fixture.lease-record",
                "bundle.prepare",
                "cleanup.complete",
            ],
        )
        # The inner envelope already stopped the App, closed the fixture and finished
        # the phone, so the outer producer must not repeat any of those actions.
        self.assertNotIn("candidate.finalize", result["cleanup_order"])
        self.assertNotIn("automation.close", result["cleanup_order"])
        self.assertNotIn("phone.finish", result["cleanup_order"])
        self.assertNotIn("fixture.close", result["cleanup_order"])
        self.assertIs(self.published[-1]["scene"], SCAN_SCENE)

    def test_scene_failure_still_releases_every_owned_stage_in_order(self) -> None:
        self.scene_failure = RuntimeError("scene refused to bind")
        result = self.scan()
        self.assertEqual(result["status"], "failed")
        self.assertEqual(result["host_gate_status"], "failed")
        self.assertIn("scene refused to bind", result["primary_error"])
        self.assertEqual(
            result["cleanup_order"],
            [
                "permissions.restore",
                "candidate.finalize",
                "fixture.close",
                "fixture.close-record",
                "fixture.lease-release",
                "fixture.lease-record",
                "bundle.prepare",
                "phone.finish",
                "cleanup.complete",
            ],
        )
        # Outer ownership: the App the producer installed is always stopped.
        self.assertIn(("candidate.finalize", True), self.events)
        self.assertEqual(result["fixture_close"]["session_id"], self.run_id)
        self.assertEqual(result["phone_status"], "passed")

    def test_before_admission_failed_settlement_still_releases_local_resources(
        self,
    ) -> None:
        self.scene_failure = RuntimeError("scene refused to bind")
        with (
            patch.object(
                _FakeFixture,
                "settle_no_peer",
                side_effect=TimeoutError("settle expired"),
            ),
            patch.object(_FakeFixture, "stop_advertising_and_close") as stop,
            patch.object(
                _FakeFixture,
                "close_resources",
                side_effect=OSError("local release failed"),
            ) as release,
        ):
            result = self.scan()
        self.assertIn("scene refused to bind", result["primary_error"])
        self.assertIn("settle expired", result["cleanup_errors"][0])
        self.assertIn("local release failed", result["cleanup_errors"][1])
        stop.assert_not_called()
        release.assert_called_once_with()
        self.assertIsNone(result["fixture_close"])
        self.assertIn("fixture.lease-release", result["cleanup_order"])

    def test_before_handoff_returned_permission_errors_block_release(self) -> None:
        self.scene_failure = RuntimeError("binding failed")
        lease = partial(
            android_session.AndroidRadioController, lock_root=self.root / "locks"
        )
        with (
            patch.object(bleng_android_scan, "AndroidRadioController", lease),
            patch.object(
                _FakePermissionScope, "finish", return_value=["restore denied"]
            ),
        ):
            result = self.scan()
        self.assertIn("binding failed", result["primary_error"])
        self.assertIn("restore denied", str(result["cleanup_errors"]))
        self.assertEqual(result["phone_status"], "quarantined")
        self.assertIn(("candidate.finalize", True), self.events)

    def test_unverified_start_still_closes_and_cannot_pass(self) -> None:
        with patch.object(
            bleng_android_scan.fixture_session,
            "verify_receipt",
            side_effect=RuntimeError("foreign proof"),
        ):
            result = self.scan()
        self.assertIn("foreign proof", result["primary_error"])
        self.assertEqual(result["fixture_status"], "failed")
        self.assertEqual(result["cleanup_errors"], [])
        self.assertTrue(result["fixture_close"]["advertising_inactive"])
        root = self.output / self.run_id / "fixture"
        self.assertEqual(
            json.loads((root / "start.json").read_bytes())["status"], "failed"
        )
        self.assertEqual(
            json.loads((root / "close.json").read_bytes())["status"], "passed"
        )
        self.assertNotIn("candidate.install-launch", self.events)

    def test_failed_start_publication_preserves_verification_error_and_close(self):
        with (
            patch.object(
                bleng_android_scan.fixture_session,
                "verify_receipt",
                side_effect=RuntimeError("receipt rejected"),
            ),
            patch("tools.rf.runner.publish_new_json", side_effect=OSError("disk full")),
        ):
            result = self.scan()
        self.assertIn("receipt rejected", result["primary_error"])
        self.assertIn(
            "fixture.start-record: OSError: disk full", result["cleanup_errors"]
        )
        self.assertEqual(result["fixture_status"], "failed")
        self.assertTrue(result["fixture_close"]["resources_closed"])
        self.assertEqual(self.scene_calls, [])

    def test_failed_post_start_guard_and_passive_close_are_both_recorded(self) -> None:
        with (
            patch.object(
                _FakeFixture,
                "require_active_session",
                side_effect=RuntimeError("lease lost"),
            ),
            patch.object(
                _FakeFixture,
                "stop_advertising_and_close",
                side_effect=OSError("stop failed"),
            ) as stop,
        ):
            result = self.scan()
        stop.assert_called_once()
        self.assertTrue(self.fixture.resources_closed)
        self.assertIn("lease lost", result["primary_error"])
        self.assertIn("stop failed", result["cleanup_errors"][0])
        self.assertIsNone(result["fixture_close"])

    def borrowed(self):
        session_id = str(uuid.uuid4())
        root = self.output / "session" / session_id
        root.mkdir(parents=True)
        phone = _FakePhone(DEVICE, session_id, root / "phone.json", self.events)
        phone.acquire()
        owner = Mock()
        owner.require_scan_handoff.return_value = {
            "platform": "android",
            "sha256": self.apk_sha256,
            "evidence_directory": str(root / "candidate"),
        }
        permissions = Mock(
            device=DEVICE,
            run_id=session_id,
            package=APP_ID,
            prepared=True,
            finished=False,
        )
        permissions.controller.use_root = True
        return android_session.AndroidSceneSession(
            session_id=session_id,
            app_id=APP_ID,
            activity=ACTIVITY,
            apk_sha256=self.apk_sha256,
            frozen=root / "candidate.apk",
            phone=phone,
            permission_scope=permissions,
            candidate=owner,
            attempt=root,
            deadline=time.monotonic() + 60,
        )

    def test_borrowed_scene_uses_the_earlier_deadline_and_keeps_the_lease(self):
        session = self.borrowed()
        with patch.object(
            _FakeFixture, "start", autospec=True, side_effect=_FakeFixture.start
        ) as start:
            result = self.scan(session=session)
        self.assertEqual(start.call_args.kwargs["deadline"], session.deadline)
        self.assertEqual(self.scene_calls[0]["deadline"], session.deadline)
        self.assertEqual(result["phone_status"], "borrowed")
        self.assertNotIn("phone.finish", self.events)
        session.permission_scope.finish.assert_not_called()
        session.candidate.finalize.assert_not_called()

    def test_invalid_android_borrow_never_leases_the_dk(self):
        for field, value in (
            ("deadline", float("nan")),
            ("deadline", time.monotonic() - 1),
            ("activity", "other.Activity"),
            ("app_id", "other.app"),
            ("apk_sha256", "0" * 64),
        ):
            with self.subTest(field=field, value=value):
                self.run_id = str(uuid.uuid4())
                session = self.borrowed()
                setattr(session, field, value)
                result = self.scan(session=session)
                self.assertEqual(result["status"], "failed")
                self.assertNotIn("lease.enter", self.events)
                session.permission_scope.finish.assert_not_called()
                session.candidate.finalize.assert_not_called()

    def test_permission_scope_retired_during_start_blocks_dk_mutations(self):
        session = self.borrowed()

        def retire(fixture, *, deadline, before_mutations):
            session.permission_scope.finished = True
            before_mutations()
            self.fail("fixture mutated under a retired permission scope")

        with patch.object(_FakeFixture, "start", retire):
            result = self.scan(session=session)
        self.assertIn("permission scope", result["primary_error"])
        self.assertTrue(self.fixture.resources_closed)
        self.assertEqual(self.scene_calls, [])
        self.assertNotIn("phone.finish", self.events)

    def test_fixture_start_failure_never_constructs_or_installs_the_app(self) -> None:
        def refuse(fixture, *, deadline, before_mutations):
            raise RuntimeError("fixture is not advertising")

        with patch.object(_FakeFixture, "start", refuse):
            result = self.scan()
        self.assertEqual(self.scene_calls, [])
        self.assertNotIn("candidate.install-launch", self.events)
        self.assertNotIn(("candidate.finalize", True), self.events)
        self.assertEqual(result["status"], "failed")
        self.assertIn("not advertising", result["primary_error"])
        self.assertEqual(result["fixture_status"], "failed")
        self.assertTrue(self.fixture.resources_closed)
        self.assertIn("fixture.close", " ".join(result["cleanup_errors"]))


class AndroidSessionCleanupTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.apk = self.root / "candidate.apk"
        self.digest = _release_shaped_apk(self.apk)
        lease = partial(
            android_session.AndroidRadioController, lock_root=self.root / "locks"
        )
        self.enterContext(
            patch.object(android_session, "AndroidRadioController", lease)
        )
        self.owner = self.enterContext(
            patch.object(android_session, "AndroidCandidateOwner")
        ).return_value
        self.scope = self.enterContext(
            patch.object(android_session, "AndroidBluetoothPermissionScope")
        ).return_value
        self.scope.finished = False
        self.scope.finish.return_value = []

    def open(self):
        return android_session.open_android_session(
            device="offline",
            app_id=APP_ID,
            activity=ACTIVITY,
            apk=self.apk,
            apk_sha256=self.digest,
            output_root=self.root,
            timeout=60,
            authorize_install=True,
            authorize_fixture_start=True,
            authorize_bluetooth_permissions=True,
            use_root=True,
            cwd=self.root,
        )

    def test_startup_preserves_primary_and_quarantines_both_cleanup_failures(self):
        primary = RuntimeError("launch failed")
        self.owner.install_and_launch.side_effect = primary
        self.owner.finalize.side_effect = RuntimeError("stop uncertain")
        self.scope.finish.return_value = ["permission mismatch"]
        with self.assertRaises(RuntimeError) as raised:
            self.open()
        self.assertIs(raised.exception, primary)
        self.scope.finish.assert_called_once_with(primary)
        (path,) = (self.root / "session").glob("*/phone.json")
        journal = json.loads(path.read_bytes())
        self.assertEqual(journal["status"], "quarantined")
        self.assertIn("launch failed", journal["primary_error"])
        for detail in ("stop uncertain", "permission mismatch"):
            self.assertIn(detail, str(journal["cleanup_errors"]))
            self.assertIn(detail, str(primary.__notes__))
        self.assertTrue(list((self.root / "locks").glob("*/owner.json")))

    def test_failed_startup_with_clean_unwind_can_release(self):
        self.scope.prep.side_effect = RuntimeError("prep failed")
        with self.assertRaisesRegex(RuntimeError, "prep failed"):
            self.open()
        (path,) = (self.root / "session").glob("*/phone.json")
        self.assertEqual(json.loads(path.read_bytes())["status"], "failed")
        self.assertFalse(list((self.root / "locks").iterdir()))
        self.owner.finalize.assert_not_called()

    def test_startup_preserves_phone_release_failure(self):
        primary = KeyboardInterrupt("interrupted startup")
        self.owner.install_and_launch.side_effect = primary
        with (
            patch.object(Path, "rmdir", side_effect=OSError("release denied")),
            self.assertRaises(KeyboardInterrupt) as raised,
        ):
            self.open()
        self.assertIs(raised.exception, primary)
        self.assertIn("release denied", str(primary.__notes__))
        self.assertTrue(list((self.root / "locks").glob("*/owner.json")))

    def test_close_restores_after_candidate_failure_and_quarantines(self):
        session = self.open()
        self.owner.finalize.side_effect = RuntimeError("foreign process")
        self.scope.finish.side_effect = RuntimeError("restore failed")
        mode = android_session.PinnedCleanup.REQUIRE_ABSENT
        document = android_session.close_android_session(session, pinned_cleanup=mode)
        self.owner.finalize.assert_called_once_with(
            None, deadline=ANY, release_retained=True, pinned_cleanup=mode
        )
        self.scope.finish.assert_called_once_with(None)
        self.assertEqual(document["status"], "failed")
        self.assertEqual(document["phone"]["status"], "quarantined")
        self.assertTrue((session.phone.lock / "owner.json").exists())
        for detail in ("foreign process", "restore failed"):
            self.assertIn(detail, str(document["cleanup_errors"]))
            self.assertIn(detail, str(session.phone.document["cleanup_errors"]))

    def test_close_returned_permission_error_alone_blocks_release(self):
        session = self.open()
        self.scope.finish.return_value = ["grant drift"]
        document = android_session.close_android_session(session)
        self.assertIn("grant drift", str(document["cleanup_errors"]))
        self.assertEqual(document["phone"]["status"], "quarantined")
        self.assertTrue(session.phone.lock.exists())

    def test_release_error_survives_session_publication_failure(self):
        session = self.open()
        with (
            patch.object(Path, "rmdir", side_effect=OSError("release denied")),
            patch.object(
                android_session, "publish_new_json", side_effect=OSError("disk full")
            ),
            self.assertRaisesRegex(OSError, "disk full") as raised,
        ):
            android_session.close_android_session(session)
        self.assertIn("release denied", str(raised.exception.__notes__))
        self.assertEqual(session.phone.document["status"], "quarantined")
        self.assertTrue((session.phone.lock / "owner.json").exists())

    def test_success_closes_under_lease_and_releases(self):
        session = self.open()
        self.owner.finalize.side_effect = lambda *a, **kw: session.phone.require_owner()
        document = android_session.close_android_session(session)
        self.assertEqual(document["status"], "released")
        self.assertEqual(document["cleanup_errors"], [])
        self.assertFalse(session.phone.lock.exists())
        self.scope.finish.assert_called_once_with(None)

    def test_ownership_loss_prevents_session_cleanup_commands(self):
        session = self.open()
        (session.phone.lock / "owner.json").write_bytes(b"replacement")
        document = android_session.close_android_session(session)
        self.assertEqual(document["phone"]["status"], "quarantined")
        self.owner.finalize.assert_not_called()
        self.scope.finish.assert_not_called()


if __name__ == "__main__":
    unittest.main()
