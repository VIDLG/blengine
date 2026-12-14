"""Protect RN recipe arguments via Just dry-runs; never invoke SDKs or devices."""

from __future__ import annotations

import subprocess
import sys
import unittest

from tools.tests.support.recipes import ROOT, dry_run


class RecipeWiringTests(unittest.TestCase):
    def test_formal_checks_and_build_do_not_implicitly_install_dependencies(
        self,
    ) -> None:
        for recipe, arguments in (
            ("formal-host-check", ()),
            ("formal-host-test", ()),
            ("formal-host-android-build", ("release",)),
        ):
            with self.subTest(recipe=recipe):
                commands = dry_run(recipe, *arguments, include_dependencies=True)
                self.assertFalse(
                    any("ci" in command or "install" in command for command in commands)
                )
                if recipe != "formal-host-test":
                    self.assertIn(["npm", "run", "typecheck"], commands)
                self.assertFalse(
                    any(
                        "devicectl" in command or "adb" in command
                        for command in commands
                    )
                )
        self.assertEqual(
            dry_run("formal-host-install", include_dependencies=True),
            [["npm", "ci", "--ignore-scripts", "--no-audit", "--no-fund"]],
        )

    def test_formal_native_gates_target_only_formal_consumer(self) -> None:
        android = dry_run("formal-host-android-companion-presence", "dry-run-only")
        run = next(
            command
            for command in android
            if "tools.platform.android.run_instrumentation" in command
        )
        self.assertEqual(run[run.index("--serial") + 1], "dry-run-only")
        self.assertEqual(
            run[run.index("--test-class") + 1],
            "dev.blengine.reactnative.host.BlengCompanionPresenceInstrumentedTest",
        )
        self.assertEqual(
            run[run.index("--test-component") + 1],
            "dev.blengine.reactnative.host.test/androidx.test.runner.AndroidJUnitRunner",
        )
        ios_build = dry_run("formal-host-ios-build")
        build = next(
            command
            for command in ios_build
            if "tools.react_native.ios_consumer" in command
        )
        self.assertIn("--no-tty", build)
        self.assertIn("apple-ci", build)
        self.assertNotIn("test-without-building", build)
        ios = dry_run("formal-host-ios-native-test", "dry-run-only")
        run = next(command for command in ios if "xcodebuild" in command)
        self.assertIn("--no-tty", run)
        self.assertIn("test-without-building", run)
        self.assertIn("platform=iOS Simulator,id=dry-run-only", run)
        self.assertIn("-only-testing:BlengHostNativeTests", run)
        self.assertEqual(run[run.index("-collect-test-diagnostics") + 1], "never")
        for command in android + ios_build + ios:
            self.assertFalse(any("react-native-internal" in part for part in command))

    @unittest.skipUnless(
        sys.platform == "darwin",
        "just recipe apple::ios-device-doctor carries [macos]",
    )
    def test_ios_doctor_has_no_hidden_build_or_setup_dependencies(self) -> None:
        for mode, app in (
            ("build-signing", ""),
            ("prebuilt", "path with spaces/Probe.app"),
        ):
            with self.subTest(mode=mode):
                self.assertEqual(
                    dry_run(
                        "ios-device-doctor",
                        mode,
                        app,
                        "",
                        module="apple",
                        include_dependencies=True,
                    ),
                    [
                        [
                            "pixi",
                            "run",
                            "-e",
                            "apple-ci",
                            "python",
                            "-m",
                            "tools.platform.ios.preflight",
                            "--mode",
                            mode,
                            "--app",
                            app,
                            "--device",
                            "",
                            "--xctestrun",
                            "",
                        ]
                    ],
                )

    def test_formal_ios_build_has_one_owner_and_generates_locked_glue_first(
        self,
    ) -> None:
        commands = dry_run("formal-host-ios-build", include_dependencies=True)
        owners = [
            index
            for index, command in enumerate(commands)
            if "tools.react_native.ios_consumer" in command
        ]
        self.assertEqual(len(owners), 1)
        glue = [
            index
            for index, command in enumerate(commands)
            if command
            == ["npm", "--prefix", "integrations/react-native-bleng", "run", "check"]
        ]
        self.assertEqual(len(glue), 1)
        self.assertLess(glue[0], owners[0])
        self.assertFalse(any("devicectl" in command for command in commands))
        self.assertFalse(any("xcodegen" in command for command in commands))
        recipes = (ROOT / "just/react-native/mod.just").read_text(encoding="utf-8")
        for retired in ("bleng-ios-artifact-build", "bleng-ios-nitro-bridge-build"):
            self.assertNotIn(f"\n{retired}:", recipes)
        self.assertNotIn("bleng_ios_artifact_consumer", recipes)

    def test_formal_ios_build_refresh_spm_is_explicit_and_owner_only(self) -> None:
        ordinary = dry_run("formal-host-ios-build", include_dependencies=True)
        self.assertEqual(
            dry_run("formal-host-ios-build", "false", include_dependencies=True),
            ordinary,
        )
        refreshed = dry_run("formal-host-ios-build", "true", include_dependencies=True)
        self.assertEqual(len(refreshed), len(ordinary))
        owners = 0
        for before, after in zip(ordinary, refreshed, strict=True):
            self.assertNotIn("--refresh-spm", before)
            if "tools.react_native.ios_consumer" in before:
                owners += 1
                self.assertEqual(after, [*before, "--refresh-spm"])
            else:
                self.assertEqual(after, before)
        self.assertEqual(owners, 1)
        self.assertFalse(
            any(
                part in {"pod", "install", "ipc", "ruby", "simctl", "devicectl"}
                for command in refreshed
                for part in command
            )
        )
        native = dry_run(
            "formal-host-ios-native-test", "dry-run-only", include_dependencies=True
        )
        self.assertFalse(any("--refresh-spm" in command for command in native))

    def test_formal_ios_build_rejects_invalid_refresh_spm_values_in_dry_run(
        self,
    ) -> None:
        for value in ("TRUE", "False", "1", "yes", "", "--refresh-spm"):
            with (
                self.subTest(value=value),
                self.assertRaises(subprocess.CalledProcessError) as caught,
            ):
                dry_run("formal-host-ios-build", value)
            self.assertIn("refresh_spm", caught.exception.output)

    def test_formal_ios_ui_gate_uses_ui_only_release_scheme(self) -> None:
        commands = dry_run("formal-host-ios-ui-test", "dry-run-only")
        build = next(command for command in commands if "build-for-testing" in command)
        run = next(
            command for command in commands if "test-without-building" in command
        )
        for command in (build, run):
            self.assertIn("BlengHostUISimulator", command)
            self.assertEqual(command[command.index("-configuration") + 1], "Release")
            self.assertIn("CODE_SIGNING_ALLOWED=NO", command)
            self.assertNotIn("ENABLE_TESTABILITY=YES", command)
        self.assertIn("generic/platform=iOS Simulator", build)
        self.assertIn("platform=iOS Simulator,id=dry-run-only", run)
        self.assertEqual(
            [part for part in run if part.startswith("-only-testing:")],
            ["-only-testing:BlengHostUITests"],
        )
        for command in commands:
            self.assertNotIn("-only-testing:BlengHostNativeTests", command)
            self.assertFalse(
                any(
                    part in {"simctl", "devicectl", "install", "launch", "pod"}
                    for part in command
                )
            )
