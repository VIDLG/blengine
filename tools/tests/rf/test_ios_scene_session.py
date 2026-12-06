"""Hardware-free tests for the batched iOS session's evidence gates.

A scene bundle inside a sequence proves that it *borrowed* one App install/launch/boot and
one phone lease; the session's own receipt is the only document that can prove the release
happened exactly once. These tests pin both sides without a phone.
"""

from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from tools.platform.ios.app_artifact import fingerprint
from tools.platform.ios.radio_lease import SCAN_OBSERVATION_SCOPE
from tools.rf import evidence

SESSION_ID = "11111111-2222-4333-8444-555555555555"
RUN_ID = "12345678-1234-4234-8234-123456789abc"
DEVICE = "00008110-001234567890ABCD"
APP_ID = "FWVYQ287W5.bleng-rn-host"


def write_json(path: Path, value: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value), encoding="utf-8")


class IosSessionEvidenceTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.session = self.root / "session" / SESSION_ID
        self.session.mkdir(parents=True)
        app = self.session / "candidate.app"
        app.mkdir()
        (app / "Info.plist").write_bytes(b"<plist/>")
        (app / "BleHubBlengHost").write_bytes(b"executable")
        self.sha = fingerprint(app)
        self.scene = self.root / "scan" / RUN_ID
        self.scene.mkdir(parents=True)
        write_json(
            self.session / "phone.json",
            {
                "platform": "ios",
                "run_id": SESSION_ID,
                "device": DEVICE,
                "scope": SCAN_OBSERVATION_SCOPE,
                "status": "released",
                "primary_error": None,
                "cleanup_errors": [],
            },
        )
        write_json(
            self.session / "session.json",
            {
                "schema_version": 1,
                "scope": evidence.IOS_SESSION_SCOPE,
                "session_id": SESSION_ID,
                "device": DEVICE,
                "app_id": APP_ID,
                "app_tree_sha256": self.sha,
                "status": "released",
                "cleanup_errors": [],
                "phone": {
                    "path": str(self.session / "phone.json"),
                    "status": "released",
                },
            },
        )
        write_json(
            self.session / "candidate/finalization/result.json",
            {
                "scope": "formal-ios-candidate-finalization",
                "run_id": SESSION_ID,
                "action": "terminate",
                "released_retained_app": True,
                "identity": {
                    "device": DEVICE,
                    "run_id": SESSION_ID,
                    "bundle_id": APP_ID,
                    "pid": 4321,
                },
                "status": "passed",
                "error": None,
            },
        )
        write_json(self.scene / "result.json", self.scene_result())

    def scene_result(self, **changes: object) -> dict:
        value = {
            "platform": "ios",
            "run_id": RUN_ID,
            "session_id": SESSION_ID,
            "device": DEVICE,
            "app_id": APP_ID,
            "app_tree_sha256": self.sha,
            "status": "passed",
            "phone_status": "borrowed",
        }
        value.update(changes)
        return value

    # ----------------------------------------------------------- result shape

    def result(self, **changes: object) -> dict:
        value = {
            "schema_version": 1,
            "scope": evidence.SCAN_SCENE.scope("ios"),
            "run_id": RUN_ID,
            "session_id": None,
            "platform": "ios",
            "device": DEVICE,
            "app_id": APP_ID,
            "app_tree_sha256": self.sha,
            "status": "passed",
            "host_gate_status": "pending",
            "rf": evidence.SCAN_SCENE.rf,
            "scenario_status": "passed",
            "session_status": "passed",
            "phone_status": "passed",
            "fixture_status": "passed",
            "fixture_close": None,
            "primary_error": None,
            "cleanup_errors": [],
            "phone_cleanup_errors": [],
            "cleanup_order": [],
        }
        value.update(changes)
        return value

    def test_a_scene_may_name_its_session_and_borrow_the_lease(self) -> None:
        evidence._result(self.result(session_id=SESSION_ID, phone_status="borrowed"))

    def test_a_borrowed_lease_without_a_session_is_rejected(self) -> None:
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "requires its session"):
            evidence._result(self.result(phone_status="borrowed"))

    def test_a_session_id_must_be_canonical(self) -> None:
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "session UUID"):
            evidence._result(self.result(session_id="session-1"))

    def test_android_may_also_name_a_batched_session(self) -> None:
        android = self.result(session_id=SESSION_ID)
        del android["app_tree_sha256"]
        android.update(
            platform="android",
            scope="formal-android-managed-scan",
            app_id="dev.blengine.workbench",
            apk_sha256="a" * 64,
        )
        evidence._result(android)

    # -------------------------------------------------- borrowed session proof

    def test_a_session_scene_needs_the_sessions_evidence(self) -> None:
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "session evidence"):
            evidence._ios_session_evidence(
                self.result(session_id=SESSION_ID), None, evidence._deadline()
            )

    def test_the_session_directory_must_be_this_scenes_session(self) -> None:
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "not this scene"):
            evidence._ios_session_evidence(
                self.result(session_id=RUN_ID), self.session, evidence._deadline()
            )

    def test_a_session_scene_resolves_its_session_documents(self) -> None:
        root, files, docs = evidence._ios_session_evidence(
            self.result(session_id=SESSION_ID), self.session, evidence._deadline()
        )
        self.assertEqual(root, self.session.absolute())
        self.assertIn("session.json", {row["path"] for row in files})
        self.assertEqual(docs["phone.json"]["run_id"], SESSION_ID)

    # ------------------------------------------------------- borrowed lease

    def session_evidence(self) -> tuple:
        return evidence._ios_session_evidence(
            self.result(session_id=SESSION_ID), self.session, evidence._deadline()
        )

    def borrowed_result(self) -> dict:
        return self.result(
            session_id=SESSION_ID,
            phone_status="borrowed",
            cleanup_order=["scan.run-prepared"],
        )

    def test_a_borrowed_scene_must_have_recorded_the_held_lease(self) -> None:
        docs = {
            "scan/result.json": {
                "phone_journal": {
                    "path": str(self.session / "phone.json"),
                    "status": "held",
                },
                "cleanup_order": ["phone.borrowed"],
            }
        }
        evidence._phone_facts(
            self.scene, docs, [], self.borrowed_result(), self.session_evidence()
        )

    def test_a_borrowed_scene_must_not_claim_it_released_the_lease(self) -> None:
        docs = {
            "scan/result.json": {
                "phone_journal": {
                    "path": str(self.session / "phone.json"),
                    "status": "released",
                },
                "cleanup_order": ["phone.finish"],
            }
        }
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "did not borrow"):
            evidence._phone_facts(
                self.scene, docs, [], self.borrowed_result(), self.session_evidence()
            )

    def test_a_session_scene_cannot_carry_its_own_candidate(self) -> None:
        (self.scene / "candidate.app").mkdir()
        write_json(self.scene / "result.json", self.scene_result())
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "own candidate"):
            evidence._ios_candidate_facts(
                self.scene,
                {},
                self.scene_result(),
                evidence._deadline(),
                self.session_evidence(),
            )

    # ------------------------------------------------------- session release

    def test_the_session_release_is_proven_once(self) -> None:
        document = evidence.verify_ios_session(
            self.session, [self.scene], deadline=evidence._deadline()
        )
        self.assertEqual(document["session_id"], SESSION_ID)

    def test_a_released_session_must_name_its_covering_scene(self) -> None:
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "name them"):
            evidence.verify_ios_session(self.session, [], deadline=evidence._deadline())

    def test_a_session_without_bound_identity_cannot_claim_a_pass(self) -> None:
        final = self.session / "candidate/finalization/result.json"
        value = json.loads(final.read_text())
        value["identity"] = None
        write_json(final, value)
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "bound App identity"):
            evidence.verify_ios_session(
                self.session, [self.scene], deadline=evidence._deadline()
            )

    def test_a_held_lease_is_not_a_release(self) -> None:
        write_json(
            self.session / "phone.json",
            {
                "platform": "ios",
                "run_id": SESSION_ID,
                "device": DEVICE,
                "scope": SCAN_OBSERVATION_SCOPE,
                "status": "held",
                "primary_error": None,
                "cleanup_errors": [],
            },
        )
        document = json.loads((self.session / "session.json").read_text())
        document["phone"]["status"] = "held"
        write_json(self.session / "session.json", document)
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "not released"):
            evidence.verify_ios_session(
                self.session, [self.scene], deadline=evidence._deadline()
            )

    def test_a_scene_from_another_session_is_rejected(self) -> None:
        write_json(self.scene / "result.json", self.scene_result(session_id=RUN_ID))
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "did not run"):
            evidence.verify_ios_session(
                self.session, [self.scene], deadline=evidence._deadline()
            )


if __name__ == "__main__":
    unittest.main()
