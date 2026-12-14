"""2x2 RF alignment tests: shared 22-scene plans, Tauri Android/iOS drivers, and evidence verifier."""

from __future__ import annotations

import json
import tempfile
import threading
import time
import unittest
import zipfile
from pathlib import Path
from unittest import mock

from tests.peripherals.nrftest_fixture import fixture_session
from tests.peripherals.nrftest_fixture.resource_lease import canonical_identity

from tools.platform.android import app_ipc as android_scene
from tools.platform.ios import app_ipc as ios_device_scene
from tools.rf import (
    android_runner,
    inproc_driver,
    ios_runner,
)
from tools.rf import (
    driver as rf_driver,
)
from tools.rf import (
    evidence as bleng_scan_evidence,
)
from tools.rf import (
    plans as scene_plans,
)
from tools.rf import (
    progress as rf_progress,
)
from tools.rf import (
    sequence as rf_sequence,
)
from tools.rf import (
    targets as rf_targets,
)
from tools.scenes import handoffs, plan_schema, receipts

PROJECT_ROOT = Path(__file__).resolve().parents[3]
FIXTURE_CONTRACT = (
    PROJECT_ROOT
    / "tests/peripherals/nrf52840/firmware/contracts/multifunction-rf-v2-a.json"
)
FIXTURE_PROFILE_A = (
    PROJECT_ROOT
    / "tests/peripherals/nrf52840/firmware/profiles/multifunction-rf-v2-a.json"
)

SERVICE_UUID = "12345678-1234-5678-1234-56789abcdef0"
CHAR_RW_UUID = "12345678-1234-5678-1234-56789abcdef1"
CHAR_NOTIFY_UUID = "12345678-1234-5678-1234-56789abcdef2"
CHAR_INDICATE_UUID = "12345678-1234-5678-1234-56789abcdef3"


def _sample_args_for(scene: bleng_scan_evidence.SceneEvidence) -> dict:
    kwargs: dict = {
        "expected_local_name": "BlengFixture",
        "service_filter": SERVICE_UUID,
    }
    if scene.kind in rf_driver.SUBSCRIPTION_KINDS:
        mode = "indication" if scene.name == "indication" else "notification"
        uuid = CHAR_INDICATE_UUID if mode == "indication" else CHAR_NOTIFY_UUID
        kwargs["subscription"] = {"uuid": uuid, "mode": mode, "value": "0100"}
    required_gatt = rf_driver.GATT_TARGET_KEYS.get(scene.kind)
    if required_gatt is not None:
        if "write" in required_gatt:
            kwargs["gatt"] = {"uuid": CHAR_RW_UUID, "write": "hi"}
        elif scene.kind in ("disconnect", "descriptor-io"):
            kwargs["gatt"] = {"uuid": kwargs["subscription"]["uuid"]}
        else:
            kwargs["gatt"] = {"uuid": CHAR_RW_UUID}
    return kwargs


def _make_apk(path: Path, entries: dict[str, bytes]) -> None:
    with zipfile.ZipFile(path, "w") as archive:
        for name, data in entries.items():
            archive.writestr(name, data)


