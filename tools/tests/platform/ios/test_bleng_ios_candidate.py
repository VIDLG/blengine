"""Managed formal candidate regressions at the actual CoreDevice subprocess seam."""

from __future__ import annotations

import json
import plistlib
import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from tools.platform.ios import sdk as ios_sdk
from tools.platform.ios.app_artifact import fingerprint
from tools.platform.ios.candidate import IosCandidateOwner
from tools.platform.ios.radio_lease import SCAN_OBSERVATION_SCOPE, IosRadioLease


class IosCandidateTests(unittest.TestCase):
    device = "00008110-001234567890ABCD"
    core = "130256F7-7150-5A81-A906-6806AAFBFADA"
    run_id = "12345678-1234-4234-8234-123456789abc"
    boot = "23456789-2345-4345-8345-23456789abcd"
    bundle = "dev.blengine.formal-host"
    executable = "FormalHost"
    installed = (
        "file:///private/var/containers/Bundle/Application/"
        "11111111-2222-4333-8444-555555555555/FormalHost.app/"
    )

    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.app = self.root / "FormalHost.app"
        self.app.mkdir()
        self.info = {
            "CFBundleIdentifier": self.bundle,
            "CFBundleExecutable": self.executable,
            "CFBundlePackageType": "APPL",
            "CFBundleSupportedPlatforms": ["iPhoneOS"],
        }
        self.write_info()
        (self.app / self.executable).write_bytes(b"synthetic executable")
        self.clock = 100.0
        self.command_deadline = 160.0
        self.commands: list[list[str]] = []
        self.rows: list[dict] = []
        self.installed_apps: list[dict] = []
        self.hook = None
        self.challenge = None
        self.enterContext(patch("time.monotonic", side_effect=lambda: self.clock))
        self.sdk = self.enterContext(
            patch.object(ios_sdk.subprocess, "Popen", side_effect=self._popen)
        )
        self.enterContext(
            patch.object(ios_sdk.subprocess, "run", side_effect=self.command)
        )
        self.phone = IosRadioLease(
            self.device,
            self.run_id,
            self.root / "phone.json",
            lock_root=self.root / "locks",
            scope=SCAN_OBSERVATION_SCOPE,
        )
        self.lease = self.enterContext(patch.object(self.phone, "require_owner"))
        self.driver = SimpleNamespace(
            session_id="session-1",
            capabilities={
                "platformName": "iOS",
                "appium:udid": self.device,
                "appium:bundleId": self.bundle,
            },
        )

    def write_info(self) -> None:
        (self.app / "Info.plist").write_bytes(plistlib.dumps(self.info))

    def owner(self, **changes: object) -> IosCandidateOwner:
        values = {
            "app": self.app,
            "expected_sha256": fingerprint(self.app),
            "bundle_id": self.bundle,
            "executable": self.executable,
            "phone": self.phone,
            "device": self.device,
            "run_id": self.run_id,
            "attempt": self.root / "candidate-attempt",
            "cwd": self.root,
            "deadline": 160.0,
        }
        values.update(changes)
        return IosCandidateOwner(**values)

    def test_a_one_scene_owner_accepts_only_its_own_run(self) -> None:
        owner = self.owner()
        self.assertTrue(owner._accepts(self.run_id))
        self.assertFalse(owner._accepts(self.boot))

    def test_a_session_owner_serves_each_scenes_own_run_id(self) -> None:
        # A batched sequence launches once and then runs several scenes in that process: the
        # launch id stays the session, and every scene brings a canonical id of its own.
        owner = self.owner(session_id=self.run_id)
        self.assertTrue(owner._accepts(self.run_id))
        self.assertTrue(owner._accepts(self.boot))
        self.assertFalse(owner._accepts("not-a-uuid"))

    def test_a_session_id_must_be_canonical(self) -> None:
        with self.assertRaises(ValueError):
            self.owner(session_id="session-1")

    def _popen(self, command: list[str], **popen_kwargs: object):
        test_case = self

        class _FakeLoggedProcess:
            def __init__(self) -> None:
                self.pid = 0
                self.returncode: int | None = None

            def poll(self) -> int | None:
                return self.returncode

            def terminate(self) -> None:
                self.returncode = -15

            def kill(self) -> None:
                self.returncode = -9

            def wait(self, timeout: float | None = None) -> int:
                if self.returncode is not None:
                    return self.returncode
                completed = test_case.command(command, **popen_kwargs, timeout=timeout)
                self.returncode = completed.returncode
                return completed.returncode

        return _FakeLoggedProcess()

    def command(self, command: list[str], **kwargs: object):
        self.assertEqual(command[:3], ["xcrun", "devicectl", "device"])
        self.assertEqual(command[command.index("--device") + 1], self.device)
        self.assertEqual(kwargs["stdin"], subprocess.DEVNULL)
        self.assertGreater(kwargs["timeout"], 0)
        self.assertLessEqual(kwargs["timeout"], self.command_deadline - self.clock)
        self.assertLessEqual(
            int(command[command.index("--timeout") + 1]), kwargs["timeout"]
        )
        self.commands.append(command.copy())
        action = tuple(command[3:5])
        result = {"deviceIdentifier": self.core}
        native = {
            "run_id": self.run_id,
            "boot_id": self.boot,
            "pid": 321,
            "bundle_id": self.bundle,
            "executable": self.installed.removeprefix("file://") + self.executable,
        }
        if action == ("info", "apps"):
            result["apps"] = self.installed_apps.copy()
        elif action == ("info", "processes"):
            result["runningProcesses"] = self.rows.copy()
        elif action == ("install", "app"):
            self.installed_apps = [
                {"bundleIdentifier": self.bundle, "url": self.installed}
            ]
            result["installedApplications"] = [
                {"bundleID": self.bundle, "installationURL": self.installed}
            ]
        elif action == ("process", "launch"):
            self.assertNotIn("--terminate-existing", command)
            self.assertNotIn("--console", command)
            self.assertEqual(
                command[command.index(self.bundle) :],
                [
                    self.bundle,
                    "--",
                    "--bleng-test-run-id",
                    self.run_id,
                ],
            )
            self.rows = [
                {
                    "processIdentifier": 321,
                    "executable": self.installed + self.executable,
                }
            ]
            result.update(
                process=self.rows[0].copy(),
                launchOptions={
                    "arguments": ["--bleng-test-run-id", self.run_id],
                    "activatedWhenStarted": True,
                    "startStopped": False,
                    "terminateExistingInstances": False,
                },
            )
        elif action == ("process", "terminate"):
            # A terminate is always PID-scoped and must name a process this run saw.
            pid = int(command[command.index("--pid") + 1])
            self.assertIn(pid, [row["processIdentifier"] for row in self.rows])
            self.rows = [row for row in self.rows if row["processIdentifier"] != pid]
        elif action == ("copy", "to"):
            request = json.loads(
                Path(command[command.index("--source") + 1]).read_bytes()
            )
            self.assertEqual(request["boot_id"], self.boot)
            self.challenge = request["challenge"]
        elif action == ("copy", "from"):
            source = command[command.index("--source") + 1]
            value = (
                native
                if source.endswith("/native-identity.json")
                else {"identity": native, "challenge": self.challenge}
            )
            Path(command[command.index("--destination") + 1]).write_text(
                json.dumps(value)
            )
        else:
            self.assertEqual(action, ("notification", "post"))
        document = {
            "info": {
                "outcome": "success",
                "commandType": ".".join(command[1:5]),
                "arguments": command[1:],
            },
            "result": result,
        }
        if self.hook:
            self.hook(action, document)
        Path(command[command.index("--json-output") + 1]).write_text(
            json.dumps(document)
        )
        output = kwargs["stdout"]
        if output != subprocess.PIPE:
            output.write(b"synthetic SDK output\n")
        self.clock += 0.01
        return subprocess.CompletedProcess(command, 0, "synthetic SDK output\n")

    def test_managed_receipts_bind_real_identity_reader_and_retirement_revokes(
        self,
    ) -> None:
        owner = self.owner()
        with self.assertRaisesRegex(RuntimeError, "not ready"):
            owner.require_candidate_provenance()
        owner.install_and_launch()
        self.assertEqual(
            [c[3:5] for c in self.commands],
            [
                ["info", "apps"],
                ["info", "processes"],
                ["install", "app"],
                ["info", "apps"],
                ["info", "processes"],
                ["process", "launch"],
            ],
        )
        binding = owner.bind_native(require_owner=lambda: None)
        # The in-process binding returns the re-check itself; the identity it proved is the
        # owner's, because there is no WebDriver session object to carry it.
        self.assertEqual(owner.identity.boot_id, self.boot)
        self.assertEqual(owner.identity.device_identifier, self.core)
        binding()
        self.assertEqual(sum(c[3:5] == ["process", "launch"] for c in self.commands), 1)
        with self.assertRaisesRegex(RuntimeError, "one-shot"):
            owner.install_and_launch()
        with self.assertRaisesRegex(RuntimeError, "already bound"):
            owner.bind_native(require_owner=lambda: None)
        owner.retire()
        before = len(self.commands)
        with self.assertRaisesRegex(RuntimeError, "retired"):
            binding()
        self.assertEqual(len(self.commands), before)

    def test_handoff_requires_full_binding_then_checks_the_pinned_process(self):
        owner = self.owner()
        owner.install_and_launch()
        with self.assertRaisesRegex(RuntimeError, "requires a bound"):
            owner.inspect_running_identity(deadline=self.clock + 20)
        checkpoint = owner.bind_native(require_owner=lambda: None)
        start = len(self.commands)
        owner.inspect_running_identity(deadline=self.clock + 20)
        self.assertEqual(
            [c[3:5] for c in self.commands[start:]], [["info", "processes"]]
        )
        start = len(self.commands)
        checkpoint()
        self.assertGreaterEqual(len(self.commands) - start, 6)
        self.rows = []
        with self.assertRaises(RuntimeError):
            owner.inspect_running_identity(deadline=self.clock + 20)
        with self.assertRaisesRegex(RuntimeError, "invalidated"):
            checkpoint()

    def test_reject_existing_before_install_and_after_install(self) -> None:
        for after_install in (False, True):
            with self.subTest(after_install=after_install):
                self.rows = (
                    []
                    if after_install
                    else [
                        {
                            "processIdentifier": 77,
                            "executable": self.installed + self.executable,
                        }
                    ]
                )
                self.commands.clear()
                owner = self.owner(attempt=self.root / str(after_install))

                def hook(action, document):
                    if action == ("install", "app"):
                        self.rows = [
                            {
                                "processIdentifier": 77,
                                "executable": self.installed + self.executable,
                            }
                        ]

                self.hook = hook
                with self.assertRaisesRegex(RuntimeError, "already running"):
                    owner.install_and_launch()
                actions = [c[3:5] for c in self.commands]
                self.assertNotIn(["process", "launch"], actions)
                self.assertEqual(["install", "app"] in actions, after_install)
                with self.assertRaisesRegex(RuntimeError, "one-shot"):
                    owner.install_and_launch()

    def test_authorized_release_terminates_only_this_bundles_copy_before_install(
        self,
    ) -> None:
        # A copy left behind by an earlier attempt must not block every later run, and the
        # operator cannot release it separately: that entry needs the lease this run holds.
        self.rows = [
            {
                "processIdentifier": 77,
                "executable": self.installed + self.executable,
            }
        ]
        self.installed_apps = [{"bundleIdentifier": self.bundle, "url": self.installed}]
        self.commands.clear()
        owner = self.owner(attempt=self.root / "released", release_running=True)

        def hook(action, document):
            if action == ("process", "terminate"):
                self.rows = []

        self.hook = hook
        owner.install_and_launch()
        actions = [c[3:5] for c in self.commands]
        self.assertEqual(actions.count(["process", "terminate"]), 1)
        self.assertIn(["install", "app"], actions)
        self.assertIn(["process", "launch"], actions)
        receipt = json.loads(
            (self.root / "released/01-before-install-release.json").read_bytes()
        )
        self.assertEqual(receipt["status"], "passed")
        self.assertEqual(receipt["terminated_pids"], [77])

    def test_release_refuses_a_basename_match_outside_the_installed_bundle(
        self,
    ) -> None:
        self.rows = [
            {
                "processIdentifier": 77,
                "executable": "file:///Other.app/" + self.executable,
            }
        ]
        self.installed_apps = [{"bundleIdentifier": self.bundle, "url": self.installed}]
        owner = self.owner(attempt=self.root / "foreign", release_running=True)
        with self.assertRaisesRegex(RuntimeError, "refusing release"):
            owner.install_and_launch()
        self.assertNotIn(["process", "terminate"], [c[3:5] for c in self.commands])

    def test_known_foreign_installed_app_sharing_basename_is_ignored_on_release_and_cleanup(
        self,
    ) -> None:
        # Real iPhones often host multiple Flutter apps whose executable basename is `Runner`.
        # When CoreDevice's installed inventory attributes another process to a distinct bundle's
        # `.app/` directory, neither pre-install release nor post-termination verification may
        # confuse it with our bundle or terminate it.
        foreign_app = (
            "file:///private/var/containers/Bundle/Application/"
            "99999999-2222-4333-8444-555555555555/ForeignHost.app/"
        )
        foreign_row = {
            "processIdentifier": 901,
            "executable": foreign_app + self.executable,
        }
        self.installed_apps = [
            {"bundleIdentifier": self.bundle, "url": self.installed},
            {"bundleIdentifier": "dev.example.other-host", "url": foreign_app},
        ]
        self.rows = [
            {"processIdentifier": 77, "executable": self.installed + self.executable},
            foreign_row,
        ]
        self.phone = IosRadioLease(
            self.device,
            self.run_id,
            self.root / "foreign-sibling-phone.json",
            lock_root=self.root / "foreign-sibling-locks",
            scope=SCAN_OBSERVATION_SCOPE,
        )
        self.phone.acquire()
        owner = self.owner(attempt=self.root / "foreign-sibling", release_running=True)

        def hook(action, document):
            if action == ("install", "app"):
                self.installed_apps = [
                    {"bundleIdentifier": self.bundle, "url": self.installed},
                    {"bundleIdentifier": "dev.example.other-host", "url": foreign_app},
                ]
            elif action == ("process", "launch"):
                self.rows.append(foreign_row)

        self.hook = hook
        owner.install_and_launch()
        owner.bind_native(require_owner=lambda: None)
        # Only our stale PID 77 was terminated before install; foreign PID 901 stayed untouched.
        terminate_pids = [
            int(c[c.index("--pid") + 1])
            for c in self.commands
            if c[3:5] == ["process", "terminate"]
        ]
        self.assertEqual(terminate_pids, [77])
        self.assertIn(foreign_row, self.rows)

        # Finalize with release_retained=True: terminates our launched PID 321, queries fresh
        # installed apps to verify PID 901 belongs to the foreign bundle, and releases cleanly.
        self.command_deadline = 210.0
        errors = self.phone.finish_observation(
            None,
            finalize_owned=lambda: owner.finalize(
                None, deadline=self.command_deadline, release_retained=True
            ),
        )
        self.assertEqual(errors, [])
        self.assertEqual(self.phone.document["status"], "released")
        self.assertEqual(self.rows, [foreign_row])
        terminate_pids = [
            int(c[c.index("--pid") + 1])
            for c in self.commands
            if c[3:5] == ["process", "terminate"]
        ]
        self.assertEqual(terminate_pids, [77, 321])

    def test_unattributable_basename_collision_still_quarantines_during_cleanup(
        self,
    ) -> None:
        owner, _ = self.leased_candidate(name="cleanup-unknown-basename")

        def hook(action, document):
            if action == ("process", "terminate"):
                self.rows = [
                    {
                        "processIdentifier": 902,
                        "executable": "file:///Other.app/" + self.executable,
                    }
                ]

        self.hook = hook
        errors = self.finish_candidate(owner, ValueError("primary"))
        self.assertTrue(errors)
        self.assertEqual(self.phone.document["status"], "quarantined")

    def test_foreign_dir_process_claiming_our_bundle_id_is_never_ignored(
        self,
    ) -> None:
        foreign_app = (
            "file:///private/var/containers/Bundle/Application/"
            "99999999-2222-4333-8444-555555555555/ForeignHost.app/"
        )
        self.installed_apps = [
            {"bundleIdentifier": self.bundle, "url": self.installed},
            {"bundleIdentifier": "dev.example.other-host", "url": foreign_app},
        ]
        self.rows = [
            {
                "processIdentifier": 903,
                "bundleIdentifier": self.bundle,
                "executable": foreign_app + self.executable,
            }
        ]
        owner = self.owner(attempt=self.root / "spoofed-bundle", release_running=True)
        with self.assertRaisesRegex(RuntimeError, "refusing release"):
            owner.install_and_launch()
        self.assertNotIn(["process", "terminate"], [c[3:5] for c in self.commands])

    def test_release_rejects_multiple_processes_even_inside_the_same_bundle(
        self,
    ) -> None:
        self.rows = [
            {"processIdentifier": pid, "executable": self.installed + self.executable}
            for pid in (77, 78)
        ]
        self.installed_apps = [{"bundleIdentifier": self.bundle, "url": self.installed}]
        owner = self.owner(attempt=self.root / "ambiguous", release_running=True)
        with self.assertRaisesRegex(RuntimeError, "refusing release"):
            owner.install_and_launch()
        self.assertNotIn(["process", "terminate"], [c[3:5] for c in self.commands])

    def test_authorized_release_that_does_not_take_effect_still_refuses(self) -> None:
        self.rows = [
            {
                "processIdentifier": 77,
                "executable": self.installed + self.executable,
            }
        ]
        self.installed_apps = [{"bundleIdentifier": self.bundle, "url": self.installed}]
        owner = self.owner(attempt=self.root / "sticky", release_running=True)

        def hook(action, document):
            # A copy that comes straight back must not be installed over silently.
            if action == ("process", "terminate"):
                self.rows = [
                    {
                        "processIdentifier": 77,
                        "executable": self.installed + self.executable,
                    }
                ]

        self.hook = hook
        with self.assertRaisesRegex(RuntimeError, "still running"):
            owner.install_and_launch()
        actions = [c[3:5] for c in self.commands]
        self.assertEqual(actions.count(["process", "terminate"]), 1)
        self.assertNotIn(["install", "app"], actions)

    def test_bad_artifact_and_owner_fail_before_device_commands(self) -> None:
        for field, value in (
            ("CFBundleIdentifier", "dev.blengine.legacy"),
            ("CFBundleSupportedPlatforms", ["iPhoneSimulator"]),
            ("CFBundleExecutable", "../unsafe"),
            ("CFBundlePackageType", "FMWK"),
        ):
            with self.subTest(field=field):
                original = self.info[field]
                self.info[field] = value
                self.write_info()
                with self.assertRaises((ValueError, RuntimeError)):
                    self.owner(attempt=self.root / field).install_and_launch()
                self.info[field] = original
                self.write_info()
        with self.assertRaises(ValueError):
            self.owner(device="any")
        owner = self.owner()
        self.lease.side_effect = RuntimeError("lease lost")
        with self.assertRaisesRegex(RuntimeError, "lease lost"):
            owner.install_and_launch()
        self.sdk.assert_not_called()

    def test_receipt_mismatch_or_candidate_drift_never_launches(self) -> None:
        for fault in (
            "device",
            "arguments",
            "bundle",
            "candidate",
            "lease",
            "deadline",
        ):
            with self.subTest(fault=fault):
                self.commands.clear()
                self.rows = []
                self.clock = 100.0
                self.lease.side_effect = None
                owner = self.owner(attempt=self.root / fault)

                def hook(action, document, fault=fault):
                    if action != ("install", "app"):
                        return
                    if fault == "device":
                        document["result"]["deviceIdentifier"] = "foreign"
                    elif fault == "arguments":
                        document["info"]["arguments"] = document["info"]["arguments"][
                            :-1
                        ] + ["other.app"]
                    elif fault == "bundle":
                        document["result"]["installedApplications"][0]["bundleID"] = (
                            "foreign"
                        )
                    elif fault == "candidate":
                        (self.app / self.executable).write_bytes(b"changed")
                    elif fault == "lease":
                        self.lease.side_effect = RuntimeError("lease lost")
                    else:
                        self.clock = 161.0

                self.hook = hook
                with self.assertRaises((RuntimeError, TimeoutError)):
                    owner.install_and_launch()
                self.assertNotIn(["process", "launch"], [c[3:5] for c in self.commands])

    def test_launch_failure_is_not_retried_or_cleaned_up(self) -> None:
        owner = self.owner()

        def fail(action, document):
            if action == ("process", "launch"):
                raise subprocess.TimeoutExpired("synthetic launch", 5)

        self.hook = fail
        with self.assertRaises(subprocess.TimeoutExpired):
            owner.install_and_launch()
        self.assertTrue(self.rows, "remote launch may have happened before timeout")
        with self.assertRaisesRegex(RuntimeError, "one-shot"):
            owner.install_and_launch()
        with self.assertRaisesRegex(RuntimeError, "not ready"):
            owner.require_candidate_provenance()
        self.assertEqual(len(self.commands), 6)

    def test_launch_options_and_executable_are_verified(self) -> None:
        for field, value in (
            ("terminateExistingInstances", True),
            ("startStopped", True),
            ("activatedWhenStarted", False),
            ("arguments", []),
            ("executable", self.installed + "Foreign"),
        ):
            with self.subTest(field=field):
                self.rows = []
                owner = self.owner(attempt=self.root / field)

                def hook(action, document, field=field, value=value):
                    if action == ("process", "launch"):
                        section = (
                            "process" if field == "executable" else "launchOptions"
                        )
                        document["result"][section][field] = value

                self.hook = hook
                with self.assertRaises(RuntimeError):
                    owner.install_and_launch()
                with self.assertRaisesRegex(RuntimeError, "not ready"):
                    owner.require_candidate_provenance()

    def test_provenance_recheck_is_read_only_and_detects_receipt_change(self) -> None:
        owner = self.owner()
        owner.install_and_launch()
        before = len(self.commands)
        owner.require_candidate_provenance()
        original = owner.install_receipt.read_bytes()
        owner.install_receipt.write_bytes(original + b" ")
        with self.assertRaisesRegex(RuntimeError, "receipt.*changed"):
            owner.require_candidate_provenance()
        owner.install_receipt.write_bytes(original)
        with self.assertRaisesRegex(RuntimeError, "invalidated"):
            owner.require_candidate_provenance()
        self.assertEqual(len(self.commands), before)

    def test_preexisting_attempt_is_never_overwritten(self) -> None:
        attempt = self.root / "candidate-attempt"
        attempt.mkdir()
        marker = attempt / "install.json"
        marker.write_bytes(b"historical")
        with self.assertRaises(FileExistsError):
            self.owner()
        self.assertEqual(marker.read_bytes(), b"historical")
        self.sdk.assert_not_called()

    def test_renamed_old_executable_is_refused_via_installed_bundle_directory(
        self,
    ) -> None:
        old = self.installed.replace("FormalHost.app", "Old%20Host.app")
        self.installed_apps = [{"bundleIdentifier": self.bundle, "url": old}]
        self.rows = [{"processIdentifier": 77, "executable": old + "RenamedExecutable"}]
        owner = self.owner()
        with self.assertRaisesRegex(RuntimeError, "already running"):
            owner.install_and_launch()
        self.assertEqual(
            [c[3:5] for c in self.commands], [["info", "apps"], ["info", "processes"]]
        )

    def test_artifact_and_lease_failures_cannot_revive_authority(self) -> None:
        for source in ("artifact", "lease"):
            with self.subTest(source=source):
                self.rows = []
                self.lease.side_effect = None
                owner = self.owner(attempt=self.root / source)
                owner.install_and_launch()
                original = (self.app / self.executable).read_bytes()
                if source == "artifact":
                    (self.app / self.executable).write_bytes(b"drift")
                else:
                    self.lease.side_effect = RuntimeError("lease lost")
                with self.assertRaises(RuntimeError):
                    owner.read_candidate_sha256()
                (self.app / self.executable).write_bytes(original)
                self.lease.side_effect = None
                before = len(self.commands)
                with self.assertRaisesRegex(RuntimeError, "invalidated"):
                    owner.read_candidate_sha256()
                with self.assertRaisesRegex(RuntimeError, "invalidated"):
                    owner.require_candidate_provenance()
                self.assertEqual(len(self.commands), before)

    def test_failed_bind_never_repins_even_after_evidence_is_restored(self) -> None:
        for failure in ("receipt", "native"):
            with self.subTest(failure=failure):
                self.rows = []
                owner = self.owner(attempt=self.root / failure)
                owner.install_and_launch()
                original = owner.install_receipt.read_bytes()
                if failure == "receipt":
                    owner.install_receipt.write_bytes(original + b" ")
                else:
                    self.rows = []
                with self.assertRaises(RuntimeError):
                    owner.bind_native(require_owner=lambda: None)
                owner.install_receipt.write_bytes(original)
                before = len(self.commands)
                with self.assertRaisesRegex(RuntimeError, "already bound"):
                    owner.bind_native(require_owner=lambda: None)
                self.assertEqual(len(self.commands), before)

    def test_launch_receipt_after_deadline_never_becomes_ready(self) -> None:
        owner = self.owner()

        def hook(action, document):
            if action == ("process", "launch"):
                self.clock = 161.0

        self.hook = hook
        with self.assertRaises(TimeoutError):
            owner.install_and_launch()
        self.assertTrue(owner.launch_receipt.is_file())
        before = len(self.commands)
        with self.assertRaises(TimeoutError):
            owner.bind_native(require_owner=lambda: None)
        self.assertEqual(len(self.commands), before)

    def leased_candidate(self, *, name: str = "finish"):
        self.rows = []
        self.phone = IosRadioLease(
            self.device,
            self.run_id,
            self.root / (name + "-phone.json"),
            lock_root=self.root / (name + "-locks"),
            scope=SCAN_OBSERVATION_SCOPE,
        )
        self.phone.acquire()
        owner = self.owner(attempt=self.root / name)
        owner.install_and_launch()
        binding = owner.bind_native(require_owner=lambda: None)
        return owner, binding

    def finish_candidate(self, owner, primary=None):
        self.command_deadline = 210.0
        return self.phone.finish_observation(
            primary,
            finalize_owned=lambda: owner.finalize(
                primary, deadline=self.command_deadline
            ),
        )

    def test_successful_finalization_retains_app_and_releases_real_lease(self) -> None:
        owner, binding = self.leased_candidate()
        before = len(self.commands)
        self.assertEqual(self.finish_candidate(owner), [])
        actions = [c[3:5] for c in self.commands[before:]]
        self.assertIn(["notification", "post"], actions)
        self.assertNotIn(["process", "terminate"], actions)
        self.assertTrue(self.rows)
        self.assertFalse(self.phone.lock.exists())
        self.assertEqual(self.phone.document["status"], "released")
        evidence = json.loads(
            (self.root / "finish/finalization/result.json").read_bytes()
        )
        self.assertEqual(evidence["action"], "retain")
        self.assertEqual(evidence["status"], "passed")
        self.assertNotIn("resource_zero", evidence)
        count = len(self.commands)
        with self.assertRaises(RuntimeError):
            binding()
        with self.assertRaisesRegex(RuntimeError, "one-shot"):
            owner.finalize(None, deadline=210.0)
        self.assertEqual(len(self.commands), count)

    def test_failure_cleanup_has_independent_budget_without_reviving_scenario(
        self,
    ) -> None:
        owner, binding = self.leased_candidate()
        self.clock = 161.0
        with self.assertRaises(TimeoutError):
            binding()
        primary = TimeoutError("scan total deadline")
        before = len(self.commands)
        self.assertEqual(self.finish_candidate(owner, primary), [])
        actions = [c[3:5] for c in self.commands[before:]]
        self.assertEqual(actions.count(["process", "terminate"]), 1)
        self.assertLess(
            actions.index(["notification", "post"]),
            actions.index(["process", "terminate"]),
        )
        self.assertEqual(actions[-1], ["info", "processes"])
        self.assertEqual(self.rows, [])
        self.assertFalse(self.phone.lock.exists())
        self.assertEqual(
            self.phone.document["primary_error"], "TimeoutError: scan total deadline"
        )
        self.assertEqual(self.phone.document["cleanup_errors"], [])
        with self.assertRaises((RuntimeError, TimeoutError)):
            binding()

    def test_foreign_boot_missing_process_or_changed_receipt_quarantines_without_kill(
        self,
    ) -> None:
        for failure in ("boot", "missing", "receipt", "artifact"):
            with self.subTest(failure=failure):
                owner, _ = self.leased_candidate(name=failure)
                old_boot = self.boot
                original = (self.app / self.executable).read_bytes()
                if failure == "boot":
                    self.boot = "34567890-3456-4456-8456-34567890abcd"
                elif failure == "missing":
                    self.rows = []
                elif failure == "receipt":
                    owner.install_receipt.write_bytes(
                        owner.install_receipt.read_bytes() + b" "
                    )
                else:
                    (self.app / self.executable).write_bytes(b"drift")
                before = len(self.commands)
                errors = self.finish_candidate(owner, ValueError("scan failed"))
                self.assertTrue(errors)
                self.assertEqual(self.phone.document["status"], "quarantined")
                self.assertEqual(
                    self.phone.document["primary_error"], "ValueError: scan failed"
                )
                self.assertTrue(self.phone.lock.exists())
                self.assertNotIn(
                    ["process", "terminate"], [c[3:5] for c in self.commands[before:]]
                )
                self.boot = old_boot
                (self.app / self.executable).write_bytes(original)

    def test_termination_uncertainty_or_foreign_post_inventory_preserves_failure(
        self,
    ) -> None:
        for failure in (
            "timeout",
            "still-running",
            "replacement",
            "foreign-device",
            "malformed",
        ):
            with self.subTest(failure=failure):
                self.hook = None
                owner, _ = self.leased_candidate(name=failure)
                old_rows = self.rows.copy()
                terminated = False

                def hook(action, document, failure=failure, old_rows=old_rows):
                    nonlocal terminated
                    if action == ("process", "terminate"):
                        terminated = True
                        if failure == "timeout":
                            raise subprocess.TimeoutExpired("terminate", 5)
                        if failure == "still-running":
                            self.rows = old_rows
                        if failure == "replacement":
                            self.rows = [
                                {
                                    "processIdentifier": 999,
                                    "executable": self.installed + "Renamed",
                                }
                            ]
                    if terminated and action == ("info", "processes"):
                        if failure == "foreign-device":
                            document["result"]["deviceIdentifier"] = "foreign"
                        if failure == "malformed":
                            document["result"]["runningProcesses"] = [{}]

                self.hook = hook
                before = len(self.commands)
                errors = self.finish_candidate(
                    owner, RuntimeError("primary UI failure")
                )
                self.assertTrue(errors)
                self.assertEqual(self.phone.document["status"], "quarantined")
                self.assertEqual(
                    self.phone.document["primary_error"],
                    "RuntimeError: primary UI failure",
                )
                self.assertEqual(
                    sum(
                        c[3:5] == ["process", "terminate"]
                        for c in self.commands[before:]
                    ),
                    1,
                )

    def test_invalidated_owner_cannot_gain_cleanup_authority(self) -> None:
        owner, _ = self.leased_candidate()
        original = owner.install_receipt.read_bytes()
        owner.install_receipt.write_bytes(original + b" ")
        with self.assertRaises(RuntimeError):
            owner.require_candidate_provenance()
        owner.install_receipt.write_bytes(original)
        before = len(self.commands)
        self.assertTrue(self.finish_candidate(owner, RuntimeError("primary")))
        self.assertEqual(len(self.commands), before)
        self.assertTrue(self.phone.lock.exists())

    def test_unbound_run_retires_only_its_own_app(self) -> None:
        """A run that never bound can still retire the App it installed.

        Refusing that left the App running, so every later run for this device refused
        takeover. This run's own verified launch receipt names the exact executable in a
        unique container, so cleanup stops that process and nothing else - and it does so
        without reading a native identity it never bound.
        """
        self.phone = IosRadioLease(
            self.device,
            self.run_id,
            self.root / "unbound.json",
            lock_root=self.root / "unbound-locks",
            scope=SCAN_OBSERVATION_SCOPE,
        )
        self.phone.acquire()
        owner = self.owner(attempt=self.root / "unbound")
        owner.install_and_launch()
        before = len(self.commands)
        self.assertEqual(self.finish_candidate(owner, RuntimeError("primary")), [])
        actions = [c[3:5] for c in self.commands[before:]]
        # No native identity is read: no challenge, no second launch.
        self.assertNotIn(["notification", "post"], actions)
        self.assertNotIn(["process", "launch"], actions)
        self.assertEqual(actions.count(["process", "terminate"]), 1)
        self.assertEqual(actions[-1], ["info", "processes"])
        self.assertEqual(self.rows, [])
        # Cleanup succeeded, so the lease releases rather than quarantines.
        self.assertFalse(self.phone.lock.exists())
        self.assertEqual(self.phone.document["status"], "released")
        evidence = json.loads(
            (self.root / "unbound/finalization/result.json").read_bytes()
        )
        self.assertEqual(evidence["action"], "terminate")
        self.assertIsNone(evidence["identity"])

    def test_failed_binding_invalidates_authority_and_is_never_adopted(self) -> None:
        """A failed `bind` is different: the identity could not be pinned, so the run
        loses authority and must not touch the App during cleanup."""
        self.phone = IosRadioLease(
            self.device,
            self.run_id,
            self.root / "failed-bind.json",
            lock_root=self.root / "failed-bind-locks",
            scope=SCAN_OBSERVATION_SCOPE,
        )
        self.phone.acquire()
        owner = self.owner(attempt=self.root / "failed-bind")
        owner.install_and_launch()
        self.rows = []
        with self.assertRaises(RuntimeError):
            owner.bind_native(require_owner=lambda: None)
        before = len(self.commands)
        self.assertTrue(self.finish_candidate(owner, RuntimeError("primary")))
        self.assertEqual(len(self.commands), before)
        self.assertTrue(self.phone.lock.exists())
        self.assertEqual(self.phone.document["status"], "quarantined")

    def test_cleanup_deadline_exhaustion_never_extends_or_retries_commands(
        self,
    ) -> None:
        for stage in ("challenge", "terminate"):
            with self.subTest(stage=stage):
                self.clock = 100.0
                self.command_deadline = 160.0
                self.hook = None
                owner, _ = self.leased_candidate(name=stage)

                def expire(action, document, stage=stage):
                    target = (
                        ("notification", "post")
                        if stage == "challenge"
                        else ("process", "terminate")
                    )
                    if action == target:
                        self.clock = 211.0

                self.hook = expire
                before = len(self.commands)
                self.assertTrue(self.finish_candidate(owner, ValueError("primary")))
                actions = [c[3:5] for c in self.commands[before:]]
                self.assertEqual(
                    actions.count(["process", "terminate"]), int(stage == "terminate")
                )
                self.assertEqual(
                    actions[-1],
                    ["notification", "post"]
                    if stage == "challenge"
                    else ["process", "terminate"],
                )
                self.assertTrue(self.phone.lock.exists())
                self.assertEqual(
                    self.phone.document["primary_error"], "ValueError: primary"
                )
                self.assertEqual(self.phone.document["status"], "quarantined")

    def test_retained_app_with_failed_evidence_publication_does_not_release_phone(
        self,
    ) -> None:
        owner, _ = self.leased_candidate()
        original_open = Path.open

        def fail_result(path, *args, **kwargs):
            if path.name == "result.json" and path.parent.name == "finalization":
                raise OSError("finalization publication failed")
            return original_open(path, *args, **kwargs)

        before = len(self.commands)
        with patch.object(Path, "open", fail_result):
            errors = self.finish_candidate(owner)
        self.assertIn("finalization publication failed", " ".join(errors))
        self.assertEqual(self.phone.document["status"], "quarantined")
        self.assertIsNone(self.phone.document["primary_error"])
        self.assertTrue(self.phone.lock.exists())
        self.assertTrue(self.rows)
        self.assertNotIn(
            ["process", "terminate"], [c[3:5] for c in self.commands[before:]]
        )

    def test_double_cleanup_failure_records_publication_and_owner_loss(self) -> None:
        owner, _ = self.leased_candidate()

        def lose_owner(action, document):
            if action == ("process", "terminate"):
                (self.phone.lock / "owner.json").write_bytes(b"foreign owner")
                raise subprocess.TimeoutExpired("terminate", 5)

        self.hook = lose_owner
        original_open = Path.open

        def fail_result(path, *args, **kwargs):
            if path.name == "result.json" and path.parent.name == "finalization":
                raise OSError("cannot publish finalization evidence")
            return original_open(path, *args, **kwargs)

        with patch.object(Path, "open", fail_result):
            errors = self.finish_candidate(owner, ValueError("original UI error"))
        journal = json.loads(self.phone.path.read_bytes())
        for message in (
            "TimeoutExpired",
            "ownership",
            "cannot publish finalization evidence",
        ):
            self.assertIn(
                message if message != "ownership" else "owner", " ".join(errors)
            )
            self.assertIn(
                message if message != "ownership" else "owner",
                " ".join(journal["cleanup_errors"]),
            )
        self.assertEqual(journal["primary_error"], "ValueError: original UI error")
        self.assertEqual(
            (self.phone.lock / "owner.json").read_bytes(), b"foreign owner"
        )
        self.assertEqual(journal["status"], "quarantined")

    def test_process_replacement_during_final_identity_sweep_refuses_termination(
        self,
    ) -> None:
        owner, _ = self.leased_candidate()

        def replace(action, document):
            if action == ("notification", "post"):
                self.rows = [
                    {"processIdentifier": 321, "executable": self.installed + "Foreign"}
                ]

        self.hook = replace
        before = len(self.commands)
        self.assertTrue(self.finish_candidate(owner, ValueError("primary")))
        self.assertNotIn(
            ["process", "terminate"], [c[3:5] for c in self.commands[before:]]
        )
        self.assertEqual(self.phone.document["status"], "quarantined")

    def test_primary_sdk_error_preserved_when_owner_also_lost(self) -> None:
        owner = self.owner()

        def fail(action, document):
            self.lease.side_effect = RuntimeError("lease lost after command")
            raise subprocess.TimeoutExpired("synthetic", 5)

        self.hook = fail
        with self.assertRaises(subprocess.TimeoutExpired) as caught:
            owner.install_and_launch()
        self.assertIn("lease lost", " ".join(caught.exception.__notes__))
        self.assertEqual(len(self.commands), 1)

    def test_pre_install_takeover_refusal_releases_phone_lease_as_no_launch(
        self,
    ) -> None:
        self.installed_apps = [{"bundleIdentifier": self.bundle, "url": self.installed}]
        self.rows = [
            {"processIdentifier": 77, "executable": self.installed + self.executable}
        ]
        self.phone = IosRadioLease(
            self.device,
            self.run_id,
            self.root / "pre-install-refusal-phone.json",
            lock_root=self.root / "pre-install-refusal-locks",
            scope=SCAN_OBSERVATION_SCOPE,
        )
        self.phone.acquire()
        owner = self.owner(attempt=self.root / "pre-install-refusal")
        with self.assertRaisesRegex(RuntimeError, "already running") as caught:
            owner.install_and_launch()
        errors = self.finish_candidate(owner, caught.exception)
        self.assertEqual(errors, [])
        self.assertEqual(self.phone.document["status"], "released")
        self.assertFalse(self.phone.lock.exists())
        evidence = json.loads(
            (self.root / "pre-install-refusal/finalization/result.json").read_bytes()
        )
        self.assertEqual(evidence["action"], "no-launch")
        self.assertEqual(evidence["status"], "passed")

    def test_empty_apps_retry_runs_once_across_multiple_basename_matches(self) -> None:
        # When CoreDevice returns an empty apps inventory and multiple running processes
        # share our executable basename, retrying `device info apps` must run once per
        # `_running_pids` pass rather than colliding on the retry receipt filename.
        self.installed_apps = []
        self.rows = [
            {
                "processIdentifier": 71,
                "executable": "file:///First.app/" + self.executable,
            },
            {
                "processIdentifier": 72,
                "executable": "file:///Second.app/" + self.executable,
            },
        ]
        owner = self.owner(attempt=self.root / "empty-apps-retry", release_running=True)
        with self.assertRaisesRegex(RuntimeError, "refusing release"):
            owner.install_and_launch()
        app_queries = [c for c in self.commands if c[3:5] == ["info", "apps"]]
        self.assertEqual(len(app_queries), 3)

    def test_malformed_foreign_app_url_is_skipped_in_installed_inventory(self) -> None:
        self.installed_apps = [
            {"bundleIdentifier": self.bundle, "url": self.installed},
            {
                "bundleIdentifier": "dev.example.broken-url",
                "url": "file:///private/var/containers/../Escape.app/",
            },
        ]
        self.rows = []
        owner = self.owner(attempt=self.root / "malformed-foreign")
        owner.install_and_launch()
        self.assertEqual(sum(c[3:5] == ["process", "launch"] for c in self.commands), 1)

    def test_identity_check_scenario_budget_expiry_does_not_poison_cleanup(
        self,
    ) -> None:
        owner, checkpoint = self.leased_candidate()
        # A per-scene deadline below DEVICECTL_MIN_TIMEOUT must raise
        # _ScenarioDeadlineExceeded without poisoning self._failure so finalize()
        # can still terminate the owned App cleanly under its cleanup budget.
        with self.assertRaises(TimeoutError):
            checkpoint(deadline=self.clock + 1.0)
        errors = self.finish_candidate(owner, TimeoutError("scene budget exhausted"))
        self.assertEqual(errors, [])
        self.assertEqual(self.phone.document["status"], "released")
        self.assertFalse(self.phone.lock.exists())

    def test_empty_apps_retry_resolves_own_bundle_and_earlier_older_build_rows(
        self,
    ) -> None:
        # Case 1: initial apps query flakes empty, while runningProcesses names our bundle.
        # Retrying apps must populate old_directory so release_running terminates cleanly.
        self.installed_apps = []
        self.rows = [
            {
                "processIdentifier": 77,
                "bundleIdentifier": self.bundle,
                "executable": self.installed + self.executable,
            }
        ]
        app_queries = 0

        def recover_own(action, document):
            nonlocal app_queries
            if action == ("info", "apps"):
                app_queries += 1
                if app_queries == 2:
                    document["result"]["apps"] = [
                        {"bundleIdentifier": self.bundle, "url": self.installed}
                    ]
            elif action == ("process", "terminate"):
                self.rows = []

        self.hook = recover_own
        owner = self.owner(attempt=self.root / "retry-own-bundle", release_running=True)
        owner.install_and_launch()
        # 2 queries on pre-install (empty + retry 1) + 1 post-terminate + 1 post-install.
        self.assertEqual(app_queries, 4)
        self.assertTrue(
            (
                self.root / "retry-own-bundle/01-before-install-apps-retry-1.json"
            ).is_file()
        )
        self.assertEqual(
            sum(c[3:5] == ["process", "terminate"] for c in self.commands), 1
        )

        # Case 2: row 0 is an older build of our bundle (different executable basename, no
        # bundleIdentifier) and row 1 is a foreign app sharing self.executable. After retry
        # populates old_directory + foreign_directories, row 0 must still be detected!
        foreign_app = (
            "file:///private/var/containers/Bundle/Application/"
            "99999999-2222-4333-8444-555555555555/ForeignHost.app/"
        )
        self.installed_apps = []
        self.rows = [
            {"processIdentifier": 88, "executable": self.installed + "LegacyHost"},
            {"processIdentifier": 99, "executable": foreign_app + self.executable},
        ]
        self.commands.clear()
        app_queries = 0

        def recover_both(action, document):
            nonlocal app_queries
            if action == ("info", "apps"):
                app_queries += 1
                if app_queries == 2:
                    document["result"]["apps"] = [
                        {"bundleIdentifier": self.bundle, "url": self.installed},
                        {"bundleIdentifier": "dev.example.other", "url": foreign_app},
                    ]

        self.hook = recover_both
        owner2 = self.owner(attempt=self.root / "retry-older-row")
        with self.assertRaisesRegex(RuntimeError, "already running"):
            owner2.install_and_launch()

    def test_identity_check_subprocess_timeout_at_scenario_budget_does_not_poison_cleanup(
        self,
    ) -> None:
        owner, checkpoint = self.leased_candidate()

        def expire_on_devicectl(action, document):
            if action == ("info", "processes"):
                self.clock += 10.0
                raise subprocess.TimeoutExpired("devicectl", 6.0)

        self.hook = expire_on_devicectl
        with self.assertRaises(TimeoutError):
            checkpoint(deadline=self.clock + 6.0)
        self.hook = None
        errors = self.finish_candidate(owner, TimeoutError("scene budget exhausted"))
        self.assertEqual(errors, [])
        self.assertEqual(self.phone.document["status"], "released")
        self.assertFalse(self.phone.lock.exists())
