"""Tests for the unified single-protocol mobile RF runner (`tools.rf.managed_native`)."""

from __future__ import annotations

import hashlib
import io
import json
import tempfile
import time
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import Mock, patch

from tests.peripherals.nrf52840 import fixture_profile
from tools.io.capture import publish_new_json
from tools.rf import android_session, cli, driver, evidence, ios_runner, managed_native
from tools.tests.rf.fault_fixtures import (
    DATABASE_EPOCH,
    GENERATION,
    app_witness,
    fault_actions,
    fault_trace,
    handles,
)

APP_PIN = "d" * 64
SESSION_ID = "12345678-1234-4234-8234-123456789abc"
DEFAULT_PROFILE_SHA = hashlib.sha256(
    (fixture_profile.PROFILES_DIR / "multifunction-rf-v2-a.json").read_bytes()
).hexdigest()


def _sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def _receipt_driver_for_kind(driver_kind: str) -> str:
    for target, kinds in evidence.DRIVER_KINDS_BY_TARGET.items():
        if driver_kind in kinds:
            return evidence.RECEIPT_DRIVER_BY_TARGET[target]
    raise ValueError(f"unknown driver_kind: {driver_kind!r}")


def _write_driver_record(
    driver_dir: Path,
    *,
    scene: evidence.SceneEvidence,
    run_id: str,
    driver_kind: str,
    device: str,
    app_id: str,
    artifact_key: str,
    artifact_sha256: str,
    peer_hold: dict | None = None,
) -> Path:
    driver_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
    receipt_driver = _receipt_driver_for_kind(driver_kind)
    receipt_doc = {
        "schema_version": 1,
        "driver": receipt_driver,
        "run_id": run_id,
        "scene": scene.name,
        "verdict": "passed",
        "failure": None,
        "steps": [],
        "observations": {},
    }
    scene_name = f"scene-{scene.name}.json"
    scene_path = driver_dir / scene_name
    scene_doc = {
        "schema_version": 1,
        "run_id": run_id,
        "plan": scene.name,
        "status": "passed",
        "failure": None,
        "receipt": receipt_doc,
    }
    phase_docs = {}
    if scene.kind in evidence.FAULT_KINDS:
        scene_doc, phase_docs = app_witness(scene, scene_doc, "a")
    publish_new_json(scene_path, scene_doc)
    phases = []
    for phase in driver.phases_for(scene):
        slug = phase.name.replace(":", "-")
        phase_file = f"phase-{slug}.json"
        receipt_file = f"receipt-{slug}.json"
        phase_path = driver_dir / phase_file
        receipt_path = driver_dir / receipt_file
        phase_doc = phase_docs.get(phase.name, scene_doc)
        publish_new_json(phase_path, phase_doc)
        publish_new_json(receipt_path, phase_doc["receipt"])
        phases.append(
            {
                "name": phase.name,
                "status": "passed",
                "result": phase_file,
                "result_sha256": _sha256(phase_path),
                "receipt": receipt_file,
                "receipt_sha256": _sha256(receipt_path),
            }
        )
    record: dict = {
        "schema_version": 1,
        "run_id": run_id,
        "kind": driver_kind,
        "driver": receipt_driver,
        "session_id": f"{driver_kind}:{run_id}",
        "device_sha256": evidence.device_digest(device),
        "app_id": app_id,
        artifact_key: artifact_sha256,
        "plan": scene.name,
        "scene_artifact": {"path": scene_name, "sha256": _sha256(scene_path)},
        "phases": phases,
        "status": "passed",
    }
    if peer_hold is not None:
        record["peer_hold"] = peer_hold
        record["completed_handoffs"] = [
            p.host for p in driver.phases_for(scene) if p.host
        ]
    record_path = driver_dir / "record.json"
    publish_new_json(record_path, record)
    return record_path


