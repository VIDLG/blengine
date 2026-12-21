"""Tamper and relocation tests for formal managed Android scan evidence."""

from __future__ import annotations

import copy
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
import zipfile
from dataclasses import replace
from datetime import datetime, timezone
from pathlib import Path
from unittest.mock import patch

from nrfix.btp.fault import (
    StatusFlags,
    Winner,
    status_document,
    status_from_document,
    ticket_document,
)
from nrfix.fixture import session as fixture_session

from tests.peripherals.nrf52840.support.session_receipts import write_v2_inputs
from tools.rf import evidence, inproc_driver
from tools.rf.fault_evidence import verify_fault_scene
from tools.rf.receipt import require_plan_receipt
from tools.rf.targets import advertising_manufacturer_data, derive_scene_targets
from tools.tests.support.ios_session_evidence import (
    SESSION_ID,
    write_ios_release,
    write_json,
)
from tools.tests.support.scene_semantics_harness import (
    _write_reject_ledger,
    drive_fault,
)

RUN = "12345678-1234-4234-8234-123456789abc"
DEVICE = "TESTPHYSICAL42"
APP = "dev.blengine.formal"

RESOURCE = "nrf-usb:SCANFIXTURE"
PORT = "/dev/scan-fixture"
TEST_APK = "5" * 64
TRACE = [
    "idle",
    "started",
    "scan:running",
    "scan:advertisement-matched",
    "scan:stopped",
    "closed",
]


class ScanEvidenceTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.attempt = self.root / "attempt"
        self.attempt.mkdir()
        self._make_success()

    def write(self, relative: str, value: dict) -> None:
        path = self.attempt / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(value, sort_keys=True), encoding="utf-8")

    def _make_apk(self) -> str:
        path = self.attempt / "candidate.apk"
        with zipfile.ZipFile(path, "w") as archive:
            archive.writestr("AndroidManifest.xml", b"manifest")
            archive.writestr("assets/index.android.bundle", b"bundle")
            archive.writestr("classes.dex", b"dex")
            archive.writestr("lib/arm64-v8a/libbleng_ffi.so", b"elf")
            archive.writestr("lib/arm64-v8a/libbleng_bridge.so", b"elf")
        return hashlib.sha256(path.read_bytes()).hexdigest()

    def _make_fixture(self) -> dict:
        fixture = self.attempt / "fixture"
        fixture.mkdir(parents=True)
        contract_path, profile_path = write_v2_inputs(fixture)
        contract_bytes = contract_path.read_bytes()
        profile_bytes = profile_path.read_bytes()
        contract = json.loads(contract_bytes)
        (fixture / fixture_session.REQUEST_NAME).write_text(
            json.dumps(
                {
                    "schema_version": fixture_session.SESSION_SCHEMA_VERSION,
                    "session_id": RUN,
                    "contract_sha256": hashlib.sha256(contract_bytes).hexdigest(),
                    "profile_sha256": hashlib.sha256(profile_bytes).hexdigest(),
                    "service_uuid": contract["service_uuid"],
                    "port": PORT,
                    "resource_identity": RESOURCE,
                    "advertising_policy": "one-shot",
                },
                sort_keys=True,
            ),
            encoding="utf-8",
        )
        plan = fixture_session.load_session(fixture / fixture_session.REQUEST_NAME)
        captured = datetime.now(timezone.utc).isoformat()
        installed = {
            "schema_version": 1,
            "image_id": plan.contract.image_id,
            "image_version": plan.contract.image_version,
            "image_sha256": plan.contract.image_sha256,
            "board": plan.contract.board,
            "profile_id": plan.contract.profile_id,
            "service_uuid": plan.contract.service_uuid,
            "local_name": plan.contract.local_name,
            "capabilities": contract["capabilities"],
        }
        receipt = {
            "schema_version": fixture_session.RECEIPT_SCHEMA_VERSION,
            "session_id": RUN,
            "proof_method": fixture_session.PROOF_METHOD,
            "captured_at_utc": captured,
            "fixture_pid": os.getpid(),
            "fixture_pgid": os.getpgid(0),
            "port": PORT,
            "resource_identity": RESOURCE,
            "contract_sha256": plan.contract_sha256,
            "profile_sha256": plan.profile_sha256,
            "advertising_policy": plan.advertising_policy,
            "installed_identity": installed,
        }
        (fixture / fixture_session.RECEIPT_NAME).write_text(
            json.dumps(receipt, sort_keys=True), encoding="utf-8"
        )
        self.write(
            "fixture/lease.json",
            {
                "schema_version": 1,
                "run_id": RUN,
                "resource_identity": RESOURCE,
                "observed_resource_identity": RESOURCE,
                "status": "released",
                "acquired": True,
                "fixture_pid": os.getpid(),
                "fixture_pgid": os.getpgid(0),
                "error": None,
            },
        )
        self.write(
            "fixture/start.json",
            {
                "run_id": RUN,
                "status": "passed",
                "resource_identity": RESOURCE,
                "error": None,
            },
        )
        close = {
            "session_id": RUN,
            "resource_identity": RESOURCE,
            "boot_nonce": "aa" * 16,
            "supported_settings": 1024,
            "current_settings": 0,
            "proof_method": "btp-gap-controller-info-advertising-bit-clear",
            "advertising_inactive": True,
            "resources_closed": True,
        }
        self.write(
            "fixture/close.json",
            {
                "run_id": RUN,
                "resource_identity": RESOURCE,
                "status": "passed",
                "receipt": close,
                "error": None,
            },
        )
        (self.attempt / "scan").mkdir()
        shutil.copy2(
            fixture / fixture_session.REQUEST_NAME,
            self.attempt / "scan" / fixture_session.REQUEST_NAME,
        )
        shutil.copy2(
            fixture / fixture_session.RECEIPT_NAME,
            self.attempt / "scan" / fixture_session.RECEIPT_NAME,
        )
        return {"plan": plan, "close": close, "receipt": receipt}

    def _make_success(self) -> None:
        self.fixture = self._make_fixture()
        digest = self._make_apk()
        self.write(
            "request.json",
            {
                "schema_version": 1,
                "scope": evidence.SCOPE,
                "run_id": RUN,
                "device": DEVICE,
                "app_id": APP,
                "activity": APP + ".MainActivity",
                "apk_sha256": digest,
                "driver_kind": evidence.ANDROID_NATIVE_DRIVER_KIND,
                "test_apk_sha256": TEST_APK,
                "fixture_resource_identity": RESOURCE,
                "fixture_port": PORT,
                "service_uuid": self.fixture["plan"].service_uuid,
                "authorize_install": True,
                "authorize_fixture_start": True,
                "authorize_bluetooth_permissions": True,
                "use_root": True,
                "timeout": 60,
                "cleanup_seconds": 30,
                "fixture_pid": os.getpid(),
                "fixture_pgid": os.getpgid(0),
            },
        )
        phone = {
            "run_id": RUN,
            "platform": "android",
            "device": DEVICE,
            "status": "passed",
            "actions": [],
            "primary_error": None,
            "cleanup_errors": [],
            "initial_state": None,
            "final_state": None,
        }
        self.write("phone.json", phone)
        phone_hash = hashlib.sha256(
            (self.attempt / "phone.json").read_bytes()
        ).hexdigest()
        identity = {
            "serial": DEVICE,
            "package": APP,
            "pid": 123,
            "uid": 10123,
            "cmdline": APP,
            "start_ticks": 456,
            "boot_id": RUN,
            "base_apk_path": "/data/app/formal/base.apk",
            "apk_sha256": digest,
        }
        self.write("candidate/bound-identity.json", identity)
        self.write(
            "candidate/finalization.json",
            {
                "run_id": RUN,
                "status": "passed",
                "action": "retain",
                "error": None,
                "identity": identity,
            },
        )
        log = self.attempt / "candidate/001-install.log"
        log.parent.mkdir(parents=True, exist_ok=True)
        log.write_bytes(b"installed\n")
        self.write(
            "candidate/001-install.json",
            {
                "run_id": RUN,
                "serial": DEVICE,
                "apk_sha256": digest,
                "status": "passed",
                "error": None,
                "grant": False,
                "use_root": False,
                "test_only": False,
                "stdout_sha256": hashlib.sha256(log.read_bytes()).hexdigest(),
            },
        )
        self.write(
            "driver/record.json",
            {
                "schema_version": 1,
                "scope": "formal-android-native-scene-driver",
                "run_id": RUN,
                "kind": evidence.ANDROID_NATIVE_DRIVER_KIND,
                "session_id": "host-session-1",
                "device": DEVICE,
                "app_id": APP,
                "test_apk_sha256": TEST_APK,
                "test_component": "dev.blengine.formal.test/androidx.test.runner.AndroidJUnitRunner",
                "test_class": "dev.blengine.formal.BlengSceneDriverInstrumentedTest",
                "plan": "scan",
                "phases": [
                    {
                        "name": "scan",
                        "host": None,
                        "steps": 3,
                        "result": "phase-scan.json",
                        "status": "passed",
                        "step_seconds_total": 1.0,
                        "instrumentation_returncode": 0,
                    }
                ],
                "steps": 3,
                "status": "passed",
                "primary_error": None,
            },
        )
        self.write(
            "driver/phase-scan.json",
            {
                "schema_version": 1,
                "scope": "formal-android-scene-driver",
                "run_id": RUN,
                "platform": "android",
                "device": DEVICE,
                "app_id": APP,
                "test_apk_sha256": TEST_APK,
                "status": "passed",
                "primary_error": None,
            },
        )
        inner = {
            "schema_version": 1,
            "scope": "formal-rn-prepared-scan",
            "run_id": RUN,
            "platform": "android",
            "device": DEVICE,
            "app_id": APP,
            "scenario_status": "passed",
            "session_status": "passed",
            "host_gate_status": "pending",
            "primary_error": None,
            "cleanup_errors": [],
            "phone_cleanup_errors": [],
            "observations": TRACE,
            "cleanup_order": [
                "driver.close",
                "candidate.finalize",
                "fixture.close",
                "fixture.evidence",
                "bundle.prepare",
                "phone.finish",
            ],
            "driver_session_id": "host-session-1",
            "driver": {
                "kind": evidence.ANDROID_NATIVE_DRIVER_KIND,
                "plan": "scan",
                "steps": 3,
                "phases": ["scan"],
                "session_id": "host-session-1",
                "test_apk_sha256": TEST_APK,
            },
            "fixture": {
                "resource_identity": RESOURCE,
                "contract_sha256": self.fixture["plan"].contract_sha256,
                "profile_sha256": self.fixture["plan"].profile_sha256,
            },
            "fixture_input_sha256": {
                fixture_session.REQUEST_NAME: hashlib.sha256(
                    (self.attempt / "scan" / fixture_session.REQUEST_NAME).read_bytes()
                ).hexdigest(),
                fixture_session.RECEIPT_NAME: hashlib.sha256(
                    (self.attempt / "scan" / fixture_session.RECEIPT_NAME).read_bytes()
                ).hexdigest(),
            },
            "fixture_close": self.fixture["close"],
            "phone_journal": {
                "path": str(self.attempt / "phone.json"),
                "status": "passed",
                "sha256": phone_hash,
            },
        }
        self.write("scan/result.json", inner)
        prepared = copy.deepcopy(inner)
        prepared["session_status"] = "pending"
        prepared.pop("phone_journal")
        prepared["cleanup_order"].pop()
        self.write("scan/prepared-result.json", prepared)
        self.result = {
            "schema_version": 1,
            "scope": evidence.SCOPE,
            "run_id": RUN,
            "platform": "android",
            "device": DEVICE,
            "app_id": APP,
            "apk_sha256": digest,
            "status": "passed",
            "host_gate_status": "pending",
            "rf": "scan-ui-observation",
            "scenario_status": "passed",
            "session_status": "passed",
            "phone_status": "passed",
            "fixture_status": "passed",
            "fixture_close": self.fixture["close"],
            "primary_error": None,
            "cleanup_errors": [],
            "phone_cleanup_errors": [],
            "cleanup_order": [
                "scan.run-prepared",
                "scan.result",
                "fixture.close-record",
                "fixture.lease-release",
                "fixture.lease-record",
                "bundle.prepare",
                "cleanup.complete",
            ],
        }
        # The in-process lane always prepares and restores the Bluetooth grants under the
        # phone lease, so a successful bundle carries that scope by construction.
        self.enable_permission_scope()

    def _prepare_outer(self) -> None:
        self.write(
            "prepared-result.json",
            dict(
                self.result,
                status="failed",
                cleanup_order=self.result["cleanup_order"][:-1],
            ),
        )

    def publish(self) -> None:
        if (
            self.result["status"] == "passed"
            and not (self.attempt / "prepared-result.json").exists()
        ):
            self._prepare_outer()
        evidence.publish_scan_bundle(self.attempt, self.result)

    def enable_permission_scope(self) -> None:
        request = json.loads((self.attempt / "request.json").read_bytes())
        request["authorize_bluetooth_permissions"] = True
        (self.attempt / "request.json").write_text(
            json.dumps(request, sort_keys=True), encoding="utf-8"
        )
        denied = {
            "android.permission.BLUETOOTH_SCAN": False,
            "android.permission.BLUETOOTH_CONNECT": False,
        }
        self.write(
            "platform/permission-scope.json",
            {
                "schema_version": 1,
                "scope": "android-bluetooth-permissions",
                "platform": "android",
                "device": DEVICE,
                "run_id": RUN,
                "package": APP,
                "user_id": 0,
                "permission_command_mode": "root",
                "status": "passed",
                "baseline_grants": denied,
                "prepared_grants": {permission: True for permission in denied},
                "restored_grants": denied,
            },
        )

    def test_formal_permission_scope_replays_and_requires_exact_restore(self) -> None:
        self.enable_permission_scope()
        restored = self.attempt / "platform/permission-scope.json"
        document = json.loads(restored.read_bytes())
        document["restored_grants"]["android.permission.BLUETOOTH_SCAN"] = True
        restored.write_text(json.dumps(document, sort_keys=True), encoding="utf-8")
        with self.assertRaises(ValueError):
            self.publish()

        document["restored_grants"]["android.permission.BLUETOOTH_SCAN"] = False
        restored.write_text(json.dumps(document, sort_keys=True), encoding="utf-8")
        self.publish()
        self.assertEqual(evidence.verify_scan_bundle(self.attempt), self.result)

    def test_shell_install_does_not_authorize_root_permission_commands(self) -> None:
        request = json.loads((self.attempt / "request.json").read_bytes())
        self.write("request.json", {**request, "use_root": False})
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "root authorization"):
            self.publish()

    def test_resealed_install_requires_explicit_shell_and_no_grants(self) -> None:
        self.publish()
        relative = "candidate/001-install.json"
        original = json.loads((self.attempt / relative).read_bytes())
        for field, value in (
            ("use_root", True),
            ("use_root", 0),
            ("use_root", None),
            ("test_only", True),
            ("grant", True),
            ("stdout_sha256", "0" * 64),
        ):
            with self.subTest(field=field, value=value):
                receipt = {**original, field: value}
                if value is None:
                    del receipt[field]
                self.write(relative, receipt)
                self.reseal()
                with self.assertRaisesRegex(evidence.ScanEvidenceError, "install"):
                    evidence.verify_scan_bundle(self.attempt)

    def test_historical_install_and_profile_are_inventory_only_and_still_check_hashes(
        self,
    ) -> None:
        self.publish()
        for name, reason in (
            ("candidate/001-install.json", "install"),
            (f"fixture/{fixture_session.PROFILE_NAME}", "canonical CUD"),
        ):
            with self.subTest(name=name):
                path = self.attempt / name
                original = path.read_bytes()
                document = json.loads(original)
                if name.startswith("candidate/"):
                    document["use_root"] = True
                else:
                    items = document["services"][0]["characteristics"]
                    updates = next(item for item in items if item["role"] == "updates")
                    updates["descriptors"][0]["initial_value_hex"] = b"Previous".hex()
                self.write(name, document)
                self.reseal()
                with self.assertRaisesRegex(evidence.ScanEvidenceError, reason):
                    evidence.verify_scan_bundle(self.attempt)
                history = evidence.read_historical_scan_bundle(self.attempt)
                self.assertEqual(history["verification"], "historical_inventory_only")
                self.assertIs(history["current_policy_verified"], False)
                self.assertNotIn("status", history)
                self.assertEqual(history["recorded_result"], self.result)
                path.write_bytes(original)
                with self.assertRaisesRegex(evidence.ScanEvidenceError, "inventory"):
                    evidence.read_historical_scan_bundle(self.attempt)

    def test_failed_install_checks_present_receipts_without_requiring_success(self):
        self.result.update(
            status="failed", host_gate_status="failed", primary_error="install refused"
        )
        name = "candidate/001-install.json"
        receipt = json.loads((self.attempt / name).read_bytes())
        receipt.update(status="failed", error="install refused")
        self.write(name, receipt)
        self.publish()
        self.assertEqual(evidence.verify_scan_bundle(self.attempt), self.result)
        for field, value in (
            ("use_root", True),
            ("grant", 0),
            ("test_only", True),
            ("stdout_sha256", "0" * 64),
        ):
            with self.subTest(field=field):
                self.write(name, {**receipt, field: value})
                self.reseal()
                with self.assertRaisesRegex(evidence.ScanEvidenceError, "install"):
                    evidence.verify_scan_bundle(self.attempt)

    def test_failed_bundle_cannot_publish_an_install_missing_safety_flags(self):
        self.result.update(
            status="failed", host_gate_status="failed", primary_error="late failure"
        )
        name = "candidate/001-install.json"
        receipt = json.loads((self.attempt / name).read_bytes())
        del receipt["use_root"]
        self.write(name, receipt)
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "install"):
            self.publish()

    def _borrow_android(self, scene=evidence.SCAN_SCENE):
        session = self.root / "12345678-1234-4234-8234-000000000001"
        session.mkdir()
        for name in ("candidate", "candidate.apk", "phone.json", "platform"):
            (self.attempt / name).rename(session / name)
        for path in session.rglob("*.json"):
            record = json.loads(path.read_bytes())
            if "run_id" in record:
                record["run_id"] = session.name
            if path.name == "finalization.json":
                record.update(action="force-stop", released_retained_app=True)
            path.write_text(json.dumps(record), encoding="utf-8")
        phone = str(session / "phone.json")
        release = {
            "schema_version": 1,
            "scope": evidence.ANDROID_SESSION_SCOPE,
            "session_id": session.name,
            "device": DEVICE,
            "app_id": APP,
            "apk_sha256": self.result["apk_sha256"],
            "status": "released",
            "cleanup_errors": [],
            "phone": {"path": phone, "status": "passed"},
        }
        (session / "session.json").write_text(json.dumps(release), encoding="utf-8")
        self._publish_borrowed(session, scene, "running")
        self.assertEqual(
            evidence.verify_android_session(session, [self.attempt]), release
        )
        return session

    def _publish_borrowed(self, session, scene, phone_status):
        phone = str(session / "phone.json")
        self.result.update(session_id=session.name, phone_status="borrowed")
        request = json.loads((self.attempt / "request.json").read_bytes())
        self.write("request.json", {**request, "session_id": session.name})
        for relative in ("scan/result.json", "scan/prepared-result.json"):
            inner = json.loads((self.attempt / relative).read_bytes())
            inner["cleanup_order"].remove("candidate.finalize")
            if relative == "scan/result.json":
                inner["phone_journal"] = {"path": phone, "status": phone_status}
                inner["phone_status"] = "borrowed"
                inner["cleanup_order"][-1] = "phone.borrowed"
            self.write(relative, inner)
        self._prepare_outer()
        evidence.publish_scan_bundle(
            self.attempt, self.result, scene=scene, session_root=session
        )

    def test_ios_session_replays_the_sealed_fault_and_its_application_receipt(self):
        scene = evidence.CANCELLATION_SCENE
        request = self._fault_scene(scene, platform="ios")
        session = self.root / "session" / SESSION_ID
        session.mkdir(parents=True)
        (self.root / "Synthetic.app").rename(session / "candidate.app")
        release = write_ios_release(session, DEVICE, APP)
        for filename, command in (
            ("02-install", "install.app"),
            ("04-launch", "process.launch"),
        ):
            write_json(
                session / f"candidate/{filename}.json",
                {
                    "info": {
                        "commandType": f"devicectl.device.{command}",
                        "arguments": ["--device", DEVICE, APP],
                    },
                    "result": {
                        "deviceIdentifier": "synthetic-core",
                        "installedApplications": [{"bundleID": APP}],
                    },
                },
            )
        write_json(session / "candidate/ios-identity-test/01-processes-before.json", {})
        for directory in ("candidate", "platform"):
            shutil.rmtree(self.attempt / directory)
        for file in ("candidate.apk", "phone.json"):
            (self.attempt / file).unlink()
        for field in (
            "apk_sha256",
            "activity",
            "authorize_bluetooth_permissions",
            "use_root",
        ):
            del request[field]
        request.update(
            executable="Synthetic",
            team="TESTTEAM01",
            identity="Apple Development: Test",
        )
        self.write("request.json", request)
        del self.result["apk_sha256"]
        self.result["app_tree_sha256"] = request["app_tree_sha256"]
        self._publish_borrowed(session, scene, "held")
        self.assertEqual(evidence.verify_ios_session(session, [self.attempt]), release)
        (self.attempt / "driver/receipt-settle.json").unlink()
        self.reseal()
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "receipt-settle"):
            evidence.verify_ios_session(session, [self.attempt])

    def test_borrowed_scene_and_released_session_both_reject_root_install(self) -> None:
        session = self._borrow_android()
        path = session / "candidate/001-install.json"
        receipt = json.loads(path.read_bytes())
        receipt["use_root"] = True
        path.write_text(json.dumps(receipt), encoding="utf-8")
        with (
            self.subTest("scene"),
            self.assertRaisesRegex(evidence.ScanEvidenceError, "install"),
        ):
            evidence.verify_scan_bundle(self.attempt, session_root=session)
        with (
            self.subTest("session"),
            self.assertRaisesRegex(evidence.ScanEvidenceError, "install"),
        ):
            evidence.verify_android_session(session, [self.attempt])
        self.result.update(
            status="failed", host_gate_status="failed", primary_error="late failure"
        )
        self.write("result.json", self.result)
        self.reseal()
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "install"):
            evidence.verify_scan_bundle(self.attempt, session_root=session)

    def test_session_replays_sealed_fault_proof_and_runtime(self):
        scene = evidence.CCC_ENABLE_REJECT_SCENE
        self._fault_scene(scene)
        session = self._borrow_android(scene)
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "duplicate"):
            evidence.verify_android_session(session, [self.attempt, self.attempt])
        manifest = json.loads((self.attempt / "manifest.json").read_bytes())
        base = manifest.copy()
        current = base.pop("nrfix")
        for recorded in (
            {"nrfix": {"version": "old", "sha256": "a" * 64}},
            {"nrftest": current},
        ):
            with self.subTest(recorded=recorded):
                self.write("manifest.json", {**base, **recorded})
                with self.assertRaisesRegex(
                    evidence.ScanEvidenceError, "nrfix runtime mismatch"
                ):
                    evidence.verify_android_session(session, [self.attempt])
        self.write("manifest.json", manifest)
        name = "driver/record.json"
        record = json.loads((self.attempt / name).read_bytes())
        del record["peer_hold"]
        self.write(name, record)
        self.reseal()
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "peer_hold"):
            evidence.verify_android_session(session, [self.attempt])

    def test_missing_or_foreign_fixture_runtime_is_inventory_only(self) -> None:
        self.publish()
        manifest = json.loads((self.attempt / "manifest.json").read_bytes())
        current = manifest.pop("nrfix")
        self.assertEqual(current, evidence.runtime_identity())
        self.assertNotIn("nrftest", manifest)
        for recorded in (
            {},
            {"nrfix": dict(current, version="0.0.1")},
            {"nrfix": dict(current, sha256="a" * 64)},
            {"nrftest": {"version": "old", "sha256": "b" * 64}},
            {"nrftest": current},
        ):
            with self.subTest(recorded=recorded):
                self.write("manifest.json", {**manifest, **recorded})
                path = self.attempt / "manifest.json"
                original = path.read_bytes()
                with self.assertRaisesRegex(
                    evidence.ScanEvidenceError, "nrfix runtime mismatch"
                ):
                    evidence.verify_scan_bundle(self.attempt)
                history = evidence.read_historical_scan_bundle(self.attempt)
                self.assertEqual(history["verification"], "historical_inventory_only")
                self.assertIs(history["current_policy_verified"], False)
                self.assertEqual(history["recorded_result"], self.result)
                self.assertEqual(path.read_bytes(), original)

    def test_ambiguous_or_malformed_runtime_is_never_valid_inventory(self):
        self.publish()
        manifest = json.loads((self.attempt / "manifest.json").read_bytes())
        current = manifest.pop("nrfix")
        self.write("manifest.json", dict(manifest, nrfix=current, nrftest=current))
        for verify in (
            evidence.verify_scan_bundle,
            evidence.read_historical_scan_bundle,
        ):
            with (
                self.subTest(verify=verify.__name__),
                self.assertRaisesRegex(
                    evidence.ScanEvidenceError, "ambiguous fixture runtime"
                ),
            ):
                verify(self.attempt)
        for package in ("nrftest", "nrfix"):
            for identity in (
                None,
                dict(current, version=""),
                dict(current, sha256="invalid"),
                dict(current, extra=True),
            ):
                with self.subTest(package=package, identity=identity):
                    self.write("manifest.json", {**manifest, package: identity})
                    with self.assertRaisesRegex(
                        evidence.ScanEvidenceError, f"invalid historical {package}"
                    ):
                        evidence.read_historical_scan_bundle(self.attempt)

    def test_historical_inventory_never_requires_current_sdk_admission(self):
        self.publish()
        manifest = json.loads((self.attempt / "manifest.json").read_bytes())
        current = manifest.pop("nrfix")
        with patch.object(
            evidence, "runtime_identity", side_effect=ValueError("no SDK")
        ):
            for package in ("nrfix", "nrftest"):
                with self.subTest(package=package):
                    self.write("manifest.json", {**manifest, package: current})
                    history = evidence.read_historical_scan_bundle(self.attempt)
                    self.assertIs(history["current_policy_verified"], False)
                    with self.assertRaisesRegex(ValueError, "no SDK"):
                        evidence.verify_scan_bundle(self.attempt)

    def test_success_replays_offline_and_survives_relocation(self) -> None:
        self.publish()
        self.assertEqual(evidence.verify_scan_bundle(self.attempt), self.result)
        relocated = self.root / "relocated"
        shutil.copytree(self.attempt, relocated)
        request = relocated / "fixture" / fixture_session.REQUEST_NAME
        now_ns = time.time_ns()
        os.utime(request, ns=(now_ns, now_ns))
        self.assertEqual(evidence.verify_scan_bundle(relocated), self.result)

    def _rewrite_as_scene(self, scene: evidence.SceneEvidence) -> None:
        """Re-label the same host facts for another managed scene."""
        request = json.loads((self.attempt / "request.json").read_bytes())
        request["scope"] = scene.scope("android")
        self.write("request.json", request)
        record = json.loads((self.attempt / "driver/record.json").read_bytes())
        record["plan"] = scene.name
        record["phases"][0]["name"] = scene.name
        self.write("driver/record.json", record)
        for name in ("scan/result.json", "scan/prepared-result.json"):
            inner = json.loads((self.attempt / name).read_bytes())
            inner["scope"] = scene.inner_scope
            inner["observations"] = list(scene.trace)
            inner["driver"]["plan"] = scene.name
            inner["driver"]["phases"] = [scene.name]
            self.write(name, inner)
        self.result["scope"] = scene.scope("android")
        self.result["rf"] = scene.rf
        self._prepare_outer()

    def test_an_authorized_release_replays_and_an_unauthorized_one_does_not(
        self,
    ) -> None:
        """A scene sequence may stop the App it launched, but never silently.

        The success contract otherwise requires the App to still be running, because that
        is the evidence a human inspects and the proof that no foreign process was
        adopted. A receipt that says `force-stop` therefore has to say the caller asked
        for it; otherwise the bundle is describing an unexplained stop.
        """
        final = json.loads((self.attempt / "candidate/finalization.json").read_bytes())
        final["action"] = "force-stop"
        final["released_retained_app"] = True
        self.write("candidate/finalization.json", final)
        self.publish()
        self.assertEqual(evidence.verify_scan_bundle(self.attempt), self.result)

    def test_a_stop_without_the_release_flag_cannot_support_success(self) -> None:
        final = json.loads((self.attempt / "candidate/finalization.json").read_bytes())
        final["action"] = "force-stop"
        self.write("candidate/finalization.json", final)
        with self.assertRaises(evidence.ScanEvidenceError):
            evidence.publish_scan_bundle(self.attempt, self.result)

    def test_a_release_flag_cannot_describe_a_retained_app(self) -> None:
        final = json.loads((self.attempt / "candidate/finalization.json").read_bytes())
        final["released_retained_app"] = True
        self.write("candidate/finalization.json", final)
        with self.assertRaises(evidence.ScanEvidenceError):
            evidence.publish_scan_bundle(self.attempt, self.result)

    def test_notification_scene_publishes_and_replays_under_its_own_scope(self) -> None:
        self._rewrite_as_scene(evidence.NOTIFICATION_SCENE)

        path = evidence.publish_scan_bundle(
            self.attempt, self.result, scene=evidence.NOTIFICATION_SCENE
        )
        replayed = evidence.verify_scan_bundle(path.parent)
        self.assertEqual(replayed, self.result)
        self.assertEqual(replayed["scope"], "formal-android-managed-notification")
        self.assertEqual(replayed["rf"], "notification-ui-observation")

    def test_relabelled_scan_cannot_prove_a_peer_fault(self) -> None:
        cases = (
            evidence.CANCELLATION_SCENE,
            evidence.WRITE_REJECT_SCENE,
            evidence.CCC_ENABLE_REJECT_SCENE,
            evidence.CCC_DISABLE_REJECT_SCENE,
        )
        pristine = Path(self.temporary.name) / "pristine"
        shutil.copytree(self.attempt, pristine)
        for scene in cases:
            with self.subTest(scene=scene.name):
                attempt = Path(self.temporary.name) / scene.name
                shutil.copytree(pristine, attempt)
                self.attempt = attempt
                self._rewrite_as_scene(scene)
                with self.assertRaisesRegex(
                    evidence.ScanEvidenceError, "fault evidence"
                ):
                    evidence.publish_scan_bundle(attempt, self.result, scene=scene)
                self.assertFalse((attempt / "manifest.json").exists())

    def _fault_scene(self, scene, surface="rn", platform="android"):
        plan = self.fixture["plan"]
        sub, gatt, service_data, local_name = derive_scene_targets(plan, scene)
        request = json.loads((self.attempt / "request.json").read_bytes())
        request.pop("test_apk_sha256")
        output = self.attempt / "driver"
        output.rename(self.root / f"unused-{scene.name}-{surface}-{platform}")
        args = {
            "scene": scene,
            "surface": surface,
            "device": DEVICE,
            "app_id": APP,
            "output": output,
            "cwd": self.root,
            "expected_local_name": local_name,
            "service_filter": plan.contract.service_uuid,
            "expected_service_data": service_data,
            "expected_manufacturer_data": advertising_manufacturer_data(plan),
            "subscription": sub,
            "gatt": gatt,
        }
        if platform == "android":
            driver = inproc_driver.InProcessAndroidSceneDriver(
                apk=self.attempt / "candidate.apk", activity=request["activity"], **args
            )
        else:
            app = self.root / "Synthetic.app"
            app.mkdir(exist_ok=True)
            (app / "Info.plist").write_text("offline")
            driver = inproc_driver.InProcessIosSceneDriver(app_path=app, **args)
            request["app_tree_sha256"] = driver._app_tree_sha256
        info, observations, boot = drive_fault(
            driver, plan, self.root / f"peer-{scene.name}-{surface}-{platform}"
        )
        request.update(scope=scene.scope(platform), driver_kind=driver.kind)
        self.write("request.json", request)
        self.result.update(platform=platform, scope=scene.scope(platform), rf=scene.rf)
        self.result["fixture_close"]["boot_nonce"] = boot
        close = json.loads((self.attempt / "fixture/close.json").read_bytes())
        close["receipt"] = self.result["fixture_close"]
        self.write("fixture/close.json", close)
        for name in ("scan/result.json", "scan/prepared-result.json"):
            inner = json.loads((self.attempt / name).read_bytes())
            inner.update(
                scope=scene.inner_scope,
                platform=platform,
                observations=observations,
                fixture_close=close["receipt"],
                driver=info,
                driver_session_id=driver.session,
            )
            self.write(name, inner)
        self._prepare_outer()
        return request

    def test_fault_receipt_rejects_changed_timeouts_and_extra_fields(self):
        self._fault_scene(evidence.CANCELLATION_SCENE, platform="ios")
        driver = self.attempt / "driver"
        receipt = json.loads((driver / "scene-cancellation.json").read_bytes())[
            "receipt"
        ]
        # The synthetic driver normally starts at activate (no fresh-install prompts).
        receipt["steps"][0].update(
            op="answerAlert", step={"op": "answerAlert", "grace": 0.5, "timeout": 4.0}
        )
        steps = tuple(copy.deepcopy(row["step"]) for row in receipt["steps"])

        def validate():
            require_plan_receipt(
                receipt,
                driver=receipt["driver"],
                run_id=receipt["run_id"],
                scene="cancellation",
                steps=steps,
            )

        echo = receipt["steps"][0]["step"]
        echo["timeout"] = 4
        validate()
        for changed in (True, 4.1, "4", None):
            with (
                self.subTest(changed=changed),
                self.assertRaisesRegex(ValueError, "step 0 mismatch"),
            ):
                echo["timeout"] = changed
                validate()
        echo["timeout"] = 4
        echo["extra"] = None
        with self.assertRaisesRegex(ValueError, "step 0 mismatch"):
            validate()

    def test_in_process_fault_witnesses_replay_for_every_mobile_client(self):
        for platform in ("android", "ios"):
            for surface in ("rn", "tauri", "flutter"):
                for kind in sorted(evidence.FAULT_KINDS):
                    with self.subTest(platform=platform, surface=surface, kind=kind):
                        scene = evidence.SCENES[kind]
                        request = self._fault_scene(scene, surface, platform)
                        docs = {
                            str(p.relative_to(self.attempt)): json.loads(p.read_bytes())
                            for p in self.attempt.rglob("*.json")
                        }
                        evidence._automation_facts(
                            docs, self.result, docs["scan/result.json"]
                        )
                        verify_fault_scene(
                            scene, self.fixture["plan"], docs, self.result, request
                        )
                        self.attempt = self.root / f"next-{platform}-{surface}-{kind}"
                        self.attempt.mkdir()
                        self._make_success()

    def test_fault_replay_uses_the_verified_plan_even_if_the_profile_is_replaced(self):
        scene = evidence.WRITE_REJECT_SCENE
        request = self._fault_scene(scene)
        evidence.publish_scan_bundle(self.attempt, self.result, scene=scene)
        files = json.loads((self.attempt / "manifest.json").read_bytes())["files"]
        docs = evidence._documents(self.attempt, files, time.monotonic() + 30)
        plan = self.fixture["plan"]
        plan.profile_path.write_bytes(b"{}")

        verify_fault_scene(scene, plan, docs, self.result, request)
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "manifest inventory"):
            evidence.verify_scan_bundle(self.attempt)

    def test_resealed_profile_requires_the_same_bytes_and_execution_plan(self):
        self.publish()
        plan = self.fixture["plan"]
        changed = replace(plan.profile_plan, local_name="Other")
        with (
            patch.object(
                fixture_session,
                "load_session",
                return_value=replace(plan, profile_plan=changed),
            ),
            self.assertRaisesRegex(evidence.ScanEvidenceError, "profile differs"),
        ):
            evidence.verify_scan_bundle(self.attempt)

        plan.profile_path.write_bytes(plan.profile_path.read_bytes() + b"\n")
        self.reseal()
        with self.assertRaisesRegex(
            evidence.ScanEvidenceError, "snapshot hash mismatch"
        ):
            evidence.verify_scan_bundle(self.attempt)
        # Simulate the original file reappearing only during the provider's read.
        with (
            patch.object(fixture_session, "load_session", return_value=plan),
            self.assertRaisesRegex(evidence.ScanEvidenceError, "profile differs"),
        ):
            evidence.verify_scan_bundle(self.attempt)

    def test_all_four_fault_scenes_seal_and_replay_with_emulated_peer(self):
        for kind in sorted(evidence.FAULT_KINDS):
            with self.subTest(kind=kind):
                scene = evidence.SCENES[kind]
                self._fault_scene(scene)
                evidence.publish_scan_bundle(self.attempt, self.result, scene=scene)
                self.assertEqual(evidence.verify_scan_bundle(self.attempt), self.result)
                self.attempt = self.root / f"after-{kind}"
                self.attempt.mkdir()
                self._make_success()

    def test_offline_cli_replays_sealed_fault_from_cold_imports(self):
        scene = evidence.WRITE_REJECT_SCENE
        self._fault_scene(scene)
        evidence.publish_scan_bundle(self.attempt, self.result, scene=scene)
        result = subprocess.run(
            [sys.executable, "-B", "-m", "tools.rf.evidence", str(self.attempt)],
            cwd=Path(__file__).resolve().parents[3],
            check=False,
            capture_output=True,
            text=True,
            timeout=20,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["integrity_status"], "passed")
        self.assertNotIn("found in sys.modules", result.stderr)

    def test_resealed_prepared_documents_cannot_contradict_a_pass(self):
        scene = evidence.CANCELLATION_SCENE
        self._fault_scene(scene)
        evidence.publish_scan_bundle(self.attempt, self.result, scene=scene)
        for name in ("scan/prepared-result.json", "prepared-result.json"):
            original = json.loads((self.attempt / name).read_bytes())
            for field, value in (
                ("scenario_status", "failed"),
                ("session_status", "failed"),
                ("host_gate_status", "failed"),
                ("platform", "ios"),
                ("cleanup_order", ["phone.finish", "fixture.close"]),
                ("cleanup_errors", ["failed cleanup"]),
                ("phone_cleanup_errors", ["phone failed"]),
            ):
                with self.subTest(name=name, field=field):
                    self.write(name, {**original, field: value})
                    self.reseal()
                    with self.assertRaisesRegex(evidence.ScanEvidenceError, "prepared"):
                        evidence.verify_scan_bundle(self.attempt)
            (self.attempt / name).unlink()
            self.reseal()
            with self.assertRaisesRegex(evidence.ScanEvidenceError, "prepared"):
                evidence.verify_scan_bundle(self.attempt)
            self.write(name, original)

    def test_resealed_write_refusal_cannot_move_to_recovery(self):
        scene = evidence.WRITE_REJECT_SCENE
        self._fault_scene(scene)
        evidence.publish_scan_bundle(self.attempt, self.result, scene=scene)
        inverted = _write_reject_ledger(refused_attempt=2)
        for filename in (
            "scene-write-reject.json",
            "phase-settle.json",
            "receipt-settle.json",
        ):
            name = f"driver/{filename}"
            document = json.loads((self.attempt / name).read_bytes())
            receipt = document.get("receipt", document)
            key = "settle::ledger" if filename.startswith("scene-") else "ledger"
            receipt["observations"][key] = inverted
            row = next(row for row in receipt["steps"] if row["step"].get("as") == key)
            row["observed"]["text"] = inverted
            self.write(name, document)
        self.reseal()
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "only failure"):
            evidence.verify_scan_bundle(self.attempt)

    def test_failed_scene_preserves_a_missing_prepared_snapshot(self):
        scene = evidence.WRITE_REJECT_SCENE
        self._fault_scene(scene)
        (self.attempt / "scan/prepared-result.json").unlink()
        (self.attempt / "prepared-result.json").unlink()
        failure = "bundle.prepare: publication failed"
        path = "scan/result.json"
        inner = json.loads((self.attempt / path).read_bytes())
        inner.update(
            session_status="failed", host_gate_status="failed", cleanup_errors=[failure]
        )
        self.write(path, inner)
        self.result.update(
            status="failed",
            session_status="failed",
            host_gate_status="failed",
            cleanup_errors=[failure],
        )
        evidence.publish_scan_bundle(self.attempt, self.result, scene=scene)
        self.assertEqual(evidence.verify_scan_bundle(self.attempt), self.result)

    def test_failed_fault_scene_keeps_partial_witnesses(self):
        scene = evidence.CANCELLATION_SCENE
        self._fault_scene(scene)
        failure = "lost RESOLVE reply"
        record = json.loads((self.attempt / "driver/record.json").read_bytes())
        record.update(
            status="failed",
            primary_error=failure,
            completed_handoffs=["hold-arm", "hold-verify"],
        )
        record["peer_hold"]["firmware"] = None
        self.write("driver/record.json", record)
        for name in ("scan/prepared-result.json", "scan/result.json"):
            inner = json.loads((self.attempt / name).read_bytes())
            inner.update(
                primary_error=failure, scenario_status="failed", observations=[]
            )
            if name == "scan/result.json":
                inner.update(session_status="failed", host_gate_status="failed")
            self.write(name, inner)
        self.result.update(
            status="failed",
            primary_error=failure,
            scenario_status="failed",
            session_status="failed",
            host_gate_status="failed",
        )
        self.write(
            "prepared-result.json",
            dict(
                self.result,
                host_gate_status="pending",
                cleanup_order=self.result["cleanup_order"][:-1],
            ),
        )
        evidence.publish_scan_bundle(self.attempt, self.result, scene=scene)
        replayed = evidence.verify_scan_bundle(self.attempt)
        self.assertEqual(replayed["status"], "failed")
        self.assertEqual(replayed["primary_error"], failure)

    def test_sealed_write_rejection_requires_peer_and_application_proof(self):
        scene = evidence.WRITE_REJECT_SCENE
        self._fault_scene(scene)
        evidence.publish_scan_bundle(self.attempt, self.result, scene=scene)
        self.assertEqual(evidence.verify_scan_bundle(self.attempt), self.result)
        record = json.loads((self.attempt / "driver/record.json").read_bytes())
        proof = record["peer_hold"]
        status = status_from_document(proof["firmware"])

        def reticket(**changes):
            ticket = replace(status.ticket, **changes)
            return dict(
                proof,
                arm=dict(proof["arm"], ticket=ticket_document(ticket)),
                firmware=status_document(replace(status, ticket=ticket)),
            )

        cases = [
            ("missing", None),
            ("owner", reticket(owner_nonce=b"x" * 16)),
            ("boot", reticket(boot_nonce=b"y" * 16)),
            ("handle", reticket(handle=status.ticket.handle + 1)),
            (
                "changed request and capture",
                dict(
                    proof,
                    arm=dict(proof["arm"], requested_hex="7a"),
                    firmware=status_document(replace(status, observed=b"z")),
                ),
            ),
            (
                "outstanding owner",
                dict(
                    proof,
                    firmware=status_document(
                        replace(status, refs=replace(status.refs, evidence_pending=1))
                    ),
                ),
            ),
            ("held", dict(proof, held=1)),
            ("decision", dict(proof, decision="COMMIT")),
            (
                "winner",
                dict(
                    proof,
                    firmware=status_document(replace(status, winner=Winner.COMMIT)),
                ),
            ),
            (
                "transmit",
                dict(
                    proof,
                    firmware=status_document(
                        replace(status, flags=status.flags | StatusFlags.TX_FAILED)
                    ),
                ),
            ),
            (
                "payload",
                dict(proof, firmware=status_document(replace(status, observed=b"z"))),
            ),
        ]
        for field, bad in (
            ("role", "updates"),
            ("target_uuid", "foreign"),
            ("target_handle", 42),
            ("peer", "00"),
            ("profile_sha256", "0" * 64),
            ("requested_hex", "78"),
        ):
            cases.append((field, dict(proof, arm={**proof["arm"], field: bad})))
        for label, bad in cases:
            with self.subTest(label=label):
                changed = dict(record, peer_hold=bad)
                if bad is None:
                    del changed["peer_hold"]
                self.write("driver/record.json", changed)
                self.reseal()
                with self.assertRaises(evidence.ScanEvidenceError):
                    evidence.verify_scan_bundle(self.attempt)
                if bad is None:
                    self.assertFalse(
                        evidence.read_historical_scan_bundle(self.attempt)[
                            "current_policy_verified"
                        ]
                    )
        self.write("driver/record.json", record)
        for name, change in (
            ("record.json", lambda d: d["phases"][1].update(host=None)),
            ("record.json", lambda d: d["completed_handoffs"].reverse()),
            ("plan.json", lambda d: d["phases"][1].update(steps=[])),
            ("scene-write-reject.json", lambda d: d["receipt"].update(scene="scan")),
            (
                "scene-write-reject.json",
                lambda d: d["receipt"].update(run_id="foreign"),
            ),
            ("scene-write-reject.json", lambda d: d["receipt"].update(steps=[])),
            (
                "scene-write-reject.json",
                lambda d: d["receipt"].update(driver="foreign"),
            ),
            (
                "scene-write-reject.json",
                lambda d: d["receipt"]["steps"][0].update(ok=False),
            ),
            (
                "scene-write-reject.json",
                lambda d: next(
                    r for r in d["receipt"]["steps"] if r["op"] == "setText"
                )["step"].update(text="foreign"),
            ),
            (
                "scene-write-reject.json",
                lambda d: next(
                    r for r in d["receipt"]["steps"] if r["op"] == "handoff"
                )["observed"].update(handoff="publish"),
            ),
            ("phase-dispatch.json", lambda d: d["receipt"].update(driver="foreign")),
            ("receipt-settle.json", lambda d: d.update(observations={})),
        ):
            with self.subTest(filename=name):
                path = self.attempt / "driver" / name
                original = path.read_bytes()
                doc = json.loads(original)
                change(doc)
                self.write(f"driver/{name}", doc)
                self.reseal()
                with self.assertRaises(evidence.ScanEvidenceError):
                    evidence.verify_scan_bundle(self.attempt)
                path.write_bytes(original)

    def test_a_rejection_scene_cannot_borrow_another_scene_s_trace(self) -> None:
        self._rewrite_as_scene(evidence.WRITE_REJECT_SCENE)
        inner = json.loads((self.attempt / "scan/result.json").read_bytes())
        inner["observations"] = list(evidence.CANCELLATION_SCENE.trace)
        self.write("scan/result.json", inner)
        with self.assertRaises(evidence.ScanEvidenceError):
            evidence.publish_scan_bundle(
                self.attempt, self.result, scene=evidence.WRITE_REJECT_SCENE
            )

    def test_a_final_result_may_not_keep_a_pending_verdict(self) -> None:
        pending = copy.deepcopy(self.result)
        pending["session_status"] = "pending"
        self.result = pending
        with self.assertRaises(evidence.ScanEvidenceError):
            self.publish()

    def test_a_scan_typed_prepared_result_cannot_ride_a_subscription_bundle(
        self,
    ) -> None:
        self._rewrite_as_scene(evidence.NOTIFICATION_SCENE)
        prepared = copy.deepcopy(self.result)
        prepared["session_status"] = "pending"
        prepared["scope"] = evidence.SCAN_SCENE.scope("android")
        prepared["rf"] = evidence.SCAN_SCENE.rf
        self.write("prepared-result.json", prepared)
        with self.assertRaises(evidence.ScanEvidenceError):
            evidence.publish_scan_bundle(
                self.attempt, self.result, scene=evidence.NOTIFICATION_SCENE
            )

    def test_a_scan_scope_cannot_carry_a_subscription_trace(self) -> None:
        self._rewrite_as_scene(evidence.NOTIFICATION_SCENE)
        with self.assertRaises(evidence.ScanEvidenceError):
            evidence.publish_scan_bundle(self.attempt, self.result)

    def test_a_subscription_scope_cannot_keep_the_scan_trace(self) -> None:
        self._rewrite_as_scene(evidence.NOTIFICATION_SCENE)
        inner = json.loads((self.attempt / "scan/result.json").read_bytes())
        inner["observations"] = list(evidence.SCAN_SCENE.trace)
        self.write("scan/result.json", inner)
        with self.assertRaises(evidence.ScanEvidenceError):
            evidence.publish_scan_bundle(
                self.attempt, self.result, scene=evidence.NOTIFICATION_SCENE
            )

    def test_prepared_primary_error_cannot_be_dropped_by_final_result(self) -> None:
        prepared = copy.deepcopy(self.result)
        prepared.update(
            status="failed",
            primary_error="OSError: inner publication failed",
            cleanup_order=self.result["cleanup_order"],
        )
        self.write("prepared-result.json", prepared)
        with self.assertRaises(ValueError):
            self.publish()

    def test_failed_released_lease_preserves_observed_identity_mismatch(self) -> None:
        self.publish()
        lease = self.attempt / "fixture/lease.json"
        document = json.loads(lease.read_bytes())
        document["observed_resource_identity"] = "nrf-usb:OTHER"
        lease.write_text(json.dumps(document, sort_keys=True), encoding="utf-8")
        result = json.loads((self.attempt / "result.json").read_bytes())
        result.update(
            status="failed",
            host_gate_status="failed",
            fixture_status="failed",
            primary_error=None,
            cleanup_errors=["fixture selected identity mismatch"],
        )
        (self.attempt / "result.json").write_text(
            json.dumps(result, sort_keys=True), encoding="utf-8"
        )
        prepared = json.loads((self.attempt / "prepared-result.json").read_bytes())
        self.write("prepared-result.json", dict(prepared, fixture_status="failed"))
        self.reseal()
        self.assertEqual(evidence.verify_scan_bundle(self.attempt), result)
        self.assertEqual(
            json.loads(lease.read_bytes())["observed_resource_identity"],
            "nrf-usb:OTHER",
        )

    def test_success_rejects_observed_identity_mismatch(self) -> None:
        self.publish()
        lease = self.attempt / "fixture/lease.json"
        document = json.loads(lease.read_bytes())
        document["observed_resource_identity"] = "nrf-usb:OTHER"
        lease.write_text(json.dumps(document, sort_keys=True), encoding="utf-8")
        self.reseal()
        with self.assertRaises(ValueError):
            evidence.verify_scan_bundle(self.attempt)

    def test_resealed_lease_pid_and_close_receipt_tampering_fails(self) -> None:
        self.publish()
        lease = self.attempt / "fixture/lease.json"
        document = json.loads(lease.read_bytes())
        document.update(fixture_pid=None, fixture_pgid=None)
        lease.write_text(json.dumps(document, sort_keys=True), encoding="utf-8")
        self.reseal()
        with self.assertRaises(ValueError):
            evidence.verify_scan_bundle(self.attempt)

    def test_resealed_noncanonical_close_receipt_cannot_pass(self) -> None:
        self.publish()
        bad = {
            **self.fixture["close"],
            "boot_nonce": "aa",
            "supported_settings": 0,
            "current_settings": 1024,
        }
        for relative in (
            "fixture/close.json",
            "scan/result.json",
            "scan/prepared-result.json",
        ):
            path = self.attempt / relative
            document = json.loads(path.read_bytes())
            if relative == "fixture/close.json":
                document["receipt"] = bad
            else:
                document["fixture_close"] = bad
            path.write_text(json.dumps(document, sort_keys=True), encoding="utf-8")
        result = json.loads((self.attempt / "result.json").read_bytes())
        result["fixture_close"] = bad
        (self.attempt / "result.json").write_text(
            json.dumps(result, sort_keys=True), encoding="utf-8"
        )
        self.reseal()
        with self.assertRaises(ValueError):
            evidence.verify_scan_bundle(self.attempt)

    def test_inner_handoff_requires_driver_and_fixture_plan_identity(self) -> None:
        self.publish()
        path = self.attempt / "scan/result.json"
        inner = json.loads(path.read_bytes())
        inner["driver_session_id"] = "foreign-session"
        inner["fixture"]["profile_sha256"] = "0" * 64
        path.write_text(json.dumps(inner, sort_keys=True), encoding="utf-8")
        self.reseal()
        with self.assertRaises(ValueError):
            evidence.verify_scan_bundle(self.attempt)

    def test_inner_prepared_primary_error_must_survive_final_inner_result(self) -> None:
        self.publish()
        path = self.attempt / "scan/prepared-result.json"
        prepared = json.loads(path.read_bytes())
        prepared["primary_error"] = "OSError: inner cleanup failed"
        path.write_text(json.dumps(prepared, sort_keys=True), encoding="utf-8")
        self.reseal()
        with self.assertRaises(ValueError):
            evidence.verify_scan_bundle(self.attempt)

    def test_resealed_identity_lease_fixture_cleanup_and_inner_trace_tampering_fails(
        self,
    ) -> None:
        self.publish()
        mutations = (
            (
                "result identity",
                "result.json",
                {"run_id": "12345678-1234-4234-8234-000000000000"},
            ),
            ("lease", "fixture/lease.json", {"resource_identity": "nrf-usb:OTHER"}),
            (
                "fixture proof",
                "fixture/close.json",
                {"receipt": {**self.fixture["close"], "resources_closed": False}},
            ),
            ("cleanup order", "result.json", {"cleanup_order": ["phone.finish"]}),
            ("inner trace", "scan/result.json", {"observations": TRACE[:-1]}),
        )
        for label, relative, changes in mutations:
            with self.subTest(label=label):
                path = self.attempt / relative
                document = json.loads(path.read_bytes())
                document.update(changes)
                path.write_text(json.dumps(document, sort_keys=True), encoding="utf-8")
                self.reseal()
                with self.assertRaises(ValueError):
                    evidence.verify_scan_bundle(self.attempt)
                # Restore the original sealed bytes for the next independent attack.
                self.tearDownAttempt()

    def reseal(self) -> None:
        manifest_path = self.attempt / "manifest.json"
        manifest = json.loads(manifest_path.read_bytes())
        files, directories, _ = evidence._snapshot(
            self.attempt, evidence.time.monotonic() + evidence.MAX_SECONDS
        )
        result = json.loads((self.attempt / "result.json").read_bytes())
        manifest.update(evidence._summary(result), files=files, directories=directories)
        manifest_path.write_text(json.dumps(manifest, sort_keys=True), encoding="utf-8")

    def tearDownAttempt(self) -> None:
        # Rebuild the complete fixture instead of resealing attacker-controlled
        # bytes. The test deliberately proves that a forged inventory is not a pass.
        shutil.rmtree(self.attempt)
        self.attempt.mkdir()
        self._make_success()
        self.publish()

    def test_late_success_publication_retracts_manifest_on_deadline(self) -> None:
        self._prepare_outer()
        original = evidence.publish_new_json

        def delayed(path, value, **kwargs):
            digest = original(path, value, **kwargs)
            if path.name == "manifest.json":
                time.sleep(0.7)
            return digest

        with (
            patch.object(evidence, "publish_new_json", side_effect=delayed),
            self.assertRaises(TimeoutError),
        ):
            evidence.publish_scan_bundle(
                self.attempt, self.result, deadline=time.monotonic() + 0.5
            )
        self.assertTrue((self.attempt / "result.json").exists())
        self.assertFalse((self.attempt / "manifest.json").exists())

    def test_failed_start_record_preserves_verified_close_without_fake_primary(
        self,
    ) -> None:
        (self.attempt / "fixture/start.json").unlink()
        self.result.update(
            status="failed",
            host_gate_status="failed",
            fixture_status="failed",
            primary_error=None,
            cleanup_errors=["fixture.start-record: publication failed"],
        )
        published = evidence.publish_scan_bundle(self.attempt, self.result)
        verified = evidence.verify_scan_bundle(published.parent)
        self.assertEqual(verified["status"], "failed")
        self.assertIsNone(verified["primary_error"])
        self.assertEqual(verified["fixture_status"], "failed")
        self.assertEqual(verified["fixture_close"], self.fixture["close"])
        self.assertFalse((self.attempt / "fixture/start.json").exists())

    def test_failed_attestation_preserves_inputs_without_fabricating_receipt(
        self,
    ) -> None:
        (self.attempt / "fixture" / fixture_session.RECEIPT_NAME).unlink()
        shutil.rmtree(self.attempt / "scan")
        (self.attempt / "prepared-result.json").unlink(missing_ok=True)
        self.write(
            "fixture/start.json",
            {
                "run_id": RUN,
                "status": "failed",
                "resource_identity": RESOURCE,
                "error": "installed attestation unavailable",
            },
        )
        self.write(
            "fixture/close.json",
            {
                "run_id": RUN,
                "resource_identity": RESOURCE,
                "status": "failed",
                "receipt": None,
                "error": "passive closure not verified",
            },
        )
        self.write(
            "phone.json",
            {
                "run_id": RUN,
                "platform": "android",
                "device": DEVICE,
                "status": "not_acquired",
                "actions": [],
                "primary_error": None,
                "cleanup_errors": [],
                "initial_state": None,
                "final_state": None,
            },
        )
        self.result.update(
            status="failed",
            host_gate_status="failed",
            scenario_status="not_run",
            session_status="not_run",
            phone_status="not_acquired",
            fixture_status="failed",
            fixture_close=None,
            primary_error="installed attestation unavailable",
            cleanup_errors=["fixture.close: passive closure not verified"],
            cleanup_order=[
                "fixture.close",
                "fixture.close-record",
                "fixture.lease-release",
                "fixture.lease-record",
                "bundle.prepare",
            ],
        )
        published = evidence.publish_scan_bundle(self.attempt, self.result)
        self.assertFalse(
            (self.attempt / "fixture" / fixture_session.RECEIPT_NAME).exists()
        )
        self.assertEqual(evidence.verify_scan_bundle(published.parent), self.result)

    def test_incomplete_fixture_snapshot_cannot_claim_passed_start(self) -> None:
        for name in (
            fixture_session.CONTRACT_NAME,
            fixture_session.PROFILE_NAME,
            fixture_session.REQUEST_NAME,
            fixture_session.RECEIPT_NAME,
        ):
            (self.attempt / "fixture" / name).unlink()
        self.result.update(
            status="failed",
            host_gate_status="failed",
            fixture_status="failed",
            primary_error=None,
            cleanup_errors=["fixture startup snapshot incomplete"],
        )
        with self.assertRaises(ValueError):
            self.publish()

    def test_incomplete_fixture_snapshot_rejects_lease_resource_tamper(self) -> None:
        for name in (
            fixture_session.CONTRACT_NAME,
            fixture_session.PROFILE_NAME,
            fixture_session.REQUEST_NAME,
            fixture_session.RECEIPT_NAME,
        ):
            (self.attempt / "fixture" / name).unlink()
        start = self.attempt / "fixture/start.json"
        start_doc = json.loads(start.read_bytes())
        start_doc.update(status="failed", error="fixture admission incomplete")
        start.write_text(json.dumps(start_doc, sort_keys=True), encoding="utf-8")
        lease = self.attempt / "fixture/lease.json"
        lease_doc = json.loads(lease.read_bytes())
        lease_doc["resource_identity"] = "nrf-usb:OTHER"
        lease.write_text(json.dumps(lease_doc, sort_keys=True), encoding="utf-8")
        self.result.update(
            status="failed",
            host_gate_status="failed",
            fixture_status="failed",
            primary_error=None,
            cleanup_errors=["fixture lease identity drift"],
        )
        with self.assertRaises(ValueError):
            self.publish()

    def test_failed_partial_bundle_is_verifiable_without_success_receipts(self) -> None:
        partial = self.root / "partial"
        partial.mkdir()
        result = {
            "schema_version": 1,
            "scope": evidence.SCOPE,
            "run_id": RUN,
            "platform": "android",
            "device": DEVICE,
            "app_id": APP,
            "apk_sha256": "a" * 64,
            "status": "failed",
            "host_gate_status": "failed",
            "rf": "scan-ui-observation",
            "scenario_status": "not_run",
            "session_status": "not_run",
            "phone_status": "not_acquired",
            "fixture_status": "not_acquired",
            "fixture_close": None,
            "primary_error": "pre-lease validation failed",
            "cleanup_errors": [],
            "phone_cleanup_errors": [],
            "cleanup_order": [],
        }
        evidence.publish_scan_bundle(partial, result)
        self.assertEqual(evidence.verify_scan_bundle(partial), result)

    def test_require_flutter_android_apk_enforces_abi_and_native_images(self) -> None:
        deadline = time.monotonic() + 30.0
        good = self.root / "flutter-good.apk"
        with zipfile.ZipFile(good, "w") as zf:
            zf.writestr("AndroidManifest.xml", b"manifest")
            zf.writestr("classes.dex", b"dex")
            for abi in ("arm64-v8a", "x86_64"):
                zf.writestr(f"lib/{abi}/libbleng_ffi.so", b"ffi")
                zf.writestr(f"lib/{abi}/libflutter.so", b"flutter")
        evidence.require_flutter_android_apk(good, deadline)

        stray_abi = self.root / "flutter-stray-abi.apk"
        with zipfile.ZipFile(stray_abi, "w") as zf:
            zf.writestr("AndroidManifest.xml", b"manifest")
            zf.writestr("classes.dex", b"dex")
            zf.writestr("lib/arm64-v8a/libbleng_ffi.so", b"ffi")
            zf.writestr("lib/arm64-v8a/libflutter.so", b"flutter")
            zf.writestr("lib/armeabi-v7a/libjnidispatch.so", b"jna")
        with self.assertRaisesRegex(
            evidence.ScanEvidenceError,
            "missing/empty Flutter BLEngine native image",
        ):
            evidence.require_flutter_android_apk(stray_abi, deadline)

        legacy = self.root / "flutter-legacy.apk"
        with zipfile.ZipFile(legacy, "w") as zf:
            zf.writestr("AndroidManifest.xml", b"manifest")
            zf.writestr("classes.dex", b"dex")
            zf.writestr("lib/arm64-v8a/libbleng_ffi.so", b"ffi")
            zf.writestr("lib/arm64-v8a/libflutter.so", b"flutter")
            zf.writestr("lib/arm64-v8a/libBlengReactNative.so", b"legacy")
        with self.assertRaisesRegex(
            evidence.ScanEvidenceError,
            "unexpected/legacy native image in Flutter APK: libBlengReactNative.so",
        ):
            evidence.require_flutter_android_apk(legacy, deadline)

    def test_opaque_candidate_app_hashes_non_object_json_assets(self) -> None:
        bundle = self.root / "flutter-ios-partial"
        bundle.mkdir()
        font_manifest = (
            bundle
            / "candidate.app/Frameworks/App.framework/flutter_assets/FontManifest.json"
        )
        font_manifest.parent.mkdir(parents=True)
        font_manifest.write_text(
            '[{"family":"MaterialIcons","fonts":[{"asset":"fonts/MaterialIcons-Regular.otf"}]}]',
            encoding="utf-8",
        )
        result = {
            "schema_version": 1,
            "scope": evidence.SCAN_SCENE.scope("ios"),
            "run_id": RUN,
            "platform": "ios",
            "device": DEVICE,
            "app_id": APP,
            "app_tree_sha256": "b" * 64,
            "status": "failed",
            "host_gate_status": "failed",
            "rf": "scan-ui-observation",
            "scenario_status": "not_run",
            "session_status": "not_run",
            "phone_status": "not_acquired",
            "fixture_status": "not_acquired",
            "fixture_close": None,
            "primary_error": "awaiting bluetooth consent",
            "cleanup_errors": [],
            "phone_cleanup_errors": [],
            "cleanup_order": [],
        }
        evidence.publish_scan_bundle(bundle, result)
        self.assertEqual(evidence.verify_scan_bundle(bundle), result)
        manifest = json.loads((bundle / "manifest.json").read_text(encoding="utf-8"))
        self.assertTrue(
            any(
                row["path"].endswith("flutter_assets/FontManifest.json")
                for row in manifest["files"]
            )
        )
        # Non-object JSON outside `candidate.app/` must still be rejected by strict_json.
        bad = self.root / "flutter-ios-bad-doc"
        bad.mkdir()
        (bad / "driver").mkdir()
        (bad / "driver/bad.json").write_text("[1, 2, 3]", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "JSON object required"):
            evidence.publish_scan_bundle(bad, result)


if __name__ == "__main__":
    unittest.main()
