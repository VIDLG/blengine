"""Build-only boundaries for the formal RN host and its native contract tests."""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from builtins import BaseExceptionGroup, ExceptionGroup
from contextlib import ExitStack
from pathlib import Path
from typing import Any
from unittest.mock import patch

from tools.react_native import ios_consumer as consumer
from tools.react_native import ios_pod_preparation, ios_pod_refresh

IOS_ROOT = (
    Path(__file__).resolve().parents[3] / "tests/consumers/react-native-bleng/ios"
)


class BlengIOSConsumerTests(unittest.TestCase):
    def setUp(self) -> None:
        self.stack = ExitStack()
        self.addCleanup(self.stack.close)
        self.root = Path(self.stack.enter_context(tempfile.TemporaryDirectory()))
        host = self.root / "formal host"
        ios = host / "ios"
        paths = {
            "ROOT": self.root,
            "HOST_ROOT": host,
            "IOS_ROOT": ios,
            "FORMAL_PACKAGE_ROOT": host / "node_modules/@blengine/react-native-bleng",
            "RN_STAGED_ROOT": self.root / "staged combined",
            "STAGING_ROOT_FOR_PODS": "../../staged combined",
            "XCODE_ENV_LOCAL": ios / ".xcode.env.local",
            "HOST_PROJECT": ios / "BleHubBlengHost.xcodeproj/project.pbxproj",
            "WORKSPACE": ios / "BleHubBlengHost.xcworkspace",
            "HOST_DERIVED_DATA": ios / "build/simulator-derived",
            "NATIVE_TEST_SOURCE": ios
            / "BleHubBlengHostNativeTests/BleHubBlengHostNativeTests.swift",
            "RN_CLI": host / "node_modules/react-native/cli.js",
            "POD_RECEIPT": self.root / "preparation/receipt.json",
            "BUILD_LOCK": self.root / "locks/build.lock",
            "POD_LOG": self.root / "logs/pod-install.log",
            "HOST_LOG": self.root / "logs/native-test-build.log",
        }
        paths["FORMAL_PODSPEC"] = (
            paths["FORMAL_PACKAGE_ROOT"] / "BlengReactNative.podspec"
        )
        for name, value in paths.items():
            self.stack.enter_context(patch.object(consumer, name, value))
        self.stack.enter_context(
            patch.object(consumer.platform, "system", return_value="Darwin")
        )
        self.stack.enter_context(
            patch.object(consumer.shutil, "which", side_effect=lambda name: name)
        )
        for path in (
            consumer.HOST_PROJECT,
            consumer.NATIVE_TEST_SOURCE,
            consumer.RN_CLI,
            host / "metro.config.js",
            host / "babel.config.js",
            consumer.FORMAL_PODSPEC,
            consumer.FORMAL_PACKAGE_ROOT / "src/index.ts",
            ios / "Podfile",
            ios / "BleHubBlengHost/AppDelegate.swift",
            ios / "BleHubBlengHost/FormalReactNativeDelegate.h",
            ios / "BleHubBlengHost/FormalReactNativeDelegate.mm",
            ios / "BleHubBlengHost/BleHubBlengHost-Bridging-Header.h",
            ios / "BleHubBlengHostNativeTests/BlengBridgeHarness.h",
            ios / "BleHubBlengHostNativeTests/BlengBridgeHarness.mm",
        ):
            self.put(path)
        for name in ("NativeBlengBridge.h", "NativeBlengBridge.mm"):
            self.put(consumer.FORMAL_PACKAGE_ROOT / "ios" / name)
        for relative in consumer.STAGED_FILES:
            self.put(consumer.RN_STAGED_ROOT / relative)
        self.spec: Any = {
            "dependencies": {"BlengFfi": []},
            "source_files": ["ios/NativeBlengBridge.h", "ios/NativeBlengBridge.mm"],
        }
        self.installed_podspec = (
            ios / "Pods/Local Podspecs/BlengReactNative.podspec.json"
        )
        self.put(self.installed_podspec, json.dumps(self.spec))
        self.preparation = self.stack.enter_context(
            patch.object(consumer, "_prepare_pods", side_effect=self.prepare_pods)
        )
        self.calls: list[tuple[list[str], dict[str, Any]]] = []
        self.fail: str | None = None
        self.omit: str | None = None
        self.run = self.stack.enter_context(
            patch.object(consumer.subprocess, "run", side_effect=self.subprocess_run)
        )

    @staticmethod
    def put(path: Path, text: str = "fixture\n") -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def prepare_pods(
        self,
        *,
        refresh_pods: bool,
        environment: dict[str, str],
        allow_podfile_change: bool = False,
    ) -> None:
        if self.omit != "workspace":
            consumer.WORKSPACE.mkdir(parents=True, exist_ok=True)

    def subprocess_run(
        self, command: list[str], **kwargs: Any
    ) -> subprocess.CompletedProcess[str]:
        self.calls.append((command, kwargs))
        output = kwargs["stdout"]
        output.write("build output\n")
        if self.fail and self.fail in command:
            output.write("exact compiler diagnostic\n")
            return subprocess.CompletedProcess(command, 42)
        if "build-for-testing" in command:
            products = (
                consumer.HOST_DERIVED_DATA / "Build/Products/Debug-iphonesimulator"
            )
            if self.omit != "host-app":
                self.put(products / "BleHubBlengHost.app/BleHubBlengHost")
            if self.omit != "native-test":
                self.put(
                    products
                    / "BleHubBlengHostNativeTests.xctest/BleHubBlengHostNativeTests"
                )
        return subprocess.CompletedProcess(command, 0)

    def test_admission_rejects_before_any_subprocess(self) -> None:
        with (
            patch.object(consumer.platform, "system", return_value="Linux"),
            self.assertRaisesRegex(consumer.BlengIOSConsumerError, "macOS"),
        ):
            consumer.build()
        for missing, message in (
            (
                consumer.RN_STAGED_ROOT / "BlengFfi/Sources/BlengFfi/bleng_ffi.swift",
                "stage-apple-bleng",
            ),
            (consumer.FORMAL_PODSPEC, "formal-host-install"),
            (
                consumer.FORMAL_PACKAGE_ROOT / "ios/NativeBlengBridge.mm",
                "formal-host-install",
            ),
            (consumer.RN_CLI, "formal-host-install"),
            (consumer.FORMAL_PACKAGE_ROOT / "src/index.ts", "formal-host-install"),
            (consumer.HOST_PROJECT, "native contract"),
            (consumer.NATIVE_TEST_SOURCE, "native contract"),
            (
                consumer.IOS_ROOT / "BleHubBlengHostNativeTests/BlengBridgeHarness.mm",
                "native contract",
            ),
            (consumer.HOST_ROOT / "metro.config.js", "native contract"),
            (consumer.HOST_ROOT / "babel.config.js", "native contract"),
        ):
            with self.subTest(missing=missing):
                contents = missing.read_text(encoding="utf-8")
                missing.unlink()
                try:
                    with self.assertRaisesRegex(
                        consumer.BlengIOSConsumerError, message
                    ):
                        consumer.build()
                finally:
                    self.put(missing, contents)
        self.run.assert_not_called()

    def test_missing_node_is_rejected_before_any_subprocess(self) -> None:
        with (
            patch.object(consumer.shutil, "which", return_value=None),
            self.assertRaisesRegex(consumer.BlengIOSConsumerError, "node"),
        ):
            consumer.build()
        self.run.assert_not_called()
        self.preparation.assert_not_called()

    def test_installed_podspec_requires_the_image_and_the_bridge_sources(self) -> None:
        for spec, message in (
            (
                {"source_files": self.spec["source_files"]},
                "production image dependency",
            ),
            (
                {
                    "dependencies": {"BlengFfi": []},
                    "source_files": ["ios/Other.swift"],
                },
                "NativeBlengBridge",
            ),
        ):
            with self.subTest(spec=spec):
                self.put(self.installed_podspec, json.dumps(spec))
                with self.assertRaisesRegex(consumer.BlengIOSConsumerError, message):
                    consumer.validate_formal_podspec()
        self.put(self.installed_podspec, json.dumps(self.spec))
        consumer.validate_formal_podspec()

    def test_build_prepares_pods_then_builds_only_the_native_contract(self) -> None:
        consumer.build()
        self.preparation.assert_called_once()
        self.assertEqual(len(self.calls), 1)
        command, kwargs = self.calls[0]
        self.assertIn("xcodebuild", command)
        self.assertIn("build-for-testing", command)
        self.assertIn("-only-testing:BleHubBlengHostNativeTests", command)
        self.assertEqual(kwargs["stdout"].name, str(consumer.HOST_LOG))

    def test_missing_host_or_test_binary_is_rejected(self) -> None:
        for omit, message in (
            ("host-app", "BleHubBlengHost"),
            ("native-test", "BleHubBlengHostNativeTests"),
        ):
            with self.subTest(omit=omit):
                self.calls.clear()
                self.omit = omit
                shutil.rmtree(consumer.HOST_DERIVED_DATA, ignore_errors=True)
                with self.assertRaisesRegex(consumer.BlengIOSConsumerError, message):
                    consumer.build()

    def test_failure_keeps_the_log_and_detail(self) -> None:
        self.fail = "xcodebuild"
        with self.assertRaises(consumer.BlengIOSConsumerError) as caught:
            consumer.build()
        self.assertIn(str(consumer.HOST_LOG), str(caught.exception))
        self.assertIn("exact compiler diagnostic", str(caught.exception))
        self.assertEqual(len(self.calls), 1)


