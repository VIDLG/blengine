"""Offline iOS managed-scene input, freeze and evidence-fact regressions."""

from __future__ import annotations

import os
import plistlib
import tempfile
import time
import unittest
import uuid
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, Mock, patch

from nrfix.fixture.direct import AdvertisingCloseReceipt
from nrfix.profile import multifunction_profile

from tools.platform.ios.app_artifact import fingerprint
from tools.platform.ios.radio_lease import SCAN_OBSERVATION_SCOPE
from tools.rf import evidence
from tools.rf import ios_runner as producer


class IosScanInputTests(unittest.TestCase):
    device = "00008110-001234567890ABCD"
    bundle = "FWVYQ287W5.bleng-rn-host"
    executable = "BlengHost"
    team = "FWVYQ287W5"
    identity = "Apple Development: ZiJian LIU (6J7DUSCP6X)"

    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.app = self.root / "BlengHost.app"
        self.app.mkdir()
        (self.app / "Info.plist").write_bytes(
            plistlib.dumps(
                {
                    "CFBundleIdentifier": self.bundle,
                    "CFBundleExecutable": self.executable,
                }
            )
        )
        (self.app / self.executable).write_bytes(b"synthetic executable")
        self.output = self.root / "output"
        self.sha = fingerprint(self.app)

    def values(self, **changes: object) -> dict:
        values = {
            "device": self.device,
            "app": self.app,
            "app_tree_sha256": self.sha,
            "app_id": self.bundle,
            "executable": self.executable,
            "team": self.team,
            "identity": self.identity,
            "output_root": self.output,
            "cwd": self.root,
            "deadline": time.monotonic() + 60,
        }
        values.update(changes)
        return values

    def test_accepts_one_physical_device_and_frozen_app(self) -> None:
        producer.validate_ios_inputs(**self.values())

    def test_rejects_ambiguous_or_unreviewed_inputs(self) -> None:
        cases = (
            ({"device": "mock-device"}, "physical"),
            ({"device": "00008110-001234567890ABCD "}, "physical"),
            ({"app": self.root / "BlengHost"}, "frozen device .app"),
            ({"app": self.root / "missing.app"}, "frozen device .app"),
            ({"app_tree_sha256": "A" * 64}, "App tree SHA256"),
            ({"app_id": "no-dot"}, "bundle identifier"),
            ({"executable": "../host"}, "executable"),
            ({"team": "fwvyq287w5"}, "signing team"),
            ({"identity": "Apple Development"}, "Apple Development identity"),
            ({"cwd": Path("relative")}, "absolute"),
        )
        for changes, message in cases:
            with (
                self.subTest(changes=changes),
                self.assertRaisesRegex(ValueError, message),
            ):
                producer.validate_ios_inputs(**self.values(**changes))
        with (
            self.subTest(changes={"deadline": "past"}),
            self.assertRaisesRegex(TimeoutError, "deadline exceeded"),
        ):
            producer.validate_ios_inputs(**self.values(deadline=time.monotonic() - 1))

    def test_authorization_is_explicit_and_bounded(self) -> None:
        base = {
            "device": self.device,
            "app": self.app,
            "app_tree_sha256": self.sha,
            "app_id": self.bundle,
            "executable": self.executable,
            "team": self.team,
            "identity": self.identity,
            "fixture_contract": self.root / "contract.json",
            "fixture_profile": self.root / "profile.json",
            "fixture_port": "test-port",
            "fixture_resource_identity": "jlink:123456",
            "output_root": self.output,
            "timeout": 600,
            "cleanup_seconds": 30,
            "authorize_install": True,
            "authorize_fixture_start": True,
            "release_retained_app": False,
            "cwd": self.root,
        }
        for name in ("authorize_install", "authorize_fixture_start"):
            with (
                self.subTest(name=name),
                self.assertRaisesRegex(ValueError, "authorization required"),
            ):
                producer.run_ios_scene(**{**base, name: False})
        for name, value, message in (
            ("timeout", producer.MAX_TOTAL_SECONDS + 1, "at most"),
            ("timeout", float("nan"), "at most"),
            ("cleanup_seconds", producer.MAX_CLEANUP_SECONDS + 1, "at most"),
        ):
            with (
                self.subTest(name=name, value=value),
                self.assertRaisesRegex(ValueError, message),
            ):
                producer.run_ios_scene(**{**base, name: value})

    def borrowed(self):
        session_id = str(uuid.uuid4())
        root = self.output / "session" / session_id
        root.mkdir(parents=True)
        frozen = root / "candidate.app"
        producer._freeze_app(self.app, frozen, self.sha, time.monotonic() + 60)
        candidate = Mock()
        candidate.require_scan_handoff.return_value = {
            "platform": "ios",
            "sha256": self.sha,
            "evidence_directory": str(root / "candidate"),
        }
        return producer.IosSceneSession(
            session_id=session_id,
            app_id=self.bundle,
            app_tree_sha256=self.sha,
            frozen=frozen,
            phone=Mock(device=self.device, run_id=session_id),
            display={},
            candidate=candidate,
            attempt=root,
            deadline=time.monotonic() + 45,
        )

    def run_borrowed(self, session, fixture, *, verify=None):
        identity = "jlink:123456"
        lease = MagicMock()
        lease.__enter__.return_value.identity = identity
        run_id = str(uuid.uuid4())
        fixture.stop_advertising_and_close.return_value = AdvertisingCloseReceipt(
            run_id, identity, "ab" * 16, 1 << 10, 0
        )
        if fixture.start.side_effect is None:
            fixture.start.side_effect = lambda **kwargs: kwargs["before_mutations"]()
        inputs = self.values()
        inputs.pop("deadline")

        def prepare(contract, profile, root, **kwargs):
            root.mkdir()
            return SimpleNamespace(
                root=root,
                session_id=kwargs["session_id"],
                port="test-port",
                profile_path=profile,
                profile_plan=multifunction_profile("a"),
                resource_identity=identity,
            )

        with (
            patch.object(producer, "preflight_fixture", return_value="180d"),
            patch.object(producer, "port_lease", return_value=lease),
            patch.object(
                producer.fixture_session, "prepare_session", side_effect=prepare
            ),
            patch.object(
                producer.fixture_session, "verify_receipt", side_effect=verify
            ),
            patch.object(producer, "DirectFixture", return_value=fixture),
            patch.object(
                producer,
                "derive_scene_targets",
                side_effect=RuntimeError("targets changed"),
            ),
            patch.object(producer, "publish_scan_bundle") as publish,
        ):
            producer.run_ios_scene(
                **inputs,
                fixture_contract=self.root / "contract.json",
                fixture_profile=self.root / "profile.json",
                fixture_port="test-port",
                fixture_resource_identity=identity,
                timeout=60,
                cleanup_seconds=20,
                authorize_install=True,
                authorize_fixture_start=True,
                session=session,
                run_id=run_id,
            )
        session.phone.finish_observation.assert_not_called()
        session.candidate.finalize.assert_not_called()
        return publish.call_args.args[1], lease

    def test_invalid_borrow_never_leases_the_dk(self):
        for fault in (
            "lost",
            "device",
            "run",
            "app",
            "digest",
            "owner",
            "expired",
            "nan",
        ):
            with self.subTest(fault=fault):
                session = self.borrowed()
                if fault == "lost":
                    session.phone.require_owner.side_effect = RuntimeError("lease lost")
                elif fault == "device":
                    session.phone.device = "00008110-001234567890ABCE"
                elif fault == "run":
                    session.phone.run_id = str(uuid.uuid4())
                elif fault == "app":
                    session.app_id = "other.app"
                elif fault == "digest":
                    session.app_tree_sha256 = "0" * 64
                elif fault == "owner":
                    session.candidate.require_scan_handoff.return_value["sha256"] = (
                        "0" * 64
                    )
                else:
                    session.deadline = (
                        time.monotonic() - 1 if fault == "expired" else float("nan")
                    )
                fixture = Mock()
                result, lease = self.run_borrowed(session, fixture)
                self.assertEqual(result["status"], "failed")
                lease.__enter__.assert_not_called()
                fixture.start.assert_not_called()

    def test_phone_loss_at_attestation_blocks_fixture_mutations(self):
        session = self.borrowed()
        fixture = Mock()

        def start(*, deadline, before_mutations):
            session.phone.require_owner.side_effect = RuntimeError("phone lost")
            before_mutations()
            self.fail("fixture mutated after phone loss")

        fixture.start.side_effect = start
        result, lease = self.run_borrowed(session, fixture)
        self.assertIn("phone lost", result["primary_error"])
        fixture.close_resources.assert_called_once_with()
        fixture.stop_advertising_and_close.assert_not_called()
        lease.__exit__.assert_called_once()

    def test_session_expiry_during_attestation_blocks_fixture_mutations(self):
        session = self.borrowed()
        fixture = Mock()
        with patch.object(
            time, "monotonic", return_value=session.deadline - 1
        ) as clock:

            def start(*, deadline, before_mutations):
                clock.return_value = session.deadline
                before_mutations()
                self.fail("fixture mutated after session expiry")

            fixture.start.side_effect = start
            result, lease = self.run_borrowed(session, fixture)
        self.assertIn("deadline exceeded", result["primary_error"])
        fixture.close_resources.assert_called_once_with()
        fixture.stop_advertising_and_close.assert_not_called()
        lease.__exit__.assert_called_once()

    def test_post_start_session_expiry_spends_only_fresh_cleanup_budget(self):
        session = self.borrowed()
        fixture = Mock()
        with patch.object(
            time, "monotonic", return_value=session.deadline - 1
        ) as clock:

            def expire(*args, **kwargs):
                clock.return_value = session.deadline

            result, lease = self.run_borrowed(session, fixture, verify=expire)
        self.assertEqual(fixture.start.call_args.kwargs["deadline"], session.deadline)
        self.assertIn("deadline exceeded", result["primary_error"])
        self.assertEqual(result["fixture_status"], "failed")
        self.assertEqual(result["cleanup_errors"], [])
        self.assertTrue(result["fixture_close"]["resources_closed"])
        fixture.settle_no_peer.assert_called_once_with(deadline=session.deadline + 20)
        fixture.stop_advertising_and_close.assert_called_once_with(
            deadline=session.deadline + 20
        )
        lease.__exit__.assert_called_once()

    def test_unadmitted_settlement_and_release_failures_are_both_recorded(self) -> None:
        session = self.borrowed()
        fixture = Mock()
        fixture.settle_no_peer.side_effect = TimeoutError("settle expired")
        fixture.close_resources.side_effect = OSError("local release failed")
        result, lease = self.run_borrowed(session, fixture)
        self.assertIn("targets changed", result["primary_error"])
        self.assertIn("settle expired", result["cleanup_errors"][0])
        self.assertIn("local release failed", result["cleanup_errors"][1])
        fixture.stop_advertising_and_close.assert_not_called()
        fixture.close_resources.assert_called_once_with()
        lease.__exit__.assert_called_once()
        self.assertIsNone(result["fixture_close"])
        session.candidate.finalize.assert_not_called()

    def test_freeze_copies_the_exact_reviewed_tree(self) -> None:
        frozen = self.root / "frozen" / "candidate.app"
        frozen.parent.mkdir()
        producer._freeze_app(self.app, frozen, self.sha, time.monotonic() + 30)
        self.assertEqual(fingerprint(frozen), self.sha)
        self.assertEqual(
            (frozen / self.executable).read_bytes(), b"synthetic executable"
        )

    def test_freeze_refuses_a_tree_that_is_not_the_reviewed_one(self) -> None:
        frozen = self.root / "frozen" / "candidate.app"
        frozen.parent.mkdir()
        with self.assertRaisesRegex(RuntimeError, "differs from the reviewed"):
            producer._freeze_app(self.app, frozen, "0" * 64, time.monotonic() + 30)


