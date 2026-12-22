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
from tools.rf import evidence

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
) -> tuple[Path, dict]:
    scene = evidence.SCENES[scene_name]
    scene_dir = root / scene_name
    driver_dir = scene_dir / "driver"
    driver_dir.mkdir(parents=True)
    driver_record = {
        "schema_version": 1,
        "run_id": run_id,
        "kind": evidence.RN_INPROC_IOS_DRIVER_KIND,
        "app_id": "dev.blengine.test",
        "plan": scene.name,
        "status": "passed",
    }
    if peer_hold is not None:
        driver_record["peer_hold"] = peer_hold
    driver_path = driver_dir / "record.json"
    publish_new_json(driver_path, driver_record)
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
        fixture_document={
            "protocol": "nrfix-gatt-v1",
            "scene": scene.name,
            "run_id": run_id,
            "closing_inspection": _idle() if closing is None else closing,
        },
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
                "operation": "write",
                "decision": "reject",
                "terminal": {
                    "event": "fault-completed",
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
                "operation": "write",
                "decision": "reject",
                "terminal": {"event": "fault-completed", "outcome": 1, "att_code": 0},
            },
        )
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "outcome mismatch"):
            evidence.verify_scene_bundle(bad_dir)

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
            selection={"tier": "quick"},
            preflight_inspection=_idle(),
            postflight_inspection=_idle(),
            children=children,
            phone_release={"status": "released", "cleanup_errors": []},
        )
        verified = evidence.verify_path(self.root)
        self.assertEqual(verified["scope"], evidence.SESSION_SCOPE)
        self.assertEqual(len(verified["children"]), 2)

        # Mutating postflight image_sha256 must fail closed.
        session_path = self.root / "session.json"
        mutated = json.loads(session_path.read_text(encoding="utf-8"))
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


if __name__ == "__main__":
    unittest.main()