class BlengIOSPodfileGuardTests(unittest.TestCase):
    ruby: str
    PODFILE = IOS_ROOT / "Podfile"
    RUBY_STUB = r"""
$react_native_configured = false
$events = []

module Pod
  module Executable
    def self.execute_command(command, arguments)
      raise "unexpected command" unless command == "node"
      $events << "resolve"
      "/stub/react_native_pods.rb"
    end
  end

  class Config
    def self.instance
      new
    end

    def installation_root
      "/stub/ios"
    end
  end
end

module ReactNativeDependenciesUtils
  def self.build_react_native_deps_from_source
    raise "dependencies checked before use_react_native!" unless $react_native_configured
    $events << "deps-check"
    ENV.fetch("STUB_DEPS_SOURCE") == "1"
  end
end

module ReactNativeCoreUtils
  def self.build_rncore_from_source
    raise "core checked before use_react_native!" unless $react_native_configured
    $events << "core-check"
    ENV.fetch("STUB_CORE_SOURCE") == "1"
  end
end

class StubPodfile
  def require(path)
    raise "unexpected require" unless path == "/stub/react_native_pods.rb"
    $events << "require-stub"
    false
  end

  def platform(name, version)
    raise "unexpected platform" unless name == :ios
  end

  def prepare_react_native_project!
  end

  def target(name)
    $events << name
    yield
  end

  def use_native_modules!
    { :reactNativePath => "/stub/react-native" }
  end

  def pod(name, **options)
  end

  def use_react_native!(**options)
    $react_native_configured = true
    $events << "use-react-native"
  end

  def post_install
    $events << "post-install"
    yield Object.new
  end

  def react_native_post_install(installer, path, **options)
    $events << "react-native-post-install"
  end

  def inherit!(mode)
    raise "unexpected inheritance" unless [:complete, :search_paths].include?(mode)
    $events << "inherit-#{mode}"
  end
end

path = ARGV.fetch(0)
StubPodfile.new.instance_eval(File.read(path), path, 1)
raise "RN setup not reached" unless $react_native_configured
raise "require not stubbed exactly once" unless $events.count("require-stub") == 1
raise "native test target not evaluated" unless $events.include?("BleHubBlengHostNativeTests")
# The bundle links the bridge pod and the image only; it never inherits the App's codegen provider.
raise "native target must inherit search paths only" unless $events.include?("inherit-search_paths")
raise "post-install not evaluated" unless $events.include?("react-native-post-install")
puts "podfile-evaluated"
puts $events.join(",")
"""

    @classmethod
    def setUpClass(cls) -> None:
        ruby = shutil.which("ruby")
        if ruby is None:
            raise unittest.SkipTest(
                "Ruby is unavailable for the stubbed Podfile regression"
            )
        cls.ruby = ruby

    def evaluate_podfile(
        self,
        *,
        deps_mode: str,
        core_mode: str,
        deps_source: bool,
        core_source: bool,
    ) -> subprocess.CompletedProcess[str]:
        # A clean environment excludes Ruby startup hooks and developer Pod flags.
        return subprocess.run(
            [self.ruby, "--disable-gems", "-e", self.RUBY_STUB, str(self.PODFILE)],
            cwd=self.PODFILE.parent,
            env={
                "PATH": os.defpath,
                "RCT_USE_RN_DEP": deps_mode,
                "RCT_USE_PREBUILT_RNCORE": core_mode,
                "STUB_DEPS_SOURCE": "1" if deps_source else "0",
                "STUB_CORE_SOURCE": "1" if core_source else "0",
            },
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            check=False,
            timeout=10,
        )

    def test_podfile_rejects_requested_prebuilt_dependencies_source_fallback(
        self,
    ) -> None:
        result = self.evaluate_podfile(
            deps_mode="1", core_mode="1", deps_source=True, core_source=False
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Requested prebuilt RN dependencies unavailable", result.stderr)
        self.assertIn("no source fallback", result.stderr)
        self.assertNotIn("podfile-evaluated", result.stdout)

    def test_podfile_rejects_requested_prebuilt_core_source_fallback(self) -> None:
        result = self.evaluate_podfile(
            deps_mode="1", core_mode="1", deps_source=False, core_source=True
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Requested prebuilt RN core unavailable", result.stderr)
        self.assertIn("no source fallback", result.stderr)
        self.assertNotIn("podfile-evaluated", result.stdout)

    def test_podfile_allows_explicit_source_modes_including_mixed_modes(self) -> None:
        for deps_mode, core_mode in (("0", "0"), ("0", "1"), ("1", "0")):
            with self.subTest(deps_mode=deps_mode, core_mode=core_mode):
                result = self.evaluate_podfile(
                    deps_mode=deps_mode,
                    core_mode=core_mode,
                    deps_source=deps_mode == "0",
                    core_source=core_mode == "0",
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn("podfile-evaluated", result.stdout)
                self.assertEqual("deps-check" in result.stdout, deps_mode == "1")
                self.assertEqual("core-check" in result.stdout, core_mode == "1")

    def test_podfile_allows_successful_requested_prebuilt_modes(self) -> None:
        result = self.evaluate_podfile(
            deps_mode="1", core_mode="1", deps_source=False, core_source=False
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("podfile-evaluated", result.stdout)
        self.assertIn("deps-check", result.stdout)
        self.assertIn("core-check", result.stdout)


class BlengIOSBuildLockTests(unittest.TestCase):
    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.lock = self.root / "owner/build.lock"
        patcher = patch.object(consumer, "BUILD_LOCK", self.lock)
        patcher.start()
        self.addCleanup(patcher.stop)

    def assert_child_lock_status(self, expected: int) -> None:
        probe = (
            "import fcntl, sys\n"
            "with open(sys.argv[1], 'a') as stream:\n"
            "    try:\n"
            "        fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)\n"
            "    except BlockingIOError:\n"
            "        sys.exit(23)\n"
        )
        result = subprocess.run(
            [sys.executable, "-c", probe, str(self.lock)],
            cwd=self.root,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            check=False,
            timeout=5,
        )
        self.assertEqual(result.returncode, expected, result.stderr)

    def test_real_build_lock_rejects_contention_and_releases_after_success(
        self,
    ) -> None:
        with consumer._build_lock():
            self.assert_child_lock_status(23)
            inode = self.lock.stat().st_ino
            with (
                self.assertRaisesRegex(
                    consumer.BlengIOSConsumerError, "already active"
                ),
                consumer._build_lock(),
            ):
                self.fail("contending owner acquired the build lock")
            self.assert_child_lock_status(23)
        self.assert_child_lock_status(0)
        with consumer._build_lock():
            self.assertEqual(self.lock.stat().st_ino, inode)
            self.assert_child_lock_status(23)
        self.assert_child_lock_status(0)

    def test_real_build_lock_releases_after_failure_without_replacing_lock_file(
        self,
    ) -> None:
        self.lock.parent.mkdir(parents=True)
        self.lock.write_text("existing lock file\n", encoding="utf-8")
        inode = self.lock.stat().st_ino
        with (
            self.assertRaisesRegex(RuntimeError, "owned build failed"),
            consumer._build_lock(),
        ):
            self.assert_child_lock_status(23)
            raise RuntimeError("owned build failed")
        self.assert_child_lock_status(0)
        with consumer._build_lock():
            self.assertEqual(self.lock.stat().st_ino, inode)
            self.assert_child_lock_status(23)
        self.assert_child_lock_status(0)
        self.assertEqual(self.lock.read_text(encoding="utf-8"), "existing lock file\n")


class BlengIOSPodPreparationTests(unittest.TestCase):
    def setUp(self) -> None:
        self.stack = ExitStack()
        self.addCleanup(self.stack.close)
        self.root = Path(self.stack.enter_context(tempfile.TemporaryDirectory()))
        for name, path in {
            "HOST_ROOT": self.root / "formal host",
            "IOS_ROOT": self.root / "formal host/ios",
            "RN_STAGED_ROOT": self.root / "staged combined",
            "POD_RECEIPT": self.root / "preparation/receipt.json",
            "POD_LOG": self.root / "logs/pod-install.log",
        }.items():
            self.stack.enter_context(patch.object(consumer, name, path))
        self.environment = {"PATH": "/fixture/bin", "USE_HERMES": "1"}
        self.selected_environment = dict(self.environment, GEM_HOME="/fixture/gems")
        self.transport_environment = dict(
            self.selected_environment, CURL_HOME="/fixture/curl"
        )
        self.pod = str(self.root / "toolchain/pod")
        self.ruby = str(self.root / "toolchain/ruby")
        self.select_toolchain = consumer._pod_toolchain
        self.toolchain = self.stack.enter_context(
            patch.object(
                consumer,
                "_pod_toolchain",
                return_value=(self.pod, self.ruby, self.selected_environment),
            )
        )
        self.begin = self.stack.enter_context(
            patch.object(
                ios_pod_preparation, "begin_preparation", return_value={"before": True}
            )
        )
        self.seal = self.stack.enter_context(
            patch.object(ios_pod_preparation, "seal_preparation")
        )
        self.verify = self.stack.enter_context(
            patch.object(ios_pod_preparation, "verify_preparation")
        )
        self.curl = self.stack.enter_context(
            patch.object(ios_pod_refresh, "curl_environment")
        )
        self.curl.return_value.__enter__.return_value = self.transport_environment
        self.logged = self.stack.enter_context(
            patch.object(ios_pod_refresh, "run_logged")
        )
        self.snapshot = self.stack.enter_context(
            patch.object(
                ios_pod_refresh, "run_snapshot", return_value='{"snapshot": true}'
            )
        )
        self.run = self.stack.enter_context(
            patch.object(
                consumer.subprocess,
                "run",
                side_effect=AssertionError("unexpected subprocess"),
            )
        )

    def assert_preparation_context(self, kwargs: dict[str, Any]) -> None:
        self.assertEqual(kwargs["ios_root"], consumer.IOS_ROOT)
        self.assertEqual(kwargs["host_root"], consumer.HOST_ROOT)
        self.assertEqual(kwargs["staging_root"], consumer.RN_STAGED_ROOT)
        self.assertEqual(kwargs["environment"], self.selected_environment)
        callback = kwargs["run"]
        command = ["ruby", "helper.rb", "installed"]
        self.assertEqual(
            callback(command, cwd=consumer.IOS_ROOT, timeout=120),
            '{"snapshot": true}',
        )
        self.assertEqual(command, ["ruby", "helper.rb", "installed"])
        self.snapshot.assert_called_with(
            [self.ruby, "helper.rb", "installed"],
            cwd=consumer.IOS_ROOT,
            timeout=120,
            environment=self.selected_environment,
        )

    def test_direct_pod_shebang_selects_same_absolute_ruby_without_execution(
        self,
    ) -> None:
        pod = self.root / "bin/pod"
        ruby = self.root / "ruby/bin/ruby"
        ruby.parent.mkdir(parents=True)
        ruby.write_text("#!/bin/sh\nexit 99\n", encoding="utf-8")
        ruby.chmod(0o755)
        pod.parent.mkdir(parents=True)
        pod.write_text(f"#!{ruby}\n# fixture gem launcher\n", encoding="utf-8")
        pod.chmod(0o755)
        original = dict(self.environment)
        with patch.object(consumer.shutil, "which", return_value=str(pod)):
            selected_pod, selected_ruby, environment = self.select_toolchain(
                self.environment
            )
        self.assertEqual(Path(selected_pod), pod.resolve())
        self.assertEqual(Path(selected_ruby), ruby.resolve())
        self.assertEqual(environment, original)
        self.assertEqual(self.environment, original)
        self.run.assert_not_called()
        self.snapshot.assert_not_called()

    def test_env_ruby_shebang_resolves_ruby_using_effective_path_without_execution(
        self,
    ) -> None:
        pod = self.root / "bin/pod"
        ruby = self.root / "selected ruby/bin/ruby"
        pod.parent.mkdir(parents=True)
        pod.write_text(
            "#!/usr/bin/env ruby\n# fixture gem launcher\n", encoding="utf-8"
        )
        pod.chmod(0o755)
        ruby.parent.mkdir(parents=True)
        ruby.write_text("#!/bin/sh\nexit 99\n", encoding="utf-8")
        ruby.chmod(0o755)
        effective = dict(self.environment, PATH=str(ruby.parent))
        original = dict(effective)
        with patch.object(consumer, "_require_executable", return_value=str(pod)):
            selected_pod, selected_ruby, environment = self.select_toolchain(effective)
        self.assertEqual(Path(selected_pod), pod.resolve())
        self.assertEqual(Path(selected_ruby), ruby.resolve())
        self.assertEqual(environment, original)
        self.assertEqual(effective, original)
        self.run.assert_not_called()
        self.snapshot.assert_not_called()

    def test_exact_homebrew_wrapper_selects_inner_ruby_and_gem_home_without_execution(
        self,
    ) -> None:
        pod = self.root / "homebrew/bin/pod"
        gem_home = self.root / "homebrew Cellar/cocoapods/1.16.2/libexec"
        script = gem_home / "bin/pod"
        ruby = self.root / "homebrew/opt/ruby/bin/ruby"
        for path in (pod, script, ruby):
            path.parent.mkdir(parents=True, exist_ok=True)
        ruby.write_text("#!/bin/sh\nexit 99\n", encoding="utf-8")
        script.write_text(f"#!{ruby}\n# fixture gem launcher\n", encoding="utf-8")
        pod.write_text(
            f'#!/bin/bash\nGEM_HOME="{gem_home}" exec "{script}"  "$@"\n',
            encoding="utf-8",
        )
        for path in (pod, script, ruby):
            path.chmod(0o755)
        effective = dict(
            self.environment, GEM_HOME="/prior/gems", GEM_PATH="/prior/gem-path"
        )
        original = dict(effective)
        with patch.object(consumer, "_require_executable", return_value=str(pod)):
            selected_pod, selected_ruby, environment = self.select_toolchain(effective)
        self.assertEqual(Path(selected_pod), pod.resolve())
        self.assertEqual(Path(selected_ruby), ruby.resolve())
        self.assertEqual(environment, dict(original, GEM_HOME=str(gem_home)))
        self.assertEqual(effective, original)
        self.run.assert_not_called()
        self.snapshot.assert_not_called()

    def test_unsupported_or_missing_pod_ruby_is_rejected_without_execution(
        self,
    ) -> None:
        pod = self.root / "bin/pod"
        pod.parent.mkdir(parents=True)
        for launcher in (
            "#!/usr/bin/env -S ruby\n",
            f"#!{self.root / 'missing/bin/ruby'}\n",
            "#!/bin/sh\nexec arbitrary-wrapper\n",
            '#!/bin/bash\nGEM_HOME="/some/gems" exec "/some/pod" "$@"\n',
            '#!/bin/bash\nGEM_HOME="/some/gems" exec "/some/pod"  "$@"\necho extra\n',
        ):
            with self.subTest(launcher=launcher):
                pod.write_text(launcher, encoding="utf-8")
                pod.chmod(0o755)
                with (
                    patch.object(consumer.shutil, "which", return_value=str(pod)),
                    self.assertRaises(consumer.BlengIOSConsumerError),
                ):
                    self.select_toolchain(self.environment)
                self.run.assert_not_called()
                self.snapshot.assert_not_called()

    def test_ordinary_preparation_verifies_only_and_uses_selected_ruby_for_snapshot(
        self,
    ) -> None:
        original = dict(self.environment)
        consumer._prepare_pods(refresh_pods=False, environment=self.environment)
        self.toolchain.assert_called_once_with(self.environment)
        self.verify.assert_called_once()
        self.assertEqual(self.verify.call_args.args, (consumer.POD_RECEIPT,))
        self.assert_preparation_context(self.verify.call_args.kwargs)
        self.begin.assert_not_called()
        self.curl.assert_not_called()
        self.logged.assert_not_called()
        self.seal.assert_not_called()
        self.run.assert_not_called()
        self.assertEqual(self.environment, original)
        self.assertFalse(consumer.POD_LOG.parent.exists())

    def test_explicit_refresh_orders_invalidation_install_and_seal_with_unique_logs(
        self,
    ) -> None:
        events: list[str] = []
        self.begin.side_effect = lambda *args, **kwargs: (
            events.append("begin") or {"before": True}
        )
        self.curl.return_value.__enter__.side_effect = lambda: (
            events.append("enter") or self.transport_environment
        )
        self.curl.return_value.__exit__.side_effect = lambda *args: events.append(
            "exit"
        )
        logs: list[Path] = []

        def install(command: list[str], **kwargs: Any) -> None:
            events.append("install")
            self.assertEqual(
                command,
                [
                    self.pod,
                    "install",
                    "--no-repo-update",
                    "--clean-install",
                    "--deployment",
                ],
            )
            self.assertEqual(kwargs["cwd"], consumer.IOS_ROOT)
            self.assertEqual(kwargs["environment"], self.transport_environment)
            self.assertGreater(kwargs["timeout"], 0)
            log = kwargs["log_path"]
            self.assertEqual(log.parent.parent, consumer.POD_LOG.parent)
            self.assertTrue(log.parent.is_dir())
            self.assertEqual(log.parent.stat().st_mode & 0o777, 0o700)
            self.assertNotIn(log.parent, [previous.parent for previous in logs])
            self.assertEqual(log.name, consumer.POD_LOG.name)
            self.assertNotEqual(log, consumer.POD_LOG)
            self.assertNotIn(log, logs)
            self.assertFalse(log.exists())
            self.assertEqual(list(log.parent.iterdir()), [])
            log.write_text("refresh output\n", encoding="utf-8")
            logs.append(log)

        self.logged.side_effect = install
        self.seal.side_effect = lambda *args, **kwargs: events.append("seal")
        consumer.POD_LOG.parent.mkdir(parents=True)
        consumer.POD_LOG.write_text("previous log\n", encoding="utf-8")
        for _ in range(2):
            events.clear()
            consumer._prepare_pods(refresh_pods=True, environment=self.environment)
            self.assertEqual(events[0], "begin")
            self.assertLess(events.index("begin"), events.index("enter"))
            self.assertLess(events.index("enter"), events.index("install"))
            self.assertLess(events.index("install"), events.index("exit"))
            self.assertLess(events.index("install"), events.index("seal"))
            self.assertEqual(events.count("seal"), 1)
            self.assertEqual(self.begin.call_args.args, (consumer.POD_RECEIPT,))
            self.assert_preparation_context(self.begin.call_args.kwargs)
            self.assertEqual(self.seal.call_args.args, (consumer.POD_RECEIPT,))
            self.assertEqual(self.seal.call_args.kwargs["before"], {"before": True})
            self.assertIs(self.seal.call_args.kwargs["refresh_succeeded"], True)
            self.assert_preparation_context(self.seal.call_args.kwargs)
            self.curl.assert_called_with(self.selected_environment)
        self.assertEqual(len(logs), 2)
        self.assertEqual(consumer.POD_LOG.read_text(encoding="utf-8"), "previous log\n")
        for log in logs:
            self.assertEqual(log.read_text(encoding="utf-8"), "refresh output\n")
        self.verify.assert_not_called()
        self.run.assert_not_called()

    def test_stale_or_missing_receipt_never_falls_back_to_refresh(self) -> None:
        for reason in ("missing receipt", "stale preparation"):
            with self.subTest(reason=reason):
                self.verify.side_effect = ios_pod_preparation.PodPreparationError(
                    reason
                )
                with self.assertRaises(consumer.BlengIOSConsumerError):
                    consumer._prepare_pods(
                        refresh_pods=False, environment=self.environment
                    )
                self.begin.assert_not_called()
                self.curl.assert_not_called()
                self.logged.assert_not_called()
                self.seal.assert_not_called()
                self.run.assert_not_called()

    def test_grouped_refresh_failure_preserves_deadline_cleanup_and_cause_without_sealing(
        self,
    ) -> None:
        deadline = ios_pod_refresh.PodRefreshError("refresh process deadline exceeded")
        cleanup = ios_pod_refresh.PodRefreshError("owned refresh group cleanup failed")
        failure = ExceptionGroup("refresh and cleanup failed", [deadline, cleanup])
        self.logged.side_effect = failure

        with self.assertRaises(consumer.BlengIOSConsumerError) as caught:
            consumer._prepare_pods(refresh_pods=True, environment=self.environment)

        self.assertIn(str(deadline), str(caught.exception))
        self.assertIn(str(cleanup), str(caught.exception))
        self.assertIs(caught.exception.__cause__, failure)
        self.begin.assert_called_once()
        self.logged.assert_called_once()
        self.curl.return_value.__exit__.assert_called_once()
        self.assertIs(self.curl.return_value.__exit__.call_args.args[1], failure)
        self.seal.assert_not_called()
        self.verify.assert_not_called()
        self.run.assert_not_called()

    def test_grouped_keyboard_interrupt_propagates_without_sealing(self) -> None:
        interrupted = KeyboardInterrupt("refresh interrupted")
        cleanup = ios_pod_refresh.PodRefreshError("owned refresh group cleanup failed")
        failure = BaseExceptionGroup(
            "refresh and cleanup failed", [interrupted, cleanup]
        )
        self.logged.side_effect = failure

        with self.assertRaises(BaseExceptionGroup) as caught:
            consumer._prepare_pods(refresh_pods=True, environment=self.environment)

        self.assertIs(caught.exception, failure)
        self.assertIs(caught.exception.exceptions[0], interrupted)
        self.assertIs(caught.exception.exceptions[1], cleanup)
        self.begin.assert_called_once()
        self.logged.assert_called_once()
        self.curl.return_value.__exit__.assert_called_once()
        self.assertIs(self.curl.return_value.__exit__.call_args.args[1], failure)
        self.seal.assert_not_called()
        self.verify.assert_not_called()
        self.run.assert_not_called()

    def test_failed_refresh_does_not_seal_retry_or_adopt_existing_preparation(
        self,
    ) -> None:
        for step in ("begin", "transport", "install", "seal"):
            with self.subTest(step=step):
                for mocked in (
                    self.begin,
                    self.curl,
                    self.logged,
                    self.seal,
                    self.verify,
                ):
                    mocked.reset_mock(side_effect=True)
                self.curl.return_value.__enter__.side_effect = None
                failure = ios_pod_preparation.PodPreparationError("refresh failed")
                if step == "begin":
                    self.begin.side_effect = failure
                elif step == "transport":
                    self.curl.return_value.__enter__.side_effect = (
                        ios_pod_refresh.PodRefreshError("transport failed")
                    )
                elif step == "install":
                    self.logged.side_effect = ios_pod_refresh.PodRefreshError(
                        "install failed"
                    )
                else:
                    self.seal.side_effect = failure
                with self.assertRaises(consumer.BlengIOSConsumerError):
                    consumer._prepare_pods(
                        refresh_pods=True, environment=self.environment
                    )
                self.begin.assert_called_once()
                self.verify.assert_not_called()
                self.run.assert_not_called()
                if step in ("begin", "transport"):
                    self.logged.assert_not_called()
                else:
                    self.logged.assert_called_once()
                    self.curl.return_value.__exit__.assert_called_once()
                if step != "seal":
                    self.seal.assert_not_called()
                else:
                    self.seal.assert_called_once()


class DeviceSigningBundleIdTests(unittest.TestCase):
    """A device build names itself from the profile it signs with, not from a convention.

    A provisioning profile authorises a pattern. Treating `<team>.*` as if it were an
    explicit id (or an explicit id as if it needed a suffix) produces a bundle the profile
    refuses, and the failure would surface at install time instead of here.
    """

    def test_a_team_wildcard_is_extended_with_the_apps_own_suffix(self) -> None:
        self.assertEqual(
            consumer.signed_bundle_id({"application_identifier": "FWVYQ287W5.*"}),
            f"FWVYQ287W5.{consumer.DEVICE_BUNDLE_SUFFIX}",
        )

    def test_an_explicit_identifier_is_used_exactly(self) -> None:
        self.assertEqual(
            consumer.signed_bundle_id(
                {"application_identifier": "dev.blengine.reactnative.host"}
            ),
            "dev.blengine.reactnative.host",
        )

    def test_a_nested_wildcard_is_also_extended(self) -> None:
        self.assertEqual(
            consumer.signed_bundle_id({"application_identifier": "dev.blehub.*"}),
            f"dev.blehub.{consumer.DEVICE_BUNDLE_SUFFIX}",
        )


class XcodeNodeBinaryTests(unittest.TestCase):
    """`ios/.xcode.env.local` is git-ignored and survives a move of the checkout."""

    def test_a_stale_node_path_is_replaced_by_the_resolved_one(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / ".xcode.env.local"
            path.write_text(
                "export NODE_BINARY=/old/checkout/.pixi/envs/apple-ci/bin/node\n",
                encoding="utf-8",
            )
            consumer._write_xcode_node_binary("/current/node", path=path)
            self.assertEqual(
                path.read_text(encoding="utf-8"),
                "export NODE_BINARY=/current/node\n",
            )

    def test_a_matching_file_is_left_alone(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / ".xcode.env.local"
            consumer._write_xcode_node_binary("/current/node", path=path)
            before = path.stat().st_mtime_ns
            consumer._write_xcode_node_binary("/current/node", path=path)
            self.assertEqual(path.stat().st_mtime_ns, before)
            self.assertEqual(
                path.read_text(encoding="utf-8"),
                "export NODE_BINARY=/current/node\n",
            )


if __name__ == "__main__":
    unittest.main()