class IosEvidenceFactTests(unittest.TestCase):
    run_id = "12345678-1234-4234-8234-123456789abc"
    device = "00008110-001234567890ABCD"
    # What CoreDevice reports for that device; deliberately a different namespace.
    core_device = "130256F7-7150-5A81-A906-6806AAFBFADA"
    app_id = "FWVYQ287W5.bleng-rn-host"
    scope = evidence.SCAN_SCENE.scope("ios")
    inner_scope = evidence.SCAN_SCENE.inner_scope
    service = "12345678-1234-4234-8234-123456789abc"

    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.attempt = self.root / "attempt"
        self.attempt.mkdir()
        self.sha = "a" * 64

    def result(self, **changes: object) -> dict:
        value = {
            "schema_version": 1,
            "scope": self.scope,
            "run_id": self.run_id,
            "platform": "ios",
            "device": self.device,
            "app_id": self.app_id,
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

    def request(self, result: dict, **changes: object) -> dict:
        value = {
            "schema_version": 1,
            "scope": self.scope,
            "run_id": self.run_id,
            "device": self.device,
            "app_id": self.app_id,
            "executable": "BlengHost",
            "app_tree_sha256": result["app_tree_sha256"],
            "team": "FWVYQ287W5",
            "identity": "Apple Development: ZiJian LIU (6J7DUSCP6X)",
            "driver_kind": evidence.IOS_NATIVE_DRIVER_KIND,
            "xctestrun_sha256": "e" * 64,
            "fixture_resource_identity": "jlink:123456",
            "fixture_port": "test-port",
            "service_uuid": self.service,
            "authorize_install": True,
            "authorize_fixture_start": True,
            "timeout": 900,
            "cleanup_seconds": 30,
            "fixture_pid": os.getpid(),
            "fixture_pgid": os.getpgid(0),
        }
        value.update(changes)
        return value

    # ------------------------------------------------------------ result shape

    def test_ios_result_shape_is_accepted_and_android_digest_is_not(self) -> None:
        evidence._result(self.result())
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "result fields"):
            evidence._result(self.result(apk_sha256="a" * 64))
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "App tree hash"):
            evidence._result(self.result(app_tree_sha256="not-a-hash"))
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "result fields"):
            evidence._result(self.result(platform="windows"))
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "inconsistent"):
            evidence._result(self.result(phone_status="failed"))

    # ----------------------------------------------------------- ios request

    def test_ios_request_accepts_the_producer_shape(self) -> None:
        result = self.result()
        evidence._request(self.request(result), result)

    def test_ios_request_rejects_unproved_or_aliased_facts(self) -> None:
        result = self.result()
        cases = (
            ({"app_tree_sha256": "b" * 64}, "identity conflict"),
            ({"team": "fwvyq287w5"}, "signing team"),
            ({"identity": "Apple Development"}, "signing identity"),
            ({"xctestrun_sha256": "not-a-hash"}, "xctestrun hash"),
            ({"driver_kind": "appium"}, "must name the in-process driver"),
            ({"timeout": producer.MAX_TOTAL_SECONDS + 1}, "invalid scan timeout"),
            ({"cleanup_seconds": 0}, "invalid scan cleanup budget"),
            ({"fixture_resource_identity": "dev/tty0"}, "fixture resource identity"),
            ({"service_uuid": "not-a-uuid"}, "service UUID"),
            ({"expected_helper_sha256": {}}, "request fields"),
        )
        for changes, message in cases:
            with (
                self.subTest(changes=changes),
                self.assertRaisesRegex(evidence.ScanEvidenceError, message),
            ):
                evidence._request(self.request(result, **changes), result)

    def candidate_docs(self, frozen: Path) -> dict[str, dict]:
        # CoreDevice answers with its own identifier, which is not the UDID a run names;
        # the receipts carry `--device <udid>` in their own argv, and that is what ties
        # them to this device. Fixtures must keep both namespaces realistic.
        return {
            "candidate/02-install.json": {
                "info": {
                    "commandType": "devicectl.device.install.app",
                    "arguments": [
                        "devicectl",
                        "device",
                        "install",
                        "app",
                        "--device",
                        self.device,
                    ],
                },
                "result": {
                    "deviceIdentifier": self.core_device,
                    "installedApplications": [
                        {
                            "bundleID": self.app_id,
                            "installationURL": (
                                "file:///private/var/containers/Bundle/Application/"
                                "1111/BlengHost.app/"
                            ),
                        }
                    ],
                },
            },
            "candidate/04-launch.json": {
                "info": {
                    "commandType": "devicectl.device.process.launch",
                    "arguments": [
                        "devicectl",
                        "device",
                        "process",
                        "launch",
                        "--device",
                        self.device,
                        self.app_id,
                    ],
                },
                "result": {"deviceIdentifier": self.core_device},
            },
            "candidate/finalization/result.json": {
                "scope": "formal-ios-candidate-finalization",
                "run_id": self.run_id,
                "action": "retain",
                "released_retained_app": False,
                "identity": {
                    "device": self.device,
                    "run_id": self.run_id,
                    "bundle_id": self.app_id,
                    "pid": 4321,
                },
                "status": "passed",
                "error": None,
            },
            "candidate/ios-identity-challenge/01-processes-before.json": {},
        }

    def frozen_app(self) -> tuple[Path, str]:
        app = self.attempt / "candidate.app"
        app.mkdir()
        (app / "Info.plist").write_bytes(b"<plist/>")
        (app / "BlengHost").write_bytes(b"executable")
        return app, fingerprint(app)

    def test_ios_candidate_facts_bind_the_frozen_tree_and_official_receipts(
        self,
    ) -> None:
        frozen, digest = self.frozen_app()
        result = self.result(app_tree_sha256=digest)
        # The measured shape: CoreDevice answers with its own UUID, the run names the UDID.
        self.assertNotEqual(self.core_device, result["device"])
        evidence._ios_candidate_facts(
            self.attempt,
            self.candidate_docs(frozen),
            result,
            time.monotonic() + 30,
        )
        # A different reviewed hash is not the tree on disk.
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "tree hash mismatch"):
            evidence._ios_candidate_facts(
                self.attempt,
                self.candidate_docs(frozen),
                self.result(app_tree_sha256="b" * 64),
                time.monotonic() + 30,
            )

    def test_ios_candidate_facts_reject_foreign_or_unretained_evidence(self) -> None:
        frozen, digest = self.frozen_app()
        result = self.result(app_tree_sha256=digest)
        cases = (
            (
                "candidate/02-install.json",
                {
                    "info": {
                        "commandType": "devicectl.device.install.app",
                        "arguments": [
                            "devicectl",
                            "device",
                            "install",
                            "app",
                            "--device",
                            "00008110-FFFFFFFFFFFFFFFF",
                        ],
                    }
                },
                "names another device",
            ),
            (
                "candidate/04-launch.json",
                {
                    "result": {
                        "deviceIdentifier": "9E1D2C3B-0000-1111-2222-333344445555"
                    }
                },
                "disagree on the device",
            ),
            (
                "candidate/04-launch.json",
                {
                    "info": {
                        "commandType": "devicectl.device.process.launch",
                        "arguments": [
                            "devicectl",
                            "device",
                            "process",
                            "launch",
                            "--device",
                            self.device,
                            "other.bundle",
                        ],
                    }
                },
                "not this App",
            ),
            (
                "candidate/finalization/result.json",
                {"action": "terminate", "released_retained_app": False},
                "retained App or an authorized release",
            ),
            (
                "candidate/finalization/result.json",
                {"status": "failed"},
                "not this run's installed App",
            ),
        )
        for name, changes, message in cases:
            docs = self.candidate_docs(frozen)
            docs[name] = {**docs[name], **changes}
            with (
                self.subTest(name=name),
                self.assertRaisesRegex(evidence.ScanEvidenceError, message),
            ):
                evidence._ios_candidate_facts(
                    self.attempt, docs, result, time.monotonic() + 30
                )

    def test_ios_candidate_success_requires_a_fresh_identity_challenge(self) -> None:
        frozen, digest = self.frozen_app()
        docs = self.candidate_docs(frozen)
        docs.pop("candidate/ios-identity-challenge/01-processes-before.json")
        with self.assertRaisesRegex(evidence.ScanEvidenceError, "identity challenge"):
            evidence._ios_candidate_facts(
                self.attempt,
                docs,
                self.result(app_tree_sha256=digest),
                time.monotonic() + 30,
            )

    # ------------------------------------------------------------- ios phone

    def phone(self) -> dict:
        return {
            "schema_version": 1,
            "platform": "ios",
            "device": self.device,
            "run_id": self.run_id,
            "host_pid": os.getpid(),
            "status": "released",
            "scope": SCAN_OBSERVATION_SCOPE,
            "control_sha256": None,
            "restoration": "unverified",
            "error": None,
            "acquired_monotonic": 1.0,
            "released_monotonic": 2.0,
            "primary_error": None,
            "cleanup_errors": [],
        }

    def test_ios_phone_journal_must_be_a_released_observation_lease(self) -> None:
        evidence._phone_facts(
            self.attempt, {"phone.json": self.phone()}, [], self.result()
        )
        for changes, message in (
            ({"scope": "ios-adapter-startup-phone-owner"}, "identity/scope"),
            ({"device": "00008110-FFFFFFFFFFFFFFFF"}, "identity/scope"),
            ({"status": "held"}, "cannot support scan success"),
            ({"primary_error": "X: boom"}, "cannot support scan success"),
            ({"cleanup_errors": ["x"]}, "cannot support scan success"),
            ({"error": "boom"}, "invalid iOS phone journal status"),
        ):
            with (
                self.subTest(changes=changes),
                self.assertRaisesRegex(evidence.ScanEvidenceError, message),
            ):
                evidence._phone_facts(
                    self.attempt,
                    {"phone.json": {**self.phone(), **changes}},
                    [],
                    self.result(),
                )
        quarantined = {**self.phone(), "status": "quarantined", "error": "boom"}
        evidence._phone_facts(
            self.attempt, {"phone.json": quarantined}, [], self.result(status="failed")
        )


if __name__ == "__main__":
    unittest.main()