def _idle_inspection(
    *, image: str = "a" * 64, profile: str = DEFAULT_PROFILE_SHA
) -> dict:
    return {
        "mode": 0,
        "active_connections": 0,
        "active_fault_rules": 0,
        "resyncs": 0,
        "image_sha256": image,
        "profile_sha256": profile,
    }


class ManagedNativeSingleProtocolTests(unittest.TestCase):
    def setUp(self) -> None:
        self.base = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.root = self.base / "output"
        self.cli_bin = self.base / "nrfix"
        self.cli_bin.write_bytes(b"fake-cli")
        self.cli_pin = _sha256(self.cli_bin)
        self.manifest = self.base / "manifest.json"
        self.manifest.write_text('{"schema": 1}', encoding="utf-8")
        self.manifest_pin = _sha256(self.manifest)
        self.app = self.base / "TestHost.app"
        self.app.mkdir()
        (self.app / "Info.plist").write_bytes(b"plist")
        self.apk = self.base / "app.apk"
        self.apk.write_bytes(b"apk")
        self.stdout = self.enterContext(redirect_stdout(io.StringIO()))
        self.stderr = self.enterContext(redirect_stderr(io.StringIO()))

    def _argv(self, mode: str = "sequence", platform: str = "ios") -> list[str]:
        argv = [
            mode,
            "--surface",
            "rn",
            "--platform",
            platform,
            "--fixture-backend",
            "native",
            "--device",
            "00008110-0011223344556677" if platform == "ios" else "TESTDEVICE01",
            "--output",
            str(self.root),
            "--authorize-install",
            "--authorize-fixture-start",
            "--native-cli",
            str(self.cli_bin),
            self.cli_pin,
            "--manifest",
            str(self.manifest),
            self.manifest_pin,
            "--port",
            "/dev/cu.usbmodem-test",
            "--probe-serial",
            "000123456789",
        ]
        if platform == "ios":
            argv.extend(
                [
                    "--app",
                    str(self.app),
                    "--app-tree-sha256",
                    APP_PIN,
                    "--team",
                    "ABCDE12345",
                    "--identity",
                    "Apple Development: Test",
                ]
            )
        else:
            argv.extend(
                [
                    "--apk",
                    str(self.apk),
                    "--apk-sha256",
                    APP_PIN,
                    "--app-id",
                    "dev.blengine.test",
                    "--activity",
                    "dev.blengine.test.MainActivity",
                    "--authorize-bluetooth-permissions",
                ]
            )
        if mode == "scene":
            argv.extend(["--scene", "scan"])
        else:
            argv.extend(["--only", "scan,io"])
        return argv

    def test_cli_requires_explicit_native_backend_and_rejects_retired_flags(
        self,
    ) -> None:
        base = [
            "scene",
            "--surface",
            "rn",
            "--platform",
            "ios",
            "--device",
            "DEV",
            "--output",
            str(self.root),
        ]
        for bad in (
            base,
            [*base, "--fixture-backend", "zephyr-v2"],
            [*self._argv("scene"), "--reference-only"],
            [
                "probe",
                "--surface",
                "rn",
                "--platform",
                "ios",
                "--fixture-backend",
                "native",
            ],
        ):
            with (
                self.subTest(bad=bad),
                redirect_stderr(io.StringIO()),
                self.assertRaises(SystemExit) as raised,
            ):
                cli.main(bad)
            self.assertEqual(raised.exception.code, 2)

    def test_managed_sequence_runs_preflight_scenes_cleanup_and_verifies_session(
        self,
    ) -> None:
        events: list[str] = []
        order = [
            "scan",
            "io",
            "cancellation",
            "write-reject",
            "ccc-enable-reject",
            "ccc-disable-reject",
            "recovery",
        ]
        preflight = _idle_inspection() | {
            "generation": GENERATION - len(order),
            "handles": handles(),
            "database_epoch": DATABASE_EPOCH,
        }
        postflight = preflight | {"generation": GENERATION}
        session_dir = self.root / "session" / SESSION_ID

        fake_session = ios_runner.IosSceneSession(
            session_id=SESSION_ID,
            app_id="dev.blengine.test",
            app_tree_sha256=APP_PIN,
            frozen=self.app,
            display={"awake": True},
            phone=Mock(),
            candidate=Mock(),
            attempt=session_dir,
            deadline=time.monotonic() + 600.0,
        )

        class _FakeController:
            def __init__(self, spec):
                self.spec = spec

            def __enter__(self):
                self.generation = (
                    preflight["generation"] + events.count("controller:enter") + 1
                )
                events.append("controller:enter")
                return self

            def __exit__(self, *_):
                events.append("controller:exit")

            def wait_advertising(self, *, timeout=None):
                del timeout
                return {
                    "event": "advertising",
                    "generation": self.generation,
                    "database_epoch": DATABASE_EPOCH,
                }

            def finish(self, *, timeout=None):
                del timeout
                return postflight | {"generation": self.generation}

        class _FakeDriver:
            def __init__(self, *, scene, output, app_id, device, **_kwargs):
                self._scene = scene
                self._output = output
                self._app_id = app_id
                self._device = device
                self._host_actions = []

            def require_handoff(self, **_kwargs):
                return {}

            def bind(self, candidate, *, require_owner, deadline):
                del candidate, deadline
                require_owner()
                return lambda: events.append(f"authority:{self._scene.name}")

            def arm(self, deadline):
                del deadline
                events.append(f"arm:{self._scene.name}")

            def drive(self, scene, options):
                events.append(f"drive:{scene.name}")
                trace = None
                assert options["fixture"].spec.persistent is (
                    scene.kind not in evidence.FAULT_KINDS
                )
                if scene.kind in evidence.FAULT_KINDS:
                    target, trace = fault_trace(
                        scene, "a", generation=options["fixture"].generation
                    )
                    assert options["fixture"].handles == preflight["handles"]
                    self._host_actions = fault_actions(scene, target, "a")
                elif scene.kind == "recovery":
                    self._host_actions = [
                        {
                            "action": phase.host,
                            "event": {"event": "peer-disconnected"}
                            if phase.host == "drop"
                            else {"event": "state", "mode": 1, "active_connections": 0},
                        }
                        for phase in driver.phases_for(scene)
                        if phase.host
                    ]
                _write_driver_record(
                    self._output,
                    scene=scene,
                    run_id=options["run_id"],
                    driver_kind=evidence.RN_INPROC_IOS_DRIVER_KIND,
                    device=self._device,
                    app_id=self._app_id,
                    artifact_key="app_tree_sha256",
                    artifact_sha256=APP_PIN,
                    peer_hold=trace,
                )
                options["observations"].extend(scene.trace)

        with (
            patch.object(
                managed_native,
                "inspect_dk",
                side_effect=[preflight, postflight],
            ) as inspect_mock,
            patch.object(
                ios_runner,
                "app_identity",
                return_value=("dev.blengine.test", "TestHost"),
            ),
            patch.object(ios_runner, "open_ios_session", return_value=fake_session),
            patch.object(
                ios_runner,
                "close_ios_session",
                return_value={
                    "scope": evidence.IOS_SESSION_SCOPE,
                    "session_id": SESSION_ID,
                    "status": "released",
                    "cleanup_errors": [],
                },
            ) as close_mock,
            patch.object(managed_native, "NrfixGattController", _FakeController),
            patch.object(managed_native, "InProcessIosSceneDriver", _FakeDriver),
        ):
            argv = self._argv("sequence", "ios")
            argv[argv.index("--only") + 1] = ",".join(order)
            code = cli.main(argv)

        self.assertEqual(code, 0, self.stderr.getvalue())
        self.assertEqual(inspect_mock.call_count, 2)
        close_mock.assert_called_once()
        self.assertEqual(
            events,
            [
                event
                for scene in order
                for event in (
                    "controller:enter",
                    f"arm:{scene}",
                    f"authority:{scene}",
                    f"drive:{scene}",
                    f"authority:{scene}",
                    "controller:exit",
                )
            ],
        )
        verified = evidence.verify_session_bundle(self.root)
        self.assertEqual(verified["order"], order)
        self.assertEqual(len(verified["children"]), len(order))
        self.assertIn("managed_native=passed", self.stdout.getvalue())

        for inspection in ("preflight_inspection", "postflight_inspection"):
            for field, value in (
                ("handles", handles() | {"read_write": 999}),
                ("generation", GENERATION - 1),
            ):
                with self.subTest(inspection=inspection, field=field):
                    changed = verified | {
                        inspection: verified[inspection] | {field: value}
                    }
                    (self.root / "session.json").write_text(json.dumps(changed))
                    with self.assertRaisesRegex(evidence.ScanEvidenceError, field):
                        evidence.verify_session_bundle(self.root)

    def test_fault_close_drift_preserves_the_inspection_without_sealing_a_pass(
        self,
    ) -> None:
        scene = evidence.WRITE_REJECT_SCENE
        preflight = _idle_inspection() | {
            "generation": GENERATION - 1,
            "handles": handles(),
        }
        advertised = {
            "event": "advertising",
            "generation": GENERATION,
            "database_epoch": DATABASE_EPOCH,
        }
        close = preflight | {
            "generation": GENERATION,
            "database_epoch": DATABASE_EPOCH,
            "handles": handles() | {"read_write": handles()["read_write"] + 1},
        }
        session = Mock(
            spec=ios_runner.IosSceneSession,
            session_id=SESSION_ID,
            app_id="dev.blengine.test",
            frozen=self.app,
            phone=Mock(),
            candidate=Mock(),
        )
        with (
            patch.object(managed_native, "NrfixGattController") as controller,
            patch.object(managed_native, "InProcessIosSceneDriver"),
        ):
            fixture = controller.return_value.__enter__.return_value
            fixture.wait_advertising.return_value = advertised
            fixture.finish.return_value = close
            with self.assertRaisesRegex(evidence.ScanEvidenceError, "handles"):
                managed_native._run_one_scene(
                    args=Mock(
                        platform="ios",
                        surface="rn",
                        device="test-phone",
                        order=[scene.name],
                    ),
                    session=session,
                    spec=managed_native.GattOwnerSpec(
                        self.cli_bin,
                        self.cli_pin,
                        self.manifest,
                        self.manifest_pin,
                        "stub",
                        "stub",
                    ),
                    preflight=preflight,
                    profile_path=fixture_profile.PROFILES_DIR
                    / "multifunction-rf-v2-a.json",
                    scene=scene,
                    scene_dir=self.root,
                    device_sha256=evidence.device_digest("test-phone"),
                    app_sha256=APP_PIN,
                    deadline=time.monotonic() + 30,
                )
        self.assertFalse((self.root / "bundle.json").exists())
        saved = json.loads((self.root / "fixture.json").read_bytes())
        self.assertEqual(saved["closing_inspection"], close)
        self.assertEqual(saved["advertising_event"], advertised)

    def test_scene_failure_still_closes_phone_session_and_does_not_seal_session(
        self,
    ) -> None:
        fake_session = android_session.AndroidSceneSession(
            session_id=SESSION_ID,
            app_id="dev.blengine.test",
            activity="dev.blengine.test.MainActivity",
            apk_sha256=APP_PIN,
            frozen=self.apk,
            phone=Mock(),
            permission_scope=Mock(),
            candidate=Mock(),
            attempt=self.root / "session" / SESSION_ID,
            deadline=time.monotonic() + 600.0,
        )

        with (
            patch.object(managed_native, "inspect_dk", return_value=_idle_inspection()),
            patch.object(
                android_session, "open_android_session", return_value=fake_session
            ),
            patch.object(
                android_session,
                "close_android_session",
                return_value={
                    "scope": evidence.ANDROID_SESSION_SCOPE,
                    "session_id": SESSION_ID,
                    "status": "released",
                    "cleanup_errors": [],
                },
            ) as close_mock,
            patch.object(
                managed_native,
                "_run_one_scene",
                side_effect=RuntimeError("radio timeout"),
            ),
        ):
            code = cli.main(self._argv("scene", "android"))

        self.assertEqual(code, 2)
        close_mock.assert_called_once()
        self.assertFalse((self.root / "session.json").exists())
        self.assertIn("radio timeout", self.stderr.getvalue())

    def test_preflight_profile_mismatch_fails_before_opening_phone_session(
        self,
    ) -> None:
        with (
            patch.object(
                managed_native,
                "inspect_dk",
                return_value=_idle_inspection(profile="f" * 64),
            ),
            patch.object(android_session, "open_android_session") as open_mock,
        ):
            code = cli.main(self._argv("scene", "android"))

        self.assertEqual(code, 2)
        open_mock.assert_not_called()
        self.assertIn("profile_sha256", self.stderr.getvalue())

    def test_unreleased_phone_session_fails_closed_even_when_scenes_pass(self) -> None:
        fake_session = android_session.AndroidSceneSession(
            session_id=SESSION_ID,
            app_id="dev.blengine.test",
            activity="dev.blengine.test.MainActivity",
            apk_sha256=APP_PIN,
            frozen=self.apk,
            phone=Mock(),
            permission_scope=Mock(),
            candidate=Mock(),
            attempt=self.root / "session" / SESSION_ID,
            deadline=time.monotonic() + 600.0,
        )

        def fake_run_one(**kwargs):
            scene = kwargs["scene"]
            scene_dir = kwargs["scene_dir"]
            session_obj = kwargs["session"]
            profile_path = kwargs["profile_path"]
            profile = fixture_profile.load_profile_view(profile_path)
            run_id = f"run-{scene.name}"
            driver_dir = scene_dir / "driver"
            driver_path = _write_driver_record(
                driver_dir,
                scene=scene,
                run_id=run_id,
                driver_kind=evidence.RN_INPROC_ANDROID_DRIVER_KIND,
                device="TESTDEVICE01",
                app_id=session_obj.app_id,
                artifact_key="apk_sha256",
                artifact_sha256=APP_PIN,
            )
            bundle = evidence.publish_scene_bundle(
                scene_dir,
                scene=scene,
                run_id=run_id,
                surface="rn",
                platform="android",
                driver_kind=evidence.RN_INPROC_ANDROID_DRIVER_KIND,
                app_id=session_obj.app_id,
                app_sha256=APP_PIN,
                device_sha256=evidence.device_digest("TESTDEVICE01"),
                profile_id=profile.profile_id,
                profile_sha256=_sha256(profile_path),
                observations=scene.trace,
                fixture_document={
                    "protocol": "nrfix-gatt-v1",
                    "scene": scene.name,
                    "run_id": run_id,
                    "closing_inspection": _idle_inspection(),
                },
                driver_record_path=driver_path,
                session_id=SESSION_ID,
            )
            return {
                "scene": scene.name,
                "run_id": bundle["run_id"],
                "path": scene_dir.name,
                "bundle_sha256": _sha256(scene_dir / "bundle.json"),
                "verdict": "passed",
            }

        with (
            patch.object(managed_native, "inspect_dk", return_value=_idle_inspection()),
            patch.object(
                android_session, "open_android_session", return_value=fake_session
            ),
            patch.object(
                android_session,
                "close_android_session",
                return_value={
                    "scope": evidence.ANDROID_SESSION_SCOPE,
                    "session_id": SESSION_ID,
                    "status": "quarantined",
                    "cleanup_errors": ["app process lingered"],
                },
            ),
            patch.object(managed_native, "_run_one_scene", side_effect=fake_run_one),
        ):
            code = cli.main(self._argv("scene", "android"))

        self.assertEqual(code, 2)
        self.assertTrue((self.root / "scan" / "bundle.json").is_file())
        self.assertFalse((self.root / "session.json").exists())
        self.assertNotIn("KeyError", self.stderr.getvalue())
        self.assertIn("did not release cleanly", self.stderr.getvalue())
        self.assertIn("app process lingered", self.stderr.getvalue())

    def test_close_android_session_treats_clean_failure_cleanup_as_released(
        self,
    ) -> None:
        attempt = self.root / "android-attempt"
        attempt.mkdir(parents=True)
        phone = Mock()
        phone.path = attempt / "phone.json"
        phone.document = {"device": "ANDROID-1", "status": "failed"}
        fake_session = android_session.AndroidSceneSession(
            session_id=SESSION_ID,
            app_id="dev.blengine.test",
            activity="dev.blengine.test.MainActivity",
            apk_sha256=APP_PIN,
            frozen=self.apk,
            phone=phone,
            permission_scope=Mock(),
            candidate=Mock(),
            attempt=attempt,
            deadline=time.monotonic() + 600.0,
        )
        with patch.object(android_session, "_finish_phone", return_value=[]):
            doc = android_session.close_android_session(
                fake_session, primary_error=RuntimeError("scene failed")
            )
        self.assertEqual(doc["status"], "released")
        self.assertEqual(doc["cleanup_errors"], [])

    def test_full_tier_default_timeout_respects_platform_session_caps(self) -> None:
        for platform, cap in (
            ("ios", ios_runner.MAX_TOTAL_SECONDS),
            ("android", android_session.MAX_TOTAL_SECONDS),
        ):
            argv = [
                arg
                for arg in self._argv("sequence", platform)
                if arg not in ("--only", "scan,io")
            ][1:]
            argv = [
                x
                for x in argv
                if x
                not in (
                    "--surface",
                    "rn",
                    "--platform",
                    platform,
                    "--fixture-backend",
                    "native",
                )
            ]
            parsed = managed_native._parse_args(
                "rn", platform, "sequence", [*argv, "--tier", "full"]
            )
            self.assertLessEqual(parsed.timeout, cap)
            self.assertEqual(parsed.timeout, float(cap))
            with (
                redirect_stderr(io.StringIO()),
                self.assertRaises(SystemExit) as raised,
            ):
                managed_native._parse_args(
                    "rn",
                    platform,
                    "sequence",
                    [*argv, "--tier", "quick", "--timeout", str(cap + 1)],
                )
            self.assertEqual(raised.exception.code, 2)

    def test_handoff_authority_uses_lightweight_scan_authority_not_heavy_checkpoint(
        self,
    ) -> None:
        calls: list[str] = []
        candidate = Mock()
        candidate.require_scan_authority.side_effect = lambda: calls.append(
            "scan-authority"
        )
        fake_session = ios_runner.IosSceneSession(
            session_id=SESSION_ID,
            app_id="dev.blengine.test",
            app_tree_sha256=APP_PIN,
            frozen=self.app,
            display={"awake": True},
            phone=Mock(),
            candidate=candidate,
            attempt=self.root / "session" / SESSION_ID,
            deadline=time.monotonic() + 600.0,
        )

        class _FakeController:
            def __init__(self, spec):
                self.spec = spec

            def __enter__(self):
                return self

            def __exit__(self, *_):
                pass

            def wait_advertising(self, *, timeout=None):
                return {"event": "advertising", "mode": 1}

            def finish(self, *, timeout=None):
                return _idle_inspection()

        class _FakeDriver:
            def __init__(self, *, scene, output, app_id, device, **_kwargs):
                self._scene = scene
                self._output = output
                self._app_id = app_id
                self._device = device
                self._host_actions = []

            def require_handoff(self, **_kwargs):
                return {}

            def bind(self, _candidate, *, require_owner, deadline):
                del require_owner, deadline
                return lambda: calls.append("heavy-checkpoint")

            def arm(self, deadline):
                del deadline

            def drive(self, scene, options):
                options["require_app_authority"]()
                _write_driver_record(
                    self._output,
                    scene=scene,
                    run_id=options["run_id"],
                    driver_kind=evidence.RN_INPROC_IOS_DRIVER_KIND,
                    device=self._device,
                    app_id=self._app_id,
                    artifact_key="app_tree_sha256",
                    artifact_sha256=APP_PIN,
                )
                options["observations"].extend(scene.trace)

        with (
            patch.object(
                managed_native,
                "inspect_dk",
                side_effect=[_idle_inspection(), _idle_inspection()],
            ),
            patch.object(
                ios_runner,
                "app_identity",
                return_value=("dev.blengine.test", "TestHost"),
            ),
            patch.object(ios_runner, "open_ios_session", return_value=fake_session),
            patch.object(
                ios_runner,
                "close_ios_session",
                return_value={
                    "scope": evidence.IOS_SESSION_SCOPE,
                    "session_id": SESSION_ID,
                    "status": "released",
                    "cleanup_errors": [],
                },
            ),
            patch.object(managed_native, "NrfixGattController", _FakeController),
            patch.object(managed_native, "InProcessIosSceneDriver", _FakeDriver),
        ):
            code = cli.main(self._argv("scene", "ios"))

        self.assertEqual(code, 0, self.stderr.getvalue())
        self.assertEqual(
            calls, ["heavy-checkpoint", "scan-authority", "heavy-checkpoint"]
        )

    def test_evidence_rejects_boolean_and_float_integer_fields(self) -> None:
        run_id = "22222222-2222-4222-8222-222222222222"
        device_ios = "00008110-0011223344556677"
        scene = evidence.SCENES["cancellation"]
        target, trace = fault_trace(scene, "a")
        trace["terminal"]["outcome"] = True
        scene_dir = self.base / "bad-bool"
        scene_dir.mkdir()
        driver_dir = scene_dir / "driver"
        driver_path = _write_driver_record(
            driver_dir,
            scene=scene,
            run_id=run_id,
            driver_kind=evidence.RN_INPROC_IOS_DRIVER_KIND,
            device=device_ios,
            app_id="dev.blengine.test",
            artifact_key="app_tree_sha256",
            artifact_sha256="a" * 64,
            peer_hold=trace,
        )
        fixture_doc = {
            "schema_version": 1,
            "protocol": "nrfix-gatt-v1",
            "scene": scene.name,
            "run_id": run_id,
            "session_id": SESSION_ID,
            "advertising_event": {
                "event": "advertising",
                "generation": GENERATION,
                "database_epoch": DATABASE_EPOCH,
            },
            "closing_inspection": _idle_inspection()
            | {
                "generation": GENERATION,
                "database_epoch": DATABASE_EPOCH,
                "handles": handles(),
            },
            "fault_target": target,
            "persistent": False,
            "host_actions": fault_actions(scene, target, "a"),
        }
        bundle = evidence.publish_scene_bundle(
            scene_dir,
            scene=scene,
            surface="rn",
            platform="ios",
            driver_kind=evidence.RN_INPROC_IOS_DRIVER_KIND,
            run_id=run_id,
            session_id=SESSION_ID,
            device_sha256=evidence.device_digest(device_ios),
            app_id="dev.blengine.test",
            app_sha256="a" * 64,
            profile_id="nrf52840-multifunction-v2-a",
            profile_sha256=DEFAULT_PROFILE_SHA,
            observations=list(scene.trace),
            driver_record_path=driver_path,
            fixture_document=fixture_doc,
        )
        self.assertEqual(bundle["verdict"], "passed")
        with self.assertRaisesRegex(
            evidence.ScanEvidenceError, "terminal outcome mismatch"
        ):
            evidence.verify_scene_bundle(scene_dir)

    def test_inproc_finalize_writes_result_json_before_raising_on_nonzero_tauri_resources(
        self,
    ) -> None:
        from tools.rf import inproc_driver
        from tools.scenes import receipts

        run_id = "22222222-2222-4222-8222-222222222222"

        class _StubDriver:
            _receipt_driver = receipts.TAURI.driver
            _scene = evidence.SCENES["scan"]
            record_scope = "formal-tauri-android-webview-scene-driver"
            _run_id = run_id
            _device = "TESTDEVICE01"
            _app_id = "dev.blengine.tauri"

        plan_doc = {"scene": "scan", "steps": []}
        receipt_doc = {
            "schema_version": 1,
            "driver": receipts.TAURI.driver,
            "scene": "scan",
            "verdict": "passed",
            "steps": [],
            "observations": {},
            "resources": {
                "callbacks": 1,
                "connections": 0,
                "pending_io": 0,
                "peripherals": 0,
            },
        }
        raw_root = self.base / "raw-leak"
        with self.assertRaisesRegex(ValueError, "nonzero Tauri shutdown resources"):
            inproc_driver._finalize_scene_plan(
                _StubDriver(),  # type: ignore[arg-type]
                raw_root,
                plan_doc,
                receipt_doc,
                step_count=0,
                artifact_key="apk_sha256",
                artifact_sha256="b" * 64,
            )
        saved = raw_root / "scan" / run_id / "result.json"
        self.assertTrue(saved.is_file())
        loaded = json.loads(saved.read_text(encoding="utf-8"))
        self.assertEqual(loaded["status"], "failed")
        self.assertEqual(loaded["resources"]["callbacks"], 1)

    def test_managed_native_preserves_symlinks_so_downstream_refuses_them(self) -> None:
        link_app = self.base / "symlink.app"
        link_app.symlink_to(self.app)
        argv = self._argv("scene", "ios")
        argv[argv.index("--app") + 1] = str(link_app)
        with patch.object(
            managed_native, "inspect_dk", return_value=_idle_inspection()
        ):
            code = cli.main(argv)
        self.assertNotEqual(code, 0)
        self.assertIn("symlink", self.stderr.getvalue().lower())

    def test_evidence_rejects_unpinned_phase_result_path(self) -> None:
        run_id = "22222222-2222-4222-8222-222222222222"
        device_ios = "00008110-0011223344556677"
        scene = evidence.SCENES["scan"]
        scene_dir = self.base / "unpinned-phase-result"
        scene_dir.mkdir()
        driver_dir = scene_dir / "driver"
        driver_path = _write_driver_record(
            driver_dir,
            scene=scene,
            run_id=run_id,
            driver_kind=evidence.RN_INPROC_IOS_DRIVER_KIND,
            device=device_ios,
            app_id="dev.blengine.test",
            artifact_key="app_tree_sha256",
            artifact_sha256="a" * 64,
        )
        rec_doc = json.loads(driver_path.read_text(encoding="utf-8"))
        # Strip result_sha256 while leaving result path attached.
        rec_doc["phases"][0].pop("result_sha256")
        driver_path.write_text(json.dumps(rec_doc), encoding="utf-8")
        fixture_doc = {
            "schema_version": 1,
            "protocol": "nrfix-gatt-v1",
            "scene": scene.name,
            "run_id": run_id,
            "advertising_event": {"event": "advertising"},
            "closing_inspection": _idle_inspection(),
            "host_actions": [],
        }
        evidence.publish_scene_bundle(
            scene_dir,
            scene=scene,
            surface="rn",
            platform="ios",
            driver_kind=evidence.RN_INPROC_IOS_DRIVER_KIND,
            run_id=run_id,
            session_id=SESSION_ID,
            device_sha256=evidence.device_digest(device_ios),
            app_id="dev.blengine.test",
            app_sha256="a" * 64,
            profile_id="nrf52840-multifunction-v2-a",
            profile_sha256=DEFAULT_PROFILE_SHA,
            observations=list(scene.trace),
            driver_record_path=driver_path,
            fixture_document=fixture_doc,
        )
        with self.assertRaisesRegex(
            evidence.ScanEvidenceError, "missing pinned result artifact"
        ):
            evidence.verify_scene_bundle(scene_dir)


if __name__ == "__main__":
    unittest.main()