class ManagedRfAlignmentTests(unittest.TestCase):
    def test_derive_scene_targets_works_for_all_22_scenes_on_real_fixture_session(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            profile = json.loads(FIXTURE_PROFILE_A.read_text(encoding="utf-8"))
            service_uuid = profile["advertising"]["service_uuids"][0]
            with mock.patch.object(
                fixture_session,
                "identity_for_port",
                return_value=canonical_identity("jlink", "001000000101"),
            ):
                plan = fixture_session.prepare_session(
                    FIXTURE_CONTRACT,
                    FIXTURE_PROFILE_A,
                    root / "fixture",
                    port="/dev/cu.usbmodem0010000001011",
                    service_uuid=service_uuid,
                    session_id="00000000-0000-4000-8000-000000000099",
                )
            fake_apk = root / "app.apk"
            fake_apk.write_bytes(b"fake-apk")
            for name in rf_sequence.ORDER:
                scene = bleng_scan_evidence.SCENES[name]
                with self.subTest(scene=name):
                    sub, gatt, svc_data, local_name = rf_targets.derive_scene_targets(
                        plan, scene
                    )
                    self.assertTrue(local_name)
                    driver = inproc_driver.InProcessAndroidSceneDriver(
                        surface="tauri",
                        scene=scene,
                        device="pixel-9",
                        app_id="dev.blengine.workbench",
                        activity="dev.blengine.workbench.MainActivity",
                        apk=fake_apk,
                        output=root / name,
                        cwd=root,
                        expected_local_name=local_name,
                        service_filter=plan.contract.service_uuid,
                        subscription=sub,
                        gatt=gatt,
                        expected_service_data=svc_data,
                    )
                    steps = list(driver._merged_steps())
                    plan_doc = scene_plans.build_harness_plan(
                        name, steps, run_id=plan.session_id, sequenced_handoffs=True
                    )
                    self.assertEqual(plan_doc["mode"], "harness")
                    self.assertTrue(plan_doc["sequenced_handoffs"])
                    self.assertEqual(plan_doc["run_id"], plan.session_id)
                    problems = plan_schema.validate_plan(
                        plan_doc, lane=plan_schema.TAURI, source=name
                    )
                    self.assertEqual(problems, [])

    def test_tauri_android_and_ios_drivers_support_all_managed_handoff_markers(
        self,
    ) -> None:
        expected = {
            handoffs.Marker.PUBLISH,
            handoffs.Marker.HOLD_ARM,
            handoffs.Marker.HOLD_VERIFY,
            handoffs.Marker.HOLD_RELEASE,
            handoffs.Marker.HOLD_REJECT,
            handoffs.Marker.DROP,
            handoffs.Marker.WITHDRAW,
            handoffs.Marker.RESUME,
        }
        self.assertEqual(android_scene.MANAGED_HOST_ACTIONS, expected)
        self.assertEqual(ios_device_scene.MANAGED_HOST_ACTIONS, expected)
        self.assertEqual(android_scene.BACKGROUND_ACTION, handoffs.Marker.BACKGROUND)
        self.assertEqual(ios_device_scene.BACKGROUND_ACTION, handoffs.Marker.BACKGROUND)
        self.assertEqual(android_scene.ACTIVATE_ACTION, handoffs.Marker.ACTIVATE)
        self.assertEqual(ios_device_scene.ACTIVATE_ACTION, handoffs.Marker.ACTIVATE)

    def test_require_tauri_android_apk_accepts_valid_and_rejects_foreign(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            deadline = time.monotonic() + 30.0
            valid = root / "tauri.apk"
            _make_apk(
                valid,
                {
                    "AndroidManifest.xml": b"\x03\x00\x08\x00",
                    "classes.dex": b"dex\n039\x00",
                    "lib/arm64-v8a/libbleng_tauri_lib.so": b"\x7fELF",
                },
            )
            bleng_scan_evidence.require_tauri_android_apk(valid, deadline)

            rn_only = root / "rn.apk"
            _make_apk(
                rn_only,
                {
                    "AndroidManifest.xml": b"\x03\x00\x08\x00",
                    "classes.dex": b"dex\n039\x00",
                    "assets/index.android.bundle": b"js",
                    "lib/arm64-v8a/libbleng_ffi.so": b"\x7fELF",
                    "lib/arm64-v8a/libbleng_bridge.so": b"\x7fELF",
                },
            )
            with self.assertRaises(bleng_scan_evidence.ScanEvidenceError):
                bleng_scan_evidence.require_tauri_android_apk(rn_only, deadline)

            legacy = root / "legacy.apk"
            _make_apk(
                legacy,
                {
                    "AndroidManifest.xml": b"\x03\x00\x08\x00",
                    "classes.dex": b"dex\n039\x00",
                    "lib/arm64-v8a/libbleng_tauri_lib.so": b"\x7fELF",
                    "lib/arm64-v8a/libblehub_legacy.so": b"\x7fELF",
                },
            )
            with self.assertRaises(bleng_scan_evidence.ScanEvidenceError):
                bleng_scan_evidence.require_tauri_android_apk(legacy, deadline)

    def test_tauri_webview_driver_facts_accepts_zero_resources_and_rejects_leaks(
        self,
    ) -> None:
        run_id = "00000000-0000-4000-8000-000000000001"
        session_id = "sess-1"
        driver_summary = {
            "kind": bleng_scan_evidence.TAURI_ANDROID_DRIVER_KIND,
            "session_id": session_id,
            "plan": "scan",
            "steps": 2,
            "phases": ["scan"],
        }
        result = {
            "run_id": run_id,
            "platform": "android",
            "device": "pixel-9",
            "app_id": "dev.blengine.workbench",
            "scope": "formal-android-managed-scan",
            "status": "passed",
        }
        inner = {"driver_session_id": session_id, "driver": driver_summary}
        docs = {
            "driver/record.json": {
                "run_id": run_id,
                "kind": bleng_scan_evidence.TAURI_ANDROID_DRIVER_KIND,
                "session_id": session_id,
                "device": "pixel-9",
                "app_id": "dev.blengine.workbench",
                "status": "passed",
                "primary_error": None,
                "plan": "scan",
                "steps": 2,
                "phases": [
                    {
                        "name": "scan",
                        "status": "passed",
                        "steps": 2,
                        "result": "raw/scan/result.json",
                    }
                ],
            },
            "driver/raw/scan/result.json": {
                "status": "passed",
                "run_id": run_id,
                "device": "pixel-9",
                "app_id": "dev.blengine.workbench",
                "plan": "scan",
                "receipt": {"verdict": "passed"},
                "resources": {"active_scans": 0, "active_connections": 0},
            },
        }
        bleng_scan_evidence._automation_facts(docs, result, inner)

        leaked = json.loads(json.dumps(docs))
        leaked["driver/raw/scan/result.json"]["resources"]["active_connections"] = 1
        with self.assertRaises(bleng_scan_evidence.ScanEvidenceError):
            bleng_scan_evidence._automation_facts(leaked, result, inner)

    def test_tauri_ios_driver_receipt_passes_split_phases_and_observations(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            app_dir = root / "BLEngine.app"
            app_dir.mkdir()
            (app_dir / "Info.plist").write_text("plist", encoding="utf-8")

            scene = bleng_scan_evidence.SCENES["scan"]
            driver = inproc_driver.InProcessIosSceneDriver(
                surface="tauri",
                scene=scene,
                device="00008110-0011223344556677",
                app_id="dev.blengine.workbench",
                app_path=app_dir,
                output=root / "driver-out",
                cwd=root,
                expected_local_name="BlengFixture",
                service_filter=SERVICE_UUID,
            )
            driver._run_id = "00000000-0000-4000-8000-000000000002"
            steps = list(driver._merged_steps())

            def status_with(state: str, scan: str, total: int) -> str:
                return (
                    f"state={state};page=Current run;scan={scan};link=none;linkEnd=none;"
                    f"gatt=none;notify=none;scanTotal={total};notifyTotal=0;notifyMode=none;"
                    f"gattRead=none;gattReads=0;scanTimeout=5000;"
                    f"scanFilter={SERVICE_UUID};gattTarget=none;gattMatch=none;"
                    "gattProps=none;gattReadTotal=0;mtu=none;mtuWrites=none;mtuQueryTotal=0;"
                    "mtuRequest=none;priority=none;refresh=none;descriptor=none;"
                    "descriptorValue=none;descriptorWrite=none;descriptorReadTotal=0;"
                    "devices=none;devicesCount=none;devicesPeer=none;devicesKind=none;"
                    "platformAdopt=none;platformAdoptMatches=none;adopt=none;auto=none;"
                    "bond=none;failure=none"
                )

            observations: dict[str, str] = {}
            step_records: list[dict] = []
            for idx, step in enumerate(steps):
                rec: dict = {
                    "index": idx,
                    "op": step["op"],
                    "step": step,
                    "ok": True,
                    "elapsed_ms": 1,
                }
                if step.get("op") == "read":
                    label = step["as"]
                    if step.get("id") == scene_plans.STATUS_ID:
                        if label in ("initial", "idle"):
                            observations[label] = status_with("idle", "none", 0)
                        elif label == "started":
                            observations[label] = status_with("started", "none", 0)
                        elif label in ("scanning", "running"):
                            observations[label] = status_with("started", "running", 0)
                        elif label == "stopped":
                            observations[label] = status_with("started", "stopped", 1)
                        elif label == "closed":
                            observations[label] = status_with("closed", "stopped", 1)
                        else:
                            observations[label] = status_with("started", "stopped", 1)
                    else:
                        observations[label] = (
                            "omitted=0\n"
                            "1|start|succeeded|\n"
                            "2|begin-scan|succeeded|\n"
                            "3|scan-start-wait|succeeded|\n"
                            "4|scan-pull|succeeded|\n"
                            "5|scan-stop|succeeded|\n"
                            "6|close|succeeded|"
                        )
                elif step.get("op") == "tapUntil":
                    until_id = step["until"]["id"]
                    rec["observed"] = {
                        until_id: (
                            'exists label=id=peer-1 name="BlengFixture" rssi=-55 '
                            f"connectable=true services=[{SERVICE_UUID}]"
                        ),
                        "taps": 1,
                    }
                step_records.append(rec)

            fake_receipt = {
                "schema_version": 1,
                "driver": receipts.TAURI.driver,
                "mode": "harness",
                "scene": "scan",
                "verdict": "passed",
                "steps": step_records,
                "observations": observations,
                "resources": {"active_scans": 0},
                "failure": None,
            }
            with mock.patch.object(
                ios_device_scene, "run_harness_plan", return_value=fake_receipt
            ):
                res = driver._run_scene_plan(
                    root / "raw",
                    {"deadline": time.monotonic() + 30},
                    timeout=30.0,
                    on_handoff=lambda action: self.fail(
                        f"unexpected scan handoff {action}"
                    ),
                )
            self.assertEqual(res["status"], "passed")
            self.assertEqual(res["resources"], {"active_scans": 0})
            self.assertIn("started", res["projection"])
            phase_results = driver._split_phases(res)
            derived = driver._observations(phase_results)
            self.assertEqual(derived, list(scene.trace))

    def test_ios_sequenced_handoffs_separate_background_publish_and_activate(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            scratch = Path(tmp)
            events: list[str] = []
            acks: list[str] = []
            stop = threading.Event()
            errors: list[BaseException] = []
            rounds = [
                {"001-background.req": json.dumps({"seconds": 0.01})},
                {"002-publish.req": "ready\n"},
                {"003-activate.req": "ready\n"},
            ]
            poll_idx = {"value": 0}

            def fake_copy_from(
                device, bundle_id, source, dest, check=False, deadline=None
            ):
                idx = poll_idx["value"]
                if idx < len(rounds):
                    for fname, content in rounds[idx].items():
                        (dest / fname).write_text(content, encoding="utf-8")
                    poll_idx["value"] += 1
                    return True
                stop.set()
                return False

            def fake_copy_to(device, bundle_id, src, dst, **_kwargs):
                acks.append(Path(dst).name)

            with (
                mock.patch.object(
                    ios_device_scene, "copy_from_container", side_effect=fake_copy_from
                ),
                mock.patch.object(
                    ios_device_scene, "copy_to_container", side_effect=fake_copy_to
                ),
                mock.patch.object(ios_device_scene, "POLL", 0.005),
            ):
                ios_device_scene._serve_ios_handoffs(
                    "00008110-0011223344556677",
                    "dev.blengine.workbench",
                    on_handoff=lambda action: events.append(f"handoff:{action}"),
                    on_background=lambda secs: events.append(f"bg:{secs}"),
                    on_activate=lambda: events.append("activate"),
                    stop=stop,
                    errors=errors,
                    scratch=scratch,
                )
            self.assertEqual(errors, [])
            self.assertEqual(events, ["bg:0.01", "handoff:publish", "activate"])
            self.assertEqual(
                acks, ["001-background.ack", "002-publish.ack", "003-activate.ack"]
            )

    def test_sequence_cli_and_single_scene_cli_accept_progress_journal(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            seq_out = root / "android-seq"
            called: list[list[str]] = []

            def fake_run(argv: list[str]) -> int:
                called.append(argv)
                out = Path(argv[argv.index("--output") + 1])
                bundle = out / "00000000-0000-4000-8000-000000000001"
                bundle.mkdir(parents=True, exist_ok=True)
                (bundle / "result.json").write_text('{"status":"passed"}\n')
                return 0

            fake_session = mock.Mock(attempt=seq_out / "session" / "sess-1")
            real_run_sequence = rf_sequence.run_sequence
            with (
                mock.patch.object(
                    android_runner, "open_android_session", return_value=fake_session
                ),
                mock.patch.object(
                    android_runner,
                    "close_android_session",
                    return_value={"status": "released"},
                ),
                mock.patch.object(
                    android_runner, "verify_android_session", return_value={}
                ),
                mock.patch.object(
                    android_runner.seq,
                    "run_sequence",
                    side_effect=lambda *, output, arguments, order, run, preparation_seconds=0.0: (
                        real_run_sequence(
                            output=output,
                            arguments=arguments,
                            order=order,
                            run=fake_run,
                            preparation_seconds=10.0,
                        )
                    ),
                ),
            ):
                code = android_runner.run_android_sequence_cli(
                    "tauri",
                    [
                        "--output",
                        str(seq_out),
                        "--only",
                        "scan",
                        "--device",
                        "pixel-9",
                        "--apk",
                        "/tmp/app.apk",
                        "--apk-sha256",
                        "0" * 64,
                        "--fixture-contract",
                        str(FIXTURE_CONTRACT),
                        "--fixture-profile",
                        str(FIXTURE_PROFILE_A),
                        "--fixture-port",
                        "/dev/cu.usbmodem1",
                        "--fixture-resource-identity",
                        "jlink:001000000101",
                        "--authorize-install",
                        "--authorize-fixture-start",
                        "--authorize-bluetooth-permissions",
                    ],
                )
            self.assertEqual(code, 0)
            self.assertEqual(len(called), 1)
            self.assertIn(rf_progress.JOURNAL_FLAG, called[0])
            self.assertIn("--scene", called[0])

        # Single-scene parsers for both Android and iOS must accept `--progress-journal`.
        android_args = android_runner.build_android_parser("tauri").parse_args(
            [
                "--device",
                "pixel-9",
                "--apk",
                "/tmp/app.apk",
                "--apk-sha256",
                "0" * 64,
                "--fixture-contract",
                str(FIXTURE_CONTRACT),
                "--fixture-profile",
                str(FIXTURE_PROFILE_A),
                "--fixture-port",
                "/dev/cu.usbmodem1",
                "--fixture-resource-identity",
                "jlink:001000000101",
                "--output",
                "/tmp/out",
                rf_progress.JOURNAL_FLAG,
                "/tmp/progress.jsonl",
                "--authorize-install",
                "--authorize-fixture-start",
                "--authorize-bluetooth-permissions",
            ]
        )
        self.assertEqual(android_args.progress_journal, Path("/tmp/progress.jsonl"))

        ios_args = ios_runner.build_ios_parser("tauri").parse_args(
            [
                "--device",
                "00008110-0011223344556677",
                "--app",
                "/tmp/BLEngine.app",
                "--app-tree-sha256",
                "0" * 64,
                "--fixture-contract",
                str(FIXTURE_CONTRACT),
                "--fixture-profile",
                str(FIXTURE_PROFILE_A),
                "--fixture-port",
                "/dev/cu.usbmodem1",
                "--fixture-resource-identity",
                "jlink:001000000101",
                "--output",
                "/tmp/out",
                rf_progress.JOURNAL_FLAG,
                "/tmp/progress.jsonl",
                "--authorize-install",
                "--authorize-fixture-start",
                "--release-before-install",
                "--release-retained-app",
            ]
        )
        self.assertEqual(ios_args.progress_journal, Path("/tmp/progress.jsonl"))
        self.assertEqual(
            ios_runner.release_always(["--device", "x"]),
            ["--device", "x", "--release-retained-app", "--release-before-install"],
        )


if __name__ == "__main__":
    unittest.main()
