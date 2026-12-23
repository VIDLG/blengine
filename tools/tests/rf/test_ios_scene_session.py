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
    driver_record = {
        "schema_version": 1,
        "run_id": run_id,
        "kind": evidence.RN_INPROC_IOS_DRIVER_KIND,
        "device_sha256": evidence.device_digest("TEST-PHONE-1"),
        "app_id": "dev.blengine.test",
        "app_tree_sha256" if platform == "ios" else "apk_sha256": APP_SHA,
        "plan": scene.name,
        "phases": [
            {"name": phase.name, "status": "passed"}
            for phase in driver.phases_for(scene)
        ],
        "status": "passed",
    }
    if peer_hold is not None:
        driver_record["peer_hold"] = peer_hold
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
        fixture_document["host_actions"] = [
            {"action": phase.host}
            for phase in driver.phases_for(scene)
            if phase.host is not None
        ]
    bundle = evidence.publish_scene_bundle(
        scene_dir,
        scene=scene,
        run_id=run_id,
        surface=surface,
        platform=platform,
        driver_kind=evidence.RN_INPROC_IOS_DRIVER_KIND,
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


if __name__ == "__main__":
    unittest.main()
