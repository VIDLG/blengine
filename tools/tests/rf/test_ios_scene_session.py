"""Tests for the unified single-protocol mobile RF sealed evidence chain (schema v2)."""

from __future__ import annotations

import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.rf import driver, evidence

APP_SHA = "a" * 64
PROFILE_SHA = "b" * 64
IMAGE_SHA = "c" * 64
SESSION_ID = "12345678-1234-4234-8234-123456789abc"


def _idle(*, image: str = IMAGE_SHA, profile: str = PROFILE_SHA) -> dict:
    return {
        "mode": 0,
        "active_connections": 0,
        "active_fault_rules": 0,
        "resyncs": 0,
        "image_sha256": image,
        "profile_sha256": profile,
    }


def _host_action_wire_event(action: str) -> dict:
    if action == "publish":
        return {"event": "ack", "op": "publish"}
    if action == "drop":
        return {"event": "peer-disconnected"}
    if action == "withdraw":
        return {"event": "advertising-updated"}
    if action == "resume":
        return {"event": "advertising-updated"}
    return {"event": "ack", "op": action}


def _seal_scene(
    root: Path,
    *,
    scene_name: str = "scan",
    run_id: str = "run-1",
    surface: str = "rn",
    platform: str = "ios",
    session_id: str | None = SESSION_ID,
    closing: dict | None = None,
    peer_hold: dict | None = None,
    host_actions: list[dict] | None = None,
) -> tuple[Path, dict]:
    scene = evidence.SCENES[scene_name]
    scene_dir = root / scene_name
    driver_dir = scene_dir / "driver"
    driver_dir.mkdir(parents=True)
    driver_kind = next(iter(evidence.DRIVER_KINDS_BY_TARGET[(surface, platform)]))
    receipt_driver = evidence.RECEIPT_DRIVER_BY_TARGET[(surface, platform)]
    zero_resources = (
        {"callbacks": 0, "connections": 0, "pending_io": 0, "peripherals": 0}
        if surface == "tauri"
        else None
    )
    receipt_doc: dict = {
        "schema_version": 1,
        "driver": receipt_driver,
        "run_id": run_id,
        "scene": scene.name,
        "verdict": "passed",
        "failure": None,
        "steps": [],
        "observations": {},
    }
    if zero_resources is not None:
        receipt_doc["resources"] = zero_resources
    scene_artifact_name = f"scene-{scene.name}.json"
    scene_artifact_path = driver_dir / scene_artifact_name
    scene_doc: dict = {
        "schema_version": 1,
        "run_id": run_id,
        "plan": scene.name,
        "status": "passed",
        "failure": None,
        "receipt": receipt_doc,
    }
    if zero_resources is not None:
        scene_doc["resources"] = zero_resources
    publish_new_json(scene_artifact_path, scene_doc)
    phase_entries = []
    for phase in driver.phases_for(scene):
        slug = phase.name.replace(":", "-")
        phase_file = f"phase-{slug}.json"
        receipt_file = f"receipt-{slug}.json"
        phase_path = driver_dir / phase_file
        receipt_path = driver_dir / receipt_file
        phase_doc: dict = {
            "schema_version": 1,
            "run_id": run_id,
            "plan": scene.name,
            "status": "passed",
            "failure": None,
            "receipt": receipt_doc,
        }
        if zero_resources is not None:
            phase_doc["resources"] = zero_resources
        publish_new_json(phase_path, phase_doc)
        publish_new_json(receipt_path, receipt_doc)
        phase_entries.append(
            {
                "name": phase.name,
                "status": "passed",
                "result": phase_file,
                "result_sha256": sha256_file(phase_path),
                "receipt": receipt_file,
                "receipt_sha256": sha256_file(receipt_path),
            }
        )
    driver_record: dict = {
        "schema_version": 1,
        "run_id": run_id,
        "kind": driver_kind,
        "driver": receipt_driver,
        "session_id": f"{driver_kind}:{run_id}",
        "device_sha256": evidence.device_digest("TEST-PHONE-1"),
        "app_id": "dev.blengine.test",
        "app_tree_sha256" if platform == "ios" else "apk_sha256": APP_SHA,
        "plan": scene.name,
        "scene_artifact": {
            "path": scene_artifact_name,
            "sha256": sha256_file(scene_artifact_path),
        },
        "phases": phase_entries,
        "status": "passed",
    }
    if zero_resources is not None:
        driver_record["resources"] = zero_resources
    if peer_hold is not None:
        hold_doc = dict(peer_hold)
        hold_doc.setdefault("arm_ack", {"event": "ack", "op": "arm-fault"})
        driver_record["peer_hold"] = hold_doc
    driver_path = driver_dir / "record.json"
    publish_new_json(driver_path, driver_record)
    fixture_document: dict = {
        "protocol": "nrfix-gatt-v1",
        "scene": scene.name,
        "run_id": run_id,
        "advertising_event": {"event": "advertising"},
        "closing_inspection": _idle() if closing is None else closing,
    }
    if host_actions is not None:
        fixture_document["host_actions"] = host_actions
    else:
        hold_seq = (
            peer_hold["seq"]
            if isinstance(peer_hold, dict) and isinstance(peer_hold.get("seq"), int)
            else 1
        )
        fixture_document["host_actions"] = [
            (
                {"action": phase.host, "seq": hold_seq}
                if phase.host.startswith("hold-")
                else {
                    "action": phase.host,
                    "event": _host_action_wire_event(phase.host),
                }
            )
            for phase in driver.phases_for(scene)
            if phase.host is not None
        ]
    bundle = evidence.publish_scene_bundle(
        scene_dir,
        scene=scene,
        run_id=run_id,
        surface=surface,
        platform=platform,
        driver_kind=driver_kind,
        app_id="dev.blengine.test",
        app_sha256=APP_SHA,
        device_sha256=evidence.device_digest("TEST-PHONE-1"),
        profile_id="nrf52840-multifunction-v2-a",
        profile_sha256=PROFILE_SHA,
        observations=scene.trace,
        fixture_document=fixture_document,
        driver_record_path=driver_path,
        session_id=session_id,
    )
    return scene_dir, bundle


class MobileEvidenceChainTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()

    def test_scene_bundle_seals_verifies_and_detects_tampering(self) -> None:
        scene_dir, bundle = _seal_scene(self.root, scene_name="scan")
        verified = evidence.verify_scene_bundle(scene_dir)
        self.assertEqual(verified["scene"], "scan")
        self.assertEqual(verified["verdict"], "passed")
        self.assertEqual(
            bundle["device_sha256"], evidence.device_digest("TEST-PHONE-1")
        )
        self.assertNotIn("TEST-PHONE-1", json.dumps(bundle))

        # Tampering with driver record must fail digest check.
        rec = scene_dir / "driver" / "record.json"
        rec.write_text(rec.read_text(encoding="utf-8") + " ", encoding="utf-8")
        with self.assertRaises(ValueError):
            evidence.verify_scene_bundle(scene_dir)

    def test_dirty_fixture_close_is_rejected(self) -> None:
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "clean idle state"):
            _seal_scene(
                self.root,
                scene_name="scan",
                closing={"mode": 1, "active_connections": 0, "active_fault_rules": 0},
            )

    def test_fault_scene_requires_matching_fault_completed_terminal(self) -> None:
        scene_dir, _ = _seal_scene(
            self.root,
            scene_name="write-reject",
            peer_hold={
                "seq": 1,
                "operation": "write",
                "role": "read-write",
                "decision": "reject",
                "held": {"event": "fault-held", "seq": 1},
                "terminal": {
                    "event": "fault-completed",
                    "seq": 1,
                    "outcome": 2,
                    "att_code": 14,
                },
            },
        )
        self.assertEqual(
            evidence.verify_scene_bundle(scene_dir)["scene"], "write-reject"
        )

        bad_root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        bad_dir, _ = _seal_scene(
            bad_root,
            scene_name="write-reject",
            peer_hold={
                "seq": 1,
                "operation": "write",
                "role": "read-write",
                "decision": "reject",
                "held": {"event": "fault-held", "seq": 1},
                "terminal": {
                    "event": "fault-completed",
                    "seq": 1,
                    "outcome": 1,
                    "att_code": 0,
                },
            },
        )
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "outcome mismatch"):
            evidence.verify_scene_bundle(bad_dir)

        wrong_op_root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        wrong_op_dir, _ = _seal_scene(
            wrong_op_root,
            scene_name="ccc-disable-reject",
            peer_hold={
                "seq": 1,
                "operation": "write",
                "role": "read-write",
                "decision": "reject",
                "held": {"event": "fault-held", "seq": 1},
                "terminal": {
                    "event": "fault-completed",
                    "seq": 1,
                    "outcome": 2,
                    "att_code": 14,
                },
            },
        )
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "operation mismatch"):
            evidence.verify_scene_bundle(wrong_op_dir)

        bad_seq_root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        bad_seq_dir, _ = _seal_scene(
            bad_seq_root,
            scene_name="write-reject",
            peer_hold={
                "seq": 1,
                "operation": "write",
                "role": "read-write",
                "decision": "reject",
                "held": {"event": "fault-held", "seq": 1},
                "terminal": {
                    "event": "fault-completed",
                    "seq": 2,
                    "outcome": 2,
                    "att_code": 14,
                },
            },
        )
        with self.assertRaisesRegex(
            evidence.ScanEvidenceError, "mismatched fault-completed"
        ):
            evidence.verify_scene_bundle(bad_seq_dir)

        missing_actions_root = Path(
            self.enterContext(tempfile.TemporaryDirectory())
        ).resolve()
        missing_dir, _ = _seal_scene(
            missing_actions_root,
            scene_name="write-reject",
            peer_hold={
                "seq": 1,
                "operation": "write",
                "role": "read-write",
                "decision": "reject",
                "held": {"event": "fault-held", "seq": 1},
                "terminal": {
                    "event": "fault-completed",
                    "seq": 1,
                    "outcome": 2,
                    "att_code": 14,
                },
            },
        )
        # Strip host_actions from fixture.json and update digest: verifier must still fail closed.
        fx_path = missing_dir / "fixture.json"
        fx_doc = json.loads(fx_path.read_text(encoding="utf-8"))
        del fx_doc["host_actions"]
        fx_path.write_text(json.dumps(fx_doc), encoding="utf-8")
        b_path = missing_dir / "bundle.json"
        b_doc = json.loads(b_path.read_text(encoding="utf-8"))
        b_doc["artifacts"]["fixture"]["sha256"] = sha256_file(fx_path)
        b_path.write_text(json.dumps(b_doc), encoding="utf-8")
        with self.assertRaisesRegex(
            evidence.ScanEvidenceError, "fixture host_actions mismatch"
        ):
            evidence.verify_scene_bundle(missing_dir)

        # Non-fault host-coordinated scenes also enforce exact ordered host_actions.
        non_fault_root = Path(
            self.enterContext(tempfile.TemporaryDirectory())
        ).resolve()
        non_fault_dir, _ = _seal_scene(
            non_fault_root,
            scene_name="notification",
            host_actions=[],
        )
        with self.assertRaisesRegex(
            evidence.ScanEvidenceError, "fixture host_actions mismatch"
        ):
            evidence.verify_scene_bundle(non_fault_dir)

    def test_batched_session_verifies_children_and_rejects_drift_or_duplicates(
        self,
    ) -> None:
        children = []
        for idx, name in enumerate(("scan", "io")):
            scene_dir, bundle = _seal_scene(
                self.root, scene_name=name, run_id=f"run-{idx}"
            )
            children.append(
                {
                    "scene": name,
                    "run_id": bundle["run_id"],
                    "path": scene_dir.name,
                    "bundle_sha256": sha256_file(scene_dir / "bundle.json"),
                    "verdict": "passed",
                }
            )
        evidence.publish_session_bundle(
            self.root,
            session_id=SESSION_ID,
            surface="rn",
            platform="ios",
            app_id="dev.blengine.test",
            app_sha256=APP_SHA,
            device_sha256=evidence.device_digest("TEST-PHONE-1"),
            order=["scan", "io"],
            selection={"only": "scan,io", "scene": None, "tier": None},
            preflight_inspection=_idle(),
            postflight_inspection=_idle(),
            children=children,
            phone_release={
                "scope": evidence.IOS_SESSION_SCOPE,
                "session_id": SESSION_ID,
                "status": "released",
                "cleanup_errors": [],
            },
        )
        verified = evidence.verify_path(self.root)
        self.assertEqual(verified["scope"], evidence.SESSION_SCOPE)
        self.assertEqual(len(verified["children"]), 2)

        # Symlink target to valid session directory must be refused by CLI main().
        symlink_parent = Path(
            self.enterContext(tempfile.TemporaryDirectory())
        ).resolve()
        symlink_dir = symlink_parent / "symlink-session"
        symlink_dir.symlink_to(self.root)
        with (
            patch.object(evidence, "rf_runtime"),
            patch.object(
                evidence,
                "runtime_identity",
                return_value={
                    "version": "0.2.0",
                    "sha256": hashlib.sha256(b"w").hexdigest(),
                },
            ),
        ):
            self.assertNotEqual(evidence.main([str(symlink_dir)]), 0)

        # Forged selection claiming tier=full with only 2 scenes must fail closed.
        session_path = self.root / "session.json"
        forged_sel = json.loads(session_path.read_text(encoding="utf-8"))
        forged_sel["selection"] = {"only": None, "scene": None, "tier": "full"}
        session_path.write_text(json.dumps(forged_sel), encoding="utf-8")
        with self.assertRaisesRegex(
            evidence.ScanEvidenceError, "does not match declared selection"
        ):
            evidence.verify_session_bundle(self.root)

        # Restore selection, then mutate postflight image_sha256 -> must fail closed.
        mutated = json.loads(session_path.read_text(encoding="utf-8"))
        mutated["selection"] = {"only": "scan,io", "scene": None, "tier": None}
        mutated["postflight_inspection"]["image_sha256"] = "f" * 64
        session_path.write_text(json.dumps(mutated), encoding="utf-8")
        with self.assertRaises(ValueError):
            evidence.verify_session_bundle(self.root)

        # CLI main verifies cleanly when runtime identity passes.
        mutated["postflight_inspection"]["image_sha256"] = IMAGE_SHA
        session_path.write_text(json.dumps(mutated), encoding="utf-8")
        with (
            patch.object(evidence, "rf_runtime"),
            patch.object(
                evidence,
                "runtime_identity",
                return_value={
                    "version": "0.2.0",
                    "sha256": hashlib.sha256(b"w").hexdigest(),
                },
            ),
        ):
            self.assertEqual(evidence.main([str(self.root)]), 0)

    def test_rejects_driver_mismatch_missing_digests_child_drift_and_duplicate_keys(
        self,
    ) -> None:
        # 1. Wrong driver kind for surface/platform is rejected.
        bad_driver_root = Path(
            self.enterContext(tempfile.TemporaryDirectory())
        ).resolve()
        scene_dir, _ = _seal_scene(bad_driver_root, scene_name="scan")
        bundle_path = scene_dir / "bundle.json"
        doc = json.loads(bundle_path.read_text(encoding="utf-8"))
        doc["driver_kind"] = evidence.FLUTTER_INPROC_ANDROID_DRIVER_KIND
        bundle_path.write_text(json.dumps(doc), encoding="utf-8")
        with self.assertRaisesRegex(
            evidence.ScanEvidenceError, "does not match surface/platform"
        ):
            evidence.verify_scene_bundle(scene_dir)

        # 2. Duplicate JSON keys and non-finite numbers fail strict decoding.
        dup_root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        dup_dir, _ = _seal_scene(dup_root, scene_name="scan")
        (dup_dir / "bundle.json").write_text(
            '{"verdict":"failed","verdict":"passed"}', encoding="utf-8"
        )
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "duplicate JSON key"):
            evidence.verify_scene_bundle(dup_dir)
        (dup_dir / "bundle.json").write_text('{"n": 1e500}', encoding="utf-8")
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "invalid JSON number"):
            evidence.verify_scene_bundle(dup_dir)

        # 2b. Raw device identifier leak in driver record fails closed.
        leak_root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        leak_dir, _ = _seal_scene(leak_root, scene_name="scan")
        rec_path = leak_dir / "driver" / "record.json"
        rec_doc = json.loads(rec_path.read_text(encoding="utf-8"))
        rec_doc["device"] = "RAW-SERIAL-123"
        rec_path.write_text(json.dumps(rec_doc), encoding="utf-8")
        b_path = leak_dir / "bundle.json"
        b_doc = json.loads(b_path.read_text(encoding="utf-8"))
        b_doc["artifacts"]["driver_record"]["sha256"] = sha256_file(rec_path)
        b_path.write_text(json.dumps(b_doc), encoding="utf-8")
        with self.assertRaisesRegex(
            evidence.ScanEvidenceError, "raw device identifier"
        ):
            evidence.verify_scene_bundle(leak_dir)

        # 3. Missing image_sha256 in closing_inspection fails closed.
        no_img_root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        with self.assertRaisesRegex(ValueError, "image_sha256"):
            _seal_scene(
                no_img_root,
                scene_name="scan",
                closing={
                    "mode": 0,
                    "active_connections": 0,
                    "active_fault_rules": 0,
                    "resyncs": 0,
                    "profile_sha256": PROFILE_SHA,
                },
            )

        # 4. Child closing_inspection firmware drift in session fails closed.
        drift_root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        c_dir, c_bundle = _seal_scene(
            drift_root,
            scene_name="scan",
            closing=_idle(image="e" * 64),
        )
        evidence.publish_session_bundle(
            drift_root,
            session_id=SESSION_ID,
            surface="rn",
            platform="ios",
            app_id="dev.blengine.test",
            app_sha256=APP_SHA,
            device_sha256=evidence.device_digest("TEST-PHONE-1"),
            order=["scan"],
            selection={"only": None, "scene": "scan", "tier": None},
            preflight_inspection=_idle(image=IMAGE_SHA),
            postflight_inspection=_idle(image=IMAGE_SHA),
            children=[
                {
                    "scene": "scan",
                    "run_id": c_bundle["run_id"],
                    "path": c_dir.name,
                    "bundle_sha256": sha256_file(c_dir / "bundle.json"),
                    "verdict": "passed",
                }
            ],
            phone_release={
                "scope": evidence.IOS_SESSION_SCOPE,
                "session_id": SESSION_ID,
                "status": "released",
                "cleanup_errors": [],
            },
        )
        with self.assertRaises(ValueError):
            evidence.verify_session_bundle(drift_root)

        # 5. Non-string / unknown session selection fails closed as ScanEvidenceError.
        for bad_sel in (
            {"only": None, "scene": None, "tier": "bogus-tier"},
            {"only": 123, "scene": None, "tier": None},
            {"only": None, "scene": ["scan"], "tier": None},
        ):
            sel_root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
            s_dir, s_bundle = _seal_scene(sel_root, scene_name="scan")
            evidence.publish_session_bundle(
                sel_root,
                session_id=SESSION_ID,
                surface="rn",
                platform="ios",
                app_id="dev.blengine.test",
                app_sha256=APP_SHA,
                device_sha256=evidence.device_digest("TEST-PHONE-1"),
                order=["scan"],
                selection=bad_sel,
                preflight_inspection=_idle(),
                postflight_inspection=_idle(),
                children=[
                    {
                        "scene": "scan",
                        "run_id": s_bundle["run_id"],
                        "path": s_dir.name,
                        "bundle_sha256": sha256_file(s_dir / "bundle.json"),
                        "verdict": "passed",
                    }
                ],
                phone_release={
                    "scope": evidence.IOS_SESSION_SCOPE,
                    "session_id": SESSION_ID,
                    "status": "released",
                    "cleanup_errors": [],
                },
            )
            with self.assertRaises(evidence.ScanEvidenceError):
                evidence.verify_session_bundle(sel_root)

        # 6. Fault seq accepts int 1 and rejects bool/float (True == 1 / 1.0 == 1) in held/terminal events.
        def _seal_write_reject(held_seq: object, terminal_seq: object) -> Path:
            fault_root = Path(
                self.enterContext(tempfile.TemporaryDirectory())
            ).resolve()
            f_dir, _ = _seal_scene(fault_root, scene_name="write-reject")
            rec_path = f_dir / "driver" / "record.json"
            rec_doc = json.loads(rec_path.read_text(encoding="utf-8"))
            rec_doc["peer_hold"] = {
                "operation": "write",
                "role": "read-write",
                "decision": "reject",
                "seq": 1,
                "arm_ack": {"event": "ack", "op": "arm-fault"},
                "held": {"event": "fault-held", "seq": held_seq},
                "terminal": {
                    "event": "fault-completed",
                    "seq": terminal_seq,
                    "outcome": evidence.FAULT_OUTCOME_CODE["reject"],
                    "att_code": evidence.REJECT_ATT_RESULT,
                },
            }
            rec_path.write_text(json.dumps(rec_doc), encoding="utf-8")
            bundle_path = f_dir / "bundle.json"
            b_doc = json.loads(bundle_path.read_text(encoding="utf-8"))
            b_doc["artifacts"]["driver_record"]["sha256"] = sha256_file(rec_path)
            bundle_path.write_text(json.dumps(b_doc), encoding="utf-8")
            return f_dir

        self.assertEqual(
            evidence.verify_scene_bundle(_seal_write_reject(1, 1))["scene"],
            "write-reject",
        )
        for bad_seq in (True, 1.0):
            with self.assertRaisesRegex(evidence.ScanEvidenceError, "fault-held"):
                evidence.verify_scene_bundle(_seal_write_reject(bad_seq, 1))
            with self.assertRaisesRegex(evidence.ScanEvidenceError, "fault-completed"):
                evidence.verify_scene_bundle(_seal_write_reject(1, bad_seq))

        # 7. phone_release extra key or raw identifier keys fail closed; dangling session.json fails closed.
        leak_root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        l_dir, l_bundle = _seal_scene(leak_root, scene_name="scan")
        evidence.publish_session_bundle(
            leak_root,
            session_id=SESSION_ID,
            surface="rn",
            platform="ios",
            app_id="dev.blengine.test",
            app_sha256=APP_SHA,
            device_sha256=evidence.device_digest("TEST-PHONE-1"),
            order=["scan"],
            selection={"only": None, "scene": "scan", "tier": None},
            preflight_inspection=_idle(),
            postflight_inspection=_idle(),
            children=[
                {
                    "scene": "scan",
                    "run_id": l_bundle["run_id"],
                    "path": l_dir.name,
                    "bundle_sha256": sha256_file(l_dir / "bundle.json"),
                    "verdict": "passed",
                }
            ],
            phone_release={
                "scope": evidence.IOS_SESSION_SCOPE,
                "session_id": SESSION_ID,
                "status": "released",
                "cleanup_errors": [],
            },
        )
        sess_path = leak_root / "session.json"
        sess_doc = json.loads(sess_path.read_text(encoding="utf-8"))
        sess_doc["phone_release"]["extra"] = "unexpected"
        sess_path.write_text(json.dumps(sess_doc), encoding="utf-8")
        with self.assertRaises(evidence.ScanEvidenceError):
            evidence.verify_session_bundle(leak_root)

        sess_doc["phone_release"].pop("extra")
        sess_doc["serial"] = "RAW-JLINK-123"
        sess_path.write_text(json.dumps(sess_doc), encoding="utf-8")
        with self.assertRaises(evidence.ScanEvidenceError):
            evidence.verify_session_bundle(leak_root)

        # Dangling session.json symlink alongside a valid bundle.json must fail closed in verify_path.
        (l_dir / "session.json").symlink_to(l_dir / "does-not-exist.json")
        with self.assertRaises(evidence.ScanEvidenceError):
            evidence.verify_path(l_dir)

    def test_freeze_app_verifies_source_fingerprint_before_copytree(self) -> None:
        import plistlib
        import time

        from tools.rf import ios_runner

        root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        src = root / "Host.app"
        src.mkdir()
        (src / "Info.plist").write_bytes(
            plistlib.dumps(
                {
                    "CFBundleIdentifier": "dev.blengine.test",
                    "CFBundleExecutable": "Host",
                }
            )
        )
        dst = root / "frozen.app"
        with (
            patch.object(ios_runner.shutil, "copytree") as copytree,
            self.assertRaisesRegex(RuntimeError, "reviewed fingerprint"),
        ):
            ios_runner._freeze_app(src, dst, "0" * 64, time.monotonic() + 60)
        copytree.assert_not_called()

        # app_identity refuses symlinked Info.plist via evidence_io.read_small.
        link_app = root / "Link.app"
        link_app.mkdir()
        (link_app / "Info.plist").symlink_to(src / "Info.plist")
        with self.assertRaises(ValueError):
            ios_runner.app_identity(link_app)

    def test_rejects_stripped_receipts_raw_id_in_receipt_and_missing_arm_ack(
        self,
    ) -> None:
        def _rehash_record(scene_dir: Path, mutator) -> None:
            rec_path = scene_dir / "driver" / "record.json"
            rec_doc = json.loads(rec_path.read_text(encoding="utf-8"))
            mutator(rec_doc)
            rec_path.write_text(json.dumps(rec_doc), encoding="utf-8")
            bundle_path = scene_dir / "bundle.json"
            b_doc = json.loads(bundle_path.read_text(encoding="utf-8"))
            b_doc["artifacts"]["driver_record"]["sha256"] = sha256_file(rec_path)
            bundle_path.write_text(json.dumps(b_doc), encoding="utf-8")

        # 1. Stripping scene_artifact fails closed.
        r1 = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        d1, _ = _seal_scene(r1, scene_name="scan")
        _rehash_record(d1, lambda rec: rec.pop("scene_artifact"))
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "scene_artifact"):
            evidence.verify_scene_bundle(d1)

        # 2. Stripping per-phase receipt fails closed.
        r2 = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        d2, _ = _seal_scene(r2, scene_name="scan")
        _rehash_record(
            d2,
            lambda rec: (
                rec["phases"][0].pop("receipt"),
                rec["phases"][0].pop("receipt_sha256"),
            ),
        )
        with self.assertRaisesRegex(
            evidence.ScanEvidenceError, "missing pinned receipt artifact"
        ):
            evidence.verify_scene_bundle(d2)

        # 3. Raw identifier leaked inside pinned phase receipt fails closed.
        r3 = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        d3, _ = _seal_scene(r3, scene_name="scan")
        receipt_path = d3 / "driver" / "receipt-scan.json"
        r_doc = json.loads(receipt_path.read_text(encoding="utf-8"))
        r_doc["udid"] = "RAW-UDID-LEAK"
        receipt_path.write_text(json.dumps(r_doc), encoding="utf-8")
        _rehash_record(
            d3,
            lambda rec: rec["phases"][0].update(
                receipt_sha256=sha256_file(receipt_path)
            ),
        )
        with self.assertRaisesRegex(
            evidence.ScanEvidenceError, "raw device identifier"
        ):
            evidence.verify_scene_bundle(d3)

        # 4. Missing peer_hold.arm_ack fails closed on fault scenes.
        r4 = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        d4, _ = _seal_scene(
            r4,
            scene_name="write-reject",
            peer_hold={
                "seq": 1,
                "operation": "write",
                "role": "read-write",
                "decision": "reject",
                "held": {"event": "fault-held", "seq": 1},
                "terminal": {
                    "event": "fault-completed",
                    "seq": 1,
                    "outcome": 2,
                    "att_code": 14,
                },
            },
        )
        _rehash_record(d4, lambda rec: rec["peer_hold"].pop("arm_ack"))
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "arm_ack"):
            evidence.verify_scene_bundle(d4)

        # 5. host_actions without wire event proof fails closed.
        r5 = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        d5, _ = _seal_scene(
            r5,
            scene_name="notification",
            host_actions=[{"action": "publish"}],
        )
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "wire event proof"):
            evidence.verify_scene_bundle(d5)

        # 6. Child bundle.json omitting session_id fails closed as ScanEvidenceError (not KeyError).
        r6 = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        d6, b6 = _seal_scene(r6, scene_name="scan", session_id=None)
        b6_path = d6 / "bundle.json"
        b6_doc = json.loads(b6_path.read_text(encoding="utf-8"))
        b6_doc.pop("session_id")
        b6_path.write_text(json.dumps(b6_doc), encoding="utf-8")
        evidence.publish_session_bundle(
            r6,
            session_id=SESSION_ID,
            surface="rn",
            platform="ios",
            app_id="dev.blengine.test",
            app_sha256=APP_SHA,
            device_sha256=evidence.device_digest("TEST-PHONE-1"),
            order=["scan"],
            selection={"only": None, "scene": "scan", "tier": None},
            preflight_inspection=_idle(),
            postflight_inspection=_idle(),
            children=[
                {
                    "scene": "scan",
                    "run_id": b6["run_id"],
                    "path": d6.name,
                    "bundle_sha256": sha256_file(b6_path),
                    "verdict": "passed",
                }
            ],
            phone_release={
                "scope": evidence.IOS_SESSION_SCOPE,
                "session_id": SESSION_ID,
                "status": "released",
                "cleanup_errors": [],
            },
        )
        with self.assertRaisesRegex(
            evidence.ScanEvidenceError, "child session_id mismatch"
        ):
            evidence.verify_session_bundle(r6)

    def test_rejects_leaked_tauri_receipt_resources_wrong_driver_duplicate_phases_error_events_and_hardlinks(
        self,
    ) -> None:
        import os

        def _resign(scene_dir: Path, mutator) -> None:
            rec_path = scene_dir / "driver" / "record.json"
            rec = json.loads(rec_path.read_text(encoding="utf-8"))
            mutator(scene_dir, rec)
            rec_path.write_text(json.dumps(rec, sort_keys=True), encoding="utf-8")
            b_path = scene_dir / "bundle.json"
            bundle = json.loads(b_path.read_text(encoding="utf-8"))
            bundle["artifacts"]["driver_record"]["sha256"] = sha256_file(rec_path)
            b_path.write_text(json.dumps(bundle, sort_keys=True), encoding="utf-8")

        # 1. Nonzero shutdown resources in Tauri raw receipt fails even when record.json zeros them.
        r1 = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        d1, _ = _seal_scene(r1, scene_name="scan", surface="tauri", platform="ios")
        evidence.verify_scene_bundle(d1)

        def _leak_scene_receipt(scene_dir: Path, rec: dict) -> None:
            art = scene_dir / "driver" / rec["scene_artifact"]["path"]
            doc = json.loads(art.read_text(encoding="utf-8"))
            doc["receipt"]["resources"]["connections"] = 1
            art.write_text(json.dumps(doc, sort_keys=True), encoding="utf-8")
            rec["scene_artifact"]["sha256"] = sha256_file(art)

        _resign(d1, _leak_scene_receipt)
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "shutdown resources"):
            evidence.verify_scene_bundle(d1)

        # 2. Wrong receipt driver fails closed.
        r2 = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        d2, _ = _seal_scene(r2, scene_name="scan", surface="rn", platform="ios")

        def _wrong_driver(scene_dir: Path, rec: dict) -> None:
            p = scene_dir / "driver" / rec["phases"][0]["receipt"]
            doc = json.loads(p.read_text(encoding="utf-8"))
            doc["driver"] = "flutter-android-scene-driver"
            p.write_text(json.dumps(doc, sort_keys=True), encoding="utf-8")
            rec["phases"][0]["receipt_sha256"] = sha256_file(p)

        _resign(d2, _wrong_driver)
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "driver mismatch"):
            evidence.verify_scene_bundle(d2)

        # 3. Duplicate phase result pointers across phases fail closed.
        r3 = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        d3, _ = _seal_scene(r3, scene_name="notification", surface="rn", platform="ios")

        def _dup_phase(scene_dir: Path, rec: dict) -> None:
            rec["phases"][1]["result"] = rec["phases"][0]["result"]
            rec["phases"][1]["result_sha256"] = rec["phases"][0]["result_sha256"]

        _resign(d3, _dup_phase)
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "duplicates result"):
            evidence.verify_scene_bundle(d3)

        # 4. Error wire event in host_actions fails closed.
        r4 = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        d4, _ = _seal_scene(
            r4,
            scene_name="notification",
            host_actions=[
                {"action": "publish", "event": {"event": "error", "message": "boom"}}
            ],
        )
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "wire event proof"):
            evidence.verify_scene_bundle(d4)

        # 5. Hardlinked bundle.json fails closed (st_nlink > 1).
        r5 = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        d5, _ = _seal_scene(r5, scene_name="scan")
        external = r5 / "hardlink-copy.json"
        os.link(d5 / "bundle.json", external)
        try:
            with self.assertRaisesRegex(Exception, "hardlinked"):
                evidence.verify_scene_bundle(d5)
        finally:
            external.unlink(missing_ok=True)

        # 6. Boolean/float values in resume state wire event fail closed (True != 1, False != 0).
        r6 = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        recovery_actions = [
            {
                "action": phase.host,
                "event": (
                    {
                        "event": "state",
                        "mode": True,
                        "active_connections": False,
                    }
                    if phase.host == "resume"
                    else _host_action_wire_event(phase.host)
                ),
            }
            for phase in driver.phases_for(evidence.SCENES["recovery"])
            if phase.host is not None
        ]
        d6, _ = _seal_scene(
            r6,
            scene_name="recovery",
            host_actions=recovery_actions,
        )
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "resume"):
            evidence.verify_scene_bundle(d6)

        # 7. Phase result aliasing scene_artifact or carrying leaked Tauri resources fails closed.
        r7 = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        d7, _ = _seal_scene(r7, scene_name="scan", surface="tauri", platform="ios")

        def _alias_scene_art(scene_dir: Path, rec: dict) -> None:
            rec["phases"][0]["result"] = rec["scene_artifact"]["path"]
            rec["phases"][0]["result_sha256"] = rec["scene_artifact"]["sha256"]

        _resign(d7, _alias_scene_art)
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "duplicates result"):
            evidence.verify_scene_bundle(d7)

        r8 = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        d8, _ = _seal_scene(r8, scene_name="scan", surface="tauri", platform="ios")

        def _leak_phase_doc(scene_dir: Path, rec: dict) -> None:
            p = scene_dir / "driver" / rec["phases"][0]["result"]
            doc = json.loads(p.read_text(encoding="utf-8"))
            doc["resources"]["callbacks"] = 2
            p.write_text(json.dumps(doc, sort_keys=True), encoding="utf-8")
            rec["phases"][0]["result_sha256"] = sha256_file(p)

        _resign(d8, _leak_phase_doc)
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "shutdown resources"):
            evidence.verify_scene_bundle(d8)

        # 8. recovery_json refuses non-finite overflow floats (1e999).
        from tools.io import evidence_io

        with self.assertRaisesRegex(evidence_io.EvidenceError, "non-finite"):
            evidence_io.recovery_json('{"acquired_monotonic": 1e999}')


if __name__ == "__main__":
    unittest.main()
