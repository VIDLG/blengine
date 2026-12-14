"""Offline contracts for the signed iOS Settings probe."""

from __future__ import annotations

import json
import plistlib
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

from tools.platform.ios import settings_probe as probe

APP = "dev.synthetic.host"
RUNNER = APP + ".xctrunner"
RUN = "abcdef01-2345-4678-9abc-def012345678"
TARGET = "BlengHostUITests"


class SettingsManifestTests(unittest.TestCase):
    def test_destination_artifacts_select_one_test_without_target_product(self) -> None:
        for action, method in (
            ("inspect-radio", "testInspectRadio"),
            ("cycle-radio", "testCycleRadio"),
            ("inspect-permission", "testInspectPermission"),
            ("cycle-permission", "testCyclePermission"),
        ):
            with self.subTest(action=action):
                manifest = plistlib.loads(probe._manifest(RUNNER, APP, action, RUN))
                self.assertEqual(set(manifest), {TARGET, "__xctestrun_metadata__"})
                test = manifest[TARGET]
                self.assertIs(test["UseDestinationArtifacts"], True)
                self.assertIs(test["ParallelizationEnabled"], False)
                self.assertEqual(test["TestHostBundleIdentifier"], RUNNER)
                self.assertEqual(test["UITargetAppBundleIdentifier"], APP)
                self.assertEqual(
                    test["TestBundleDestinationRelativePath"],
                    f"__TESTHOST__/PlugIns/{TARGET}.xctest",
                )
                for key in (
                    "UITargetAppPath",
                    "TestHostPath",
                    "TestBundlePath",
                    "DependentProductPaths",
                ):
                    self.assertNotIn(key, test)
                self.assertEqual(test["OnlyTestIdentifiers"], [f"{TARGET}/{method}"])
                self.assertEqual(
                    test["EnvironmentVariables"],
                    {"BLENG_RUN_ID": RUN, "BLENG_SYSTEM_PROBE": action},
                )

    def test_rejects_unknown_action_and_noncanonical_run(self) -> None:
        for action, run_id in (
            ("Cycle-Radio", RUN),
            ("cycle-radio", RUN.upper()),
            ("cycle-radio", RUN.replace("-", "")),
            ("cycle-radio", "invalid"),
        ):
            with (
                self.subTest(action=action, run_id=run_id),
                self.assertRaises(ValueError),
            ):
                probe._manifest(RUNNER, APP, action, run_id)


class SettingsRunTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.source = self.root / "source.xctestrun"
        self.source.touch()
        self.runner = self.root / f"{TARGET}-Runner.app"
        self.owner = Mock()
        self.clock = 1000.0
        self.enterContext(patch.object(probe.time, "monotonic", lambda: self.clock))
        self.deadline = self.clock + probe.SETTINGS_SECONDS
        preflight = self.enterContext(patch.object(probe, "preflight"))
        preflight.development_signing.return_value = {"team": "TESTTEAM"}
        preflight.rn_device_bundle_id.return_value = APP
        preflight._ui_test_runner_inventory.return_value = {
            "expected_runner_bundle_id": RUNNER,
            "runner_artifact": {"path": str(self.runner)},
        }
        self.hash_runner = self.enterContext(patch.object(probe, "fingerprint"))
        self.hash_runner.return_value = "a" * 64
        self.ipc = self.enterContext(patch.object(probe, "app_ipc"))
        self.command = self.enterContext(patch.object(probe.subprocess, "run"))

    def test_single_runner_records_only_this_run_and_action_observed_restore(
        self,
    ) -> None:
        stdout = "\n".join(
            [
                f"BLENG_SETTING {RUN} cycle-radio initial-on",
                f"BLENG_SETTING {RUN} cycle-permission observed-off",
                f"BLENG_SETTING {RUN} cycle-radio observed-off",
                "BLENG_SETTING 01234567-89ab-4cde-8fab-0123456789ab cycle-radio restored-on",
                f"BLENG_SETTING {RUN} cycle-radio restored-on",
            ]
        )

        def run_xctest(
            args: list[str], **kwargs: object
        ) -> subprocess.CompletedProcess[str]:
            path = Path(args[args.index("-xctestrun") + 1])
            self.assertNotEqual(path, self.source)
            test = plistlib.loads(path.read_bytes())[TARGET]
            self.assertIs(test["UseDestinationArtifacts"], True)
            self.assertEqual(test["TestHostBundleIdentifier"], RUNNER)
            self.assertEqual(test["UITargetAppBundleIdentifier"], APP)
            return subprocess.CompletedProcess(args, 0, stdout)

        self.command.side_effect = run_xctest
        probe.run_settings(
            "device",
            RUN,
            "cycle-radio",
            self.source,
            self.root,
            self.owner,
            deadline=self.deadline,
        )

        self.hash_runner.assert_called_once()
        self.assertEqual(self.hash_runner.call_args.args, (self.runner,))
        self.owner.reset_mock()
        self.hash_runner.call_args.kwargs["require_current"]()
        self.owner.assert_called_once()
        self.assertEqual(self.command.call_args.kwargs["timeout"], 260)
        self.ipc.install_app.assert_called_once_with("device", self.runner, timeout=30)
        self.ipc.launch_app.assert_not_called()
        self.command.assert_called_once()
        args = self.command.call_args.args[0]
        self.assertEqual(args[:2], ["xcodebuild", "test-without-building"])
        self.assertEqual(args[args.index("-destination") + 1], "platform=iOS,id=device")
        self.assertEqual(args[args.index("-parallel-testing-enabled") + 1], "NO")
        self.assertEqual(
            [arg for arg in args if arg.startswith("-only-testing")],
            [f"-only-testing:{TARGET}/{TARGET}/testCycleRadio"],
        )
        self.assertEqual(
            json.loads((self.root / "settings.json").read_text()),
            {
                "action": "cycle-radio",
                "run_id": RUN,
                "runner_sha256": "a" * 64,
                "stages": ["initial-on", "observed-off", "restored-on"],
                "exit": 0,
            },
        )

    def test_late_handoff_blocks_preflight(self) -> None:
        with self.assertRaisesRegex(TimeoutError, "preflight"):
            probe.run_settings(
                "device",
                RUN,
                "cycle-radio",
                self.source,
                self.root,
                self.owner,
                deadline=self.clock + 250,
            )
        probe.preflight.development_signing.assert_not_called()
        self.ipc.install_app.assert_not_called()
        self.command.assert_not_called()

    def test_install_cannot_consume_the_restoration_budget(self) -> None:
        def slow_install(*args, **kwargs):
            self.clock += 6

        self.ipc.install_app.side_effect = slow_install
        with self.assertRaisesRegex(TimeoutError, "XCTest restoration"):
            probe.run_settings(
                "device",
                RUN,
                "cycle-radio",
                self.source,
                self.root,
                self.owner,
                deadline=self.clock + 265,
            )
        self.ipc.install_app.assert_called_once_with("device", self.runner, timeout=5)
        self.command.assert_not_called()

    def test_owner_loss_after_install_blocks_xctest(self) -> None:
        def lose_owner(*args, **kwargs):
            self.owner.side_effect = RuntimeError("lease lost")

        self.ipc.install_app.side_effect = lose_owner
        with self.assertRaisesRegex(RuntimeError, "lease lost"):
            probe.run_settings(
                "device",
                RUN,
                "cycle-permission",
                self.source,
                self.root,
                self.owner,
                deadline=self.deadline,
            )
        self.command.assert_not_called()

    def test_late_preflight_never_installs(self) -> None:
        def slow_hash(*args, **kwargs):
            self.clock = self.deadline
            kwargs["require_current"]()

        self.hash_runner.side_effect = slow_hash
        with self.assertRaises(TimeoutError):
            probe.run_settings(
                "device",
                RUN,
                "cycle-radio",
                self.source,
                self.root,
                self.owner,
                deadline=self.deadline,
            )
        self.ipc.install_app.assert_not_called()
        self.command.assert_not_called()

    def test_zero_exit_cannot_replace_missing_cycle_stages(self) -> None:
        stages = ["initial-on", "observed-off", "restored-on"]
        for missing in stages:
            with self.subTest(missing=missing):
                output = self.root / missing
                output.mkdir()
                observed = [stage for stage in stages if stage != missing]
                stdout = "\n".join(
                    f"BLENG_SETTING {RUN} cycle-permission {stage}"
                    for stage in observed
                )
                self.command.return_value = subprocess.CompletedProcess([], 0, stdout)
                with self.assertRaisesRegex(
                    RuntimeError, "Settings cycle-permission exit=0"
                ):
                    probe.run_settings(
                        "device",
                        RUN,
                        "cycle-permission",
                        self.source,
                        output,
                        self.owner,
                        deadline=self.deadline,
                    )
                receipt = json.loads((output / "settings.json").read_text())
                self.assertEqual(receipt["stages"], observed)
