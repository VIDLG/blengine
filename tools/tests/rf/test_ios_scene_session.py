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
from unittest.mock import patch

from tools.platform.ios.radio_lease import SCAN_OBSERVATION_SCOPE
from tools.rf import evidence
from tools.tests.support.ios_session_evidence import (
    SESSION_ID,
    write_ios_release,
    write_json,
)

RUN_ID = "12345678-1234-4234-8234-123456789abc"
DEVICE = "00008110-001234567890ABCD"
APP_ID = "FWVYQ287W5.bleng-rn-host"


class IosSessionEvidenceTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.session = self.root / "session" / SESSION_ID
        app = self.session / "candidate.app"
        app.mkdir(parents=True)
        (app / "Info.plist").write_bytes(b"<plist/>")
        (app / "BlengHost").write_bytes(b"executable")
        self.sha = write_ios_release(self.session, DEVICE, APP_ID)["app_tree_sha256"]
        self.scene = self.root / "scan" / RUN_ID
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

    def test_result_alone_cannot_prove_a_released_sessions_scene(self) -> None:
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "manifest.json"):
            evidence.verify_ios_session(self.session, [self.scene])

    def test_session_replays_every_child_with_the_same_absolute_deadline(self) -> None:
        second = self.root / "second"
        second.mkdir()
        deadline = evidence.time.monotonic() + 10
        with (
            patch.object(
                evidence,
                "_verify",
                side_effect=[self.scene_result(), TimeoutError("expired")],
            ) as replay,
            self.assertRaisesRegex(TimeoutError, "expired"),
        ):
            evidence.verify_ios_session(
                self.session, [self.scene, second], deadline=deadline
            )
        self.assertEqual(
            [(call.args, call.kwargs) for call in replay.call_args_list],
            [
                ((path, deadline), {"session_root": self.session})
                for path in (self.scene, second)
            ],
        )

    def test_a_session_without_passes_can_still_prove_release(self) -> None:
        document = evidence.verify_ios_session(self.session, [], require_bound=False)
        self.assertEqual(document["session_id"], SESSION_ID)

    def test_a_released_session_must_name_its_covering_scene(self) -> None:
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "name them"):
            evidence.verify_ios_session(self.session, [], deadline=evidence._deadline())

    def test_a_session_without_bound_identity_cannot_claim_a_pass(self) -> None:
        final = self.session / "candidate/finalization/result.json"
        value = json.loads(final.read_text())
        value["identity"] = None
        write_json(final, value)
        for require_bound in (True, False):
            with (
                self.subTest(require_bound=require_bound),
                self.assertRaisesRegex(
                    evidence.ScanEvidenceError, "bound App identity"
                ),
            ):
                evidence.verify_ios_session(
                    self.session, [self.scene], require_bound=require_bound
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
        with (
            patch.object(
                evidence, "_verify", return_value=self.scene_result(session_id=RUN_ID)
            ),
            self.assertRaisesRegex(evidence.ScanEvidenceError, "did not run"),
        ):
            evidence.verify_ios_session(self.session, [self.scene])


if __name__ == "__main__":
    unittest.main()
