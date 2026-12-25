"""Single-image boundaries for the formal Android BLEngine package."""

from __future__ import annotations

import json
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

from tools.packaging import android_aar as package
from tools.packaging import android_uniffi as native
from tools.tests.packaging.release_fixtures import (
    EXPECTED_CLASSES,
    MANIFEST,
    SEAM_RULE,
    write_aar,
    write_release_android,
)

# One reviewed contract, one copy. The audit constants live in `android_aar`; this fixture
# used to duplicate them and drifted (it missed `AdoptPlatform` / `AssociateCompanionDevice`, so a
# correct AAR looked broken). The audit's *correctness* against a real AAR is proven by
# `ffi::android-bleng-build`, which inspects the freshly packaged artifact — not by this unit test,
# whose job is the audit's parsing/classification logic.
CENTRAL_METHODS = package.CENTRAL_METHODS
CENTRAL_EXPORTS = {
    "uniffi_bleng_ffi_fn_constructor_central_native_android",
    "uniffi_bleng_ffi_fn_constructor_central_native_apple",
    "uniffi_bleng_ffi_fn_clone_central",
    "uniffi_bleng_ffi_fn_free_central",
    *(f"uniffi_bleng_ffi_fn_method_central_{method}" for method in CENTRAL_METHODS),
}
EXPECTED_EXPORTS = {
    "uniffi_bleng_core_checksum_func_bleng_contract_version",
    "ffi_bleng_core_uniffi_contract_version",
    "ffi_bleng_ffi_uniffi_contract_version",
} | CENTRAL_EXPORTS


def write_bindings(root: Path, symbols: set[str] = EXPECTED_EXPORTS) -> None:
    for component, relative in (
        ("bleng_core", Path("dev/bleng_core/bleng_core.kt")),
        ("bleng_ffi", Path("dev/bleng_ffi/bleng_ffi.kt")),
    ):
        destination = root / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        text = (
            "package dev.bleng_ffi\n"
            if component == "bleng_ffi"
            else "package dev.bleng_core\n"
        )
        text += "".join(
            f"    external fun {symbol}()\n"
            for symbol in sorted(symbols)
            if symbol.startswith((f"uniffi_{component}_", f"ffi_{component}_"))
        )
        destination.write_text(text, encoding="utf-8")


class BlengPackagingTests(unittest.TestCase):
    def test_companion_manifest_requires_optional_feature_and_system_binding(
        self,
    ) -> None:
        package.validate_manifest(MANIFEST)
        for before, after in (
            ('required="false"', 'required="true"'),
            ('exported="true"', 'exported="false"'),
            ("BIND_COMPANION_DEVICE_SERVICE", "OTHER_PERMISSION"),
            ("android.companion.CompanionDeviceService", "wrong.action"),
            ("dev.blengine.bleng.rust.CompanionDeviceService", "wrong.service"),
            (
                "<application>",
                '<uses-permission android:name="android.permission.REQUEST_OBSERVE_COMPANION_DEVICE_PRESENCE"/><application>',
            ),
        ):
            with (
                self.subTest(before=before),
                self.assertRaisesRegex(RuntimeError, "manifest"),
            ):
                package.validate_manifest(MANIFEST.replace(before, after))

    def test_aar_rejects_generated_classes_jna_and_extra_payloads(self) -> None:
        with (
            tempfile.TemporaryDirectory() as temporary,
            patch.object(package.subprocess, "run") as run,
        ):
            aar = Path(temporary) / "bleng.aar"
            for name in (
                "dev/bleng_core/AdapterSnapshot.class",
                "dev/bleng_ffi/Central.class",
                "uniffi/bleng_ffi/UniffiLib.class",
                "com/sun/jna/Native.class",
                "kotlinx/coroutines/Job.class",
                "META-INF/bindings_release.kotlin_module",
                "dev/blengine/bleng/rust/Extra.class",
            ):
                with self.subTest(name=name):
                    write_aar(aar, EXPECTED_CLASSES | {name})
                    with self.assertRaisesRegex(RuntimeError, "classes.jar"):
                        package.audit_aar(aar, aar.parent / "llvm-nm", EXPECTED_EXPORTS)
            write_aar(aar, class_bytes=b"Lcom/sun/jna/Pointer;")
            with self.assertRaisesRegex(RuntimeError, "test-only reference"):
                package.audit_aar(aar, aar.parent / "llvm-nm", EXPECTED_EXPORTS)
            for name in (
                "libs/jna.jar",
                "assets/bleng_ffi.kt",
                "classes.dex",
                "jni/x86_64/libjnidispatch.so",
            ):
                with self.subTest(name=name):
                    write_aar(aar)
                    with zipfile.ZipFile(aar, "a") as archive:
                        archive.writestr(name, b"test")
                    with self.assertRaisesRegex(RuntimeError, "AAR"):
                        package.audit_aar(aar, aar.parent / "llvm-nm", EXPECTED_EXPORTS)
            run.assert_not_called()

    def test_export_audit_rejects_extra_components_and_probe_objects(self) -> None:
        expected = EXPECTED_EXPORTS
        package.validate_symbols(expected, expected)
        for symbol in (
            "uniffi_toy_fn_constructor_toy_new",
            "uniffi_bleng_ffi_fn_constructor_blengforeignprobe_new",
            "uniffi_bleng_ffi_fn_method_central_unreviewed_method",
        ):
            with self.subTest(symbol=symbol), self.assertRaises(RuntimeError):
                package.validate_symbols(expected | {symbol}, expected)
        with self.assertRaises(RuntimeError):
            package.validate_symbols(
                expected - {"uniffi_bleng_ffi_fn_constructor_central_native_android"},
                expected,
            )

    def test_generated_surface_requires_explicit_packages_and_reviewed_object(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            write_bindings(root)
            self.assertEqual(EXPECTED_EXPORTS, package.validate_bindings(root))
            self.assertEqual(CENTRAL_METHODS, package.CENTRAL_METHODS)
            bleng_ffi = root / "dev/bleng_ffi/bleng_ffi.kt"
            original = bleng_ffi.read_text(encoding="utf-8")
            for text in (
                original.replace("package dev.bleng_ffi", "package uniffi.bleng_ffi"),
                original + "class BlengForeignProbe\n",
                original + "fun uniffi_bleng_ffi_fn_method_central_unreviewed()\n",
            ):
                bleng_ffi.write_text(text, encoding="utf-8")
                with self.assertRaises(RuntimeError):
                    package.validate_bindings(root)

    def test_each_central_export_is_required(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for symbol in sorted(CENTRAL_EXPORTS):
                with self.subTest(symbol=symbol):
                    exports = EXPECTED_EXPORTS - {symbol}
                    write_bindings(root, exports)
                    with self.assertRaisesRegex(
                        RuntimeError, "unexpected Central object"
                    ):
                        package.validate_bindings(root)
                    with self.assertRaisesRegex(RuntimeError, "FFI export mismatch"):
                        package.validate_symbols(exports, EXPECTED_EXPORTS)

    def test_each_java_seam_is_required_before_elf_audit(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            aar = root / "bleng.aar"
            for name in sorted(EXPECTED_CLASSES):
                with (
                    self.subTest(missing=name),
                    patch.object(package, "WORK_ROOT", root),
                    patch.object(package.subprocess, "run") as run,
                ):
                    write_aar(aar, EXPECTED_CLASSES - {name})
                    run.return_value = subprocess.CompletedProcess(
                        [], 0, "\n".join(EXPECTED_EXPORTS), ""
                    )
                    with self.assertRaisesRegex(RuntimeError, "AAR lacks"):
                        package.audit_aar(
                            aar,
                            root / "llvm-nm",
                            EXPECTED_EXPORTS,
                            library_name=package.BLENG_LIBRARY_NAME,
                        )
                    run.assert_not_called()

    def test_aar_allows_only_the_jni_consumer_rule(self) -> None:
        with (
            tempfile.TemporaryDirectory() as temporary,
            patch.object(package.subprocess, "run") as run,
        ):
            aar = Path(temporary) / "bleng.aar"
            for rules in (
                "",
                SEAM_RULE + "\n-keep class dev.bleng_core.** { *; }",
                SEAM_RULE + "\n-keep class dev.bleng_ffi.** { *; }",
                SEAM_RULE + "\n-keep class com.sun.jna.** { *; }",
                SEAM_RULE + "\n-dontwarn java.awt.**",
            ):
                with self.subTest(rules=rules):
                    write_aar(aar, consumer_rules=rules)
                    with self.assertRaisesRegex(RuntimeError, "consumer rules"):
                        package.audit_aar(aar, aar.parent / "llvm-nm", EXPECTED_EXPORTS)
            run.assert_not_called()

    def test_aar_audit_inspects_each_elf_and_rejects_a_second_image(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            aar = root / "bleng.aar"
            exports = EXPECTED_EXPORTS | package.REQUIRED_JNI_EXPORTS
            rules = (
                package.PACKAGING_PROJECT / "bindings/consumer-rules.pro"
            ).read_text(encoding="utf-8")
            write_aar(
                aar,
                EXPECTED_CLASSES | {"dev/blengine/bleng/rust/BlengSeam$1.class"},
                rules,
            )
            with (
                patch.object(package, "WORK_ROOT", root),
                patch.object(package.subprocess, "run") as run,
            ):
                run.return_value = subprocess.CompletedProcess(
                    [], 0, "\n".join(exports), ""
                )
                package.audit_aar(
                    aar,
                    root / "llvm-nm",
                    EXPECTED_EXPORTS,
                    library_name=package.BLENG_LIBRARY_NAME,
                )
                self.assertEqual(len(native.TARGETS), run.call_count)
                for call in run.call_args_list:
                    self.assertIn("--dynamic", call.args[0])
                    self.assertIn("--defined-only", call.args[0])
                run.return_value.stdout = "\n".join(EXPECTED_EXPORTS)
                with self.assertRaisesRegex(RuntimeError, "missing JNI exports"):
                    package.audit_aar(aar, root / "llvm-nm", EXPECTED_EXPORTS)
            with zipfile.ZipFile(aar, "a") as archive:
                archive.writestr("jni/arm64-v8a/libsecond.so", b"\x7fELF")
            with self.assertRaises(RuntimeError):
                package.audit_aar(
                    aar,
                    root / "llvm-nm",
                    EXPECTED_EXPORTS,
                    library_name=package.BLENG_LIBRARY_NAME,
                )

    def test_swapped_abi_images_fail_even_with_matching_symbols(self) -> None:
        with (
            tempfile.TemporaryDirectory() as temporary,
            patch.object(package.subprocess, "run") as run,
        ):
            aar = Path(temporary) / "bleng.aar"
            write_aar(aar, swap_abis=True)
            with (
                patch.object(package, "WORK_ROOT", aar.parent),
                self.assertRaisesRegex(RuntimeError, "wrong ELF"),
            ):
                package.audit_aar(aar, aar.parent / "llvm-nm", EXPECTED_EXPORTS)
            run.assert_not_called()

    def test_aar_rejects_probe_classes_and_duplicate_native_image(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            aar = root / "bleng.aar"
            with patch.object(package.subprocess, "run") as run:
                write_aar(
                    aar, EXPECTED_CLASSES | {"dev/bleng_ffi/BlengForeignProbe.class"}
                )
                with self.assertRaisesRegex(RuntimeError, "probe/test class"):
                    package.audit_aar(
                        aar,
                        root / "llvm-nm",
                        EXPECTED_EXPORTS,
                        library_name=package.BLENG_LIBRARY_NAME,
                    )
                write_aar(aar)
                with (
                    zipfile.ZipFile(aar, "a") as archive,
                    self.assertWarns(UserWarning),
                ):
                    archive.writestr(
                        f"jni/{native.TARGETS[0].abi}/{package.BLENG_LIBRARY_NAME}",
                        b"\x7fELFduplicate",
                    )
                with self.assertRaisesRegex(
                    RuntimeError, "one BLEngine Rust image per ABI"
                ):
                    package.audit_aar(
                        aar,
                        root / "llvm-nm",
                        EXPECTED_EXPORTS,
                        library_name=package.BLENG_LIBRARY_NAME,
                    )
                run.assert_not_called()

    def test_maven_rejects_transitive_dependencies_and_secondary_artifacts(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            aar = write_release_android(root, package.BLENG_VERSION)
            pom = aar.with_suffix(".pom")
            module = aar.with_suffix(".module")
            project = pom.read_text(encoding="utf-8")
            metadata = json.loads(module.read_text(encoding="utf-8"))
            variants = metadata["variants"]
            package.audit_maven(root)
            pom.write_text(
                project.replace(
                    "</project>",
                    "<dependencies><dependency><groupId>net.java.dev.jna</groupId><artifactId>jna</artifactId></dependency></dependencies></project>",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(RuntimeError, "POM"):
                package.audit_maven(root)
            pom.write_text(project, encoding="utf-8")
            for variant in variants:
                variant["dependencies"] = [
                    {
                        "group": "org.jetbrains.kotlinx",
                        "module": "kotlinx-coroutines-core",
                    }
                ]
                module.write_text(json.dumps(metadata), encoding="utf-8")
                with self.assertRaisesRegex(RuntimeError, "Gradle variant"):
                    package.audit_maven(root)
                del variant["dependencies"]
            module.write_text(json.dumps(metadata), encoding="utf-8")
            aar.write_bytes(b"different image")
            with self.assertRaisesRegex(RuntimeError, "Gradle variant"):
                package.audit_maven(root)
            write_aar(aar)
            (aar.parent / "bleng-tests.jar").touch()
            with self.assertRaisesRegex(RuntimeError, "unexpected Maven artifact"):
                package.audit_maven(root)
            (aar.parent / "bleng-tests.jar").unlink()
            # Valid maven-metadata.xml and sidecar checksums pass; tampered ones fail closed.
            metadata_xml = aar.parent.parent / "maven-metadata.xml"
            metadata_xml.write_text(
                "<metadata><groupId>dev.blengine</groupId><artifactId>bleng</artifactId>"
                f"<versioning><latest>{package.BLENG_VERSION}</latest>"
                f"<release>{package.BLENG_VERSION}</release>"
                f"<versions><version>{package.BLENG_VERSION}</version></versions>"
                "</versioning></metadata>\n",
                encoding="utf-8",
            )
            import hashlib

            aar_sha = aar.with_name(aar.name + ".sha256")
            aar_sha.write_text(
                hashlib.sha256(aar.read_bytes()).hexdigest(), encoding="utf-8"
            )
            package.audit_maven(root)
            aar_sha.write_text("0" * 64, encoding="utf-8")
            with self.assertRaisesRegex(RuntimeError, "checksum mismatch"):
                package.audit_maven(root)
            aar_sha.unlink()
            metadata_xml.write_text(
                "<metadata><groupId>dev.blengine</groupId><artifactId>bleng</artifactId>"
                "<versioning><versions><version>9.9.9</version></versions></versioning></metadata>\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(RuntimeError, "unexpected version list"):
                package.audit_maven(root)

    def test_native_builder_routes_features_and_outputs_only_to_selected_target(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            ndk = root / "ndk"
            host, suffix = native._ndk_host_tag()
            for target in native.TARGETS:
                linker = (
                    ndk
                    / "toolchains/llvm/prebuilt"
                    / host
                    / "bin"
                    / f"{target.linker}{suffix}"
                )
                linker.parent.mkdir(parents=True, exist_ok=True)
                linker.touch()
                image = (
                    root / "isolated" / target.triple / "release" / "libbleng_ffi.so"
                )
                image.parent.mkdir(parents=True)
                image.write_bytes(b"bleng")
            environment = {
                "CARGO_TARGET_DIR": str(root / "production"),
                "ANDROID_NDK_HOME": str(ndk),
            }
            argv = [
                "build",
                "--manifest",
                str(root / "bleng-ffi-Cargo.toml"),
                "--library-name",
                "libbleng_ffi.so",
                "--target-dir",
                str(root / "isolated"),
                "--output-root",
                str(root / "jni"),
            ]
            with (
                patch.object(native.sys, "argv", argv),
                patch.object(native, "toolchain_environment", return_value=environment),
                patch.object(native.subprocess, "run") as run,
            ):
                run.return_value.returncode = 0
                self.assertEqual(0, native.main())
                for call in run.call_args_list:
                    self.assertEqual(
                        str((root / "isolated").resolve()),
                        call.kwargs["env"]["CARGO_TARGET_DIR"],
                    )
                    self.assertIn("--manifest-path", call.args[0])
                    self.assertIn("--target-dir", call.args[0])
            self.assertFalse((root / "production").exists())
            for target in native.TARGETS:
                self.assertEqual(
                    b"bleng",
                    (root / "jni" / target.abi / "libbleng_ffi.so").read_bytes(),
                )

    def test_native_builder_keeps_default_production_feature_selection(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            ndk = root / "ndk"
            host, suffix = native._ndk_host_tag()
            for target in native.TARGETS:
                linker = (
                    ndk
                    / "toolchains/llvm/prebuilt"
                    / host
                    / "bin"
                    / f"{target.linker}{suffix}"
                )
                linker.parent.mkdir(parents=True, exist_ok=True)
                linker.touch()
                image = (
                    root
                    / "production"
                    / target.triple
                    / "release"
                    / native.DEFAULT_LIBRARY_NAME
                )
                image.parent.mkdir(parents=True)
                image.write_bytes(b"production")
            environment = {
                "CARGO_TARGET_DIR": str(root / "production"),
                "ANDROID_NDK_HOME": str(ndk),
            }
            with (
                patch.object(
                    native.sys, "argv", ["build", "--output-root", str(root / "jni")]
                ),
                patch.object(native, "toolchain_environment", return_value=environment),
                patch.object(native.subprocess, "run") as run,
            ):
                run.return_value.returncode = 0
                self.assertEqual(0, native.main())
                for call in run.call_args_list:
                    self.assertNotIn("--features", call.args[0])
                    self.assertNotIn("--target-dir", call.args[0])
                    self.assertEqual(
                        str(root / "production"), call.kwargs["env"]["CARGO_TARGET_DIR"]
                    )
            for target in native.TARGETS:
                self.assertEqual(
                    b"production",
                    (
                        root / "jni" / target.abi / native.DEFAULT_LIBRARY_NAME
                    ).read_bytes(),
                )

    def test_manifest_rejects_sdk23_permission_and_audit_maven_rejects_malformed_module_json(
        self,
    ) -> None:
        sdk23_manifest = (
            b'<manifest xmlns:android="http://schemas.android.com/apk/res/android">'
            b'<uses-permission-sdk-23 android:name="android.permission.BLUETOOTH_SCAN"/>'
            b'<uses-feature android:name="android.software.companion_device_setup" android:required="false"/>'
            b'<application><service android:name="dev.blengine.bleng.rust.CompanionDeviceService" '
            b'android:exported="true" android:permission="android.permission.BIND_COMPANION_DEVICE_SERVICE">'
            b'<intent-filter><action android:name="android.companion.CompanionDeviceService"/></intent-filter>'
            b"</service></application></manifest>"
        )
        with self.assertRaisesRegex(RuntimeError, "host-owned permissions"):
            package.validate_manifest(sdk23_manifest)

        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            aar = write_release_android(root, package.BLENG_VERSION)
            module = aar.with_suffix(".module")
            for bad_json in [
                "[]",
                '{"component": null}',
                '{"component": {"group": "dev.blengine", "module": "bleng", "version": "'
                + package.BLENG_VERSION
                + '"}, "variants": "not-a-list"}',
                '{"component": {"group": "dev.blengine", "module": "bleng", "version": "'
                + package.BLENG_VERSION
                + '"}, "variants": [{"attributes": null, "files": []}]}',
            ]:
                module.write_text(bad_json, encoding="utf-8")
                with self.assertRaisesRegex(
                    RuntimeError,
                    "invalid Android Maven metadata|unexpected Gradle module coordinate",
                ):
                    package.audit_maven(root)

    def test_run_step_streams_progress_and_gives_run_quiet_full_drain_grace(
        self,
    ) -> None:
        import io
        from unittest.mock import MagicMock

        # 1. Normal completion streams output from stdout.readline before returning.
        fake_proc = MagicMock()
        fake_proc.stdout = io.BytesIO(b"progress line 1\nquiet command passed\n")
        fake_proc.wait.return_value = 0
        fake_proc.returncode = 0
        captured = io.StringIO()
        with (
            patch.object(package.host_command, "start", return_value=fake_proc),
            patch.object(package.sys, "stdout", captured),
        ):
            package.run_step("demo", ["true"], {})
        self.assertIn("progress line 1", captured.getvalue())

        # 2. Timeout passes grace >= 12.0s so run_quiet can finish its 5s+5s child-group drain.
        timed_proc = MagicMock()
        timed_proc.stdout = io.BytesIO(b"")
        timed_proc.wait.side_effect = subprocess.TimeoutExpired(["demo"], 1800)
        with (
            patch.object(package.host_command, "start", return_value=timed_proc),
            patch.object(package.host_command, "stop") as stop_mock,
            self.assertRaisesRegex(RuntimeError, "timed out after 1800s"),
        ):
            package.run_step("demo-timeout", ["sleep", "9999"], {})
        stop_mock.assert_called_once()
        self.assertGreaterEqual(stop_mock.call_args.kwargs["grace"], 12.0)

        # 3. _forward_stream keeps draining stream to EOF even if sys.stdout raises BrokenPipeError.
        class _BrokenStdout:
            def write(self, _text: str) -> int:
                raise BrokenPipeError("broken pipe")

            def flush(self) -> None:
                pass

        pipe = io.BytesIO(b"line1\nline2\nline3\n")
        with patch.object(package.sys, "stdout", _BrokenStdout()):
            package._forward_stream(pipe)
        self.assertEqual(pipe.read(), b"")

        # 4. SIGTERM during run_step stops the detached child before propagating SystemExit.
        import signal

        term_proc = MagicMock()
        term_proc.stdout = io.BytesIO(b"")

        def _send_sigterm(timeout: float | None = None) -> int:
            del timeout
            signal.raise_signal(signal.SIGTERM)
            return 0

        term_proc.wait.side_effect = _send_sigterm
        with (
            patch.object(package.host_command, "start", return_value=term_proc),
            patch.object(package.host_command, "stop") as term_stop,
            self.assertRaises(SystemExit) as ctx,
        ):
            package.run_step("demo-sigterm", ["sleep", "9999"], {})
        self.assertEqual(ctx.exception.code, 128 + int(signal.SIGTERM))
        term_stop.assert_called_once()
        self.assertGreaterEqual(term_stop.call_args.kwargs["grace"], 12.0)

        # 5. Exception during reader.start() still stops child, does not crash on unstarted join(),
        #    and restores the original SIGTERM handler.
        orig_handler = signal.getsignal(signal.SIGTERM)
        start_fail_proc = MagicMock()
        start_fail_proc.stdout = io.BytesIO(b"")
        with (
            patch.object(package.host_command, "start", return_value=start_fail_proc),
            patch.object(package.host_command, "stop") as start_fail_stop,
            patch.object(
                package.threading.Thread,
                "start",
                side_effect=RuntimeError("thread limit"),
            ),
            self.assertRaisesRegex(RuntimeError, "thread limit"),
        ):
            package.run_step("demo-thread-fail", ["sleep", "9999"], {})
        start_fail_stop.assert_called_once()
        self.assertIs(signal.getsignal(signal.SIGTERM), orig_handler)

        # 6. SIGTERM arriving during host_command.start() is deferred until `process` is bound,
        #    so the detached child is stopped before SystemExit(143) unwinds.
        spawn_term_proc = MagicMock()
        spawn_term_proc.stdout = io.BytesIO(b"")

        def _start_and_term(*_args: object, **_kwargs: object) -> MagicMock:
            signal.raise_signal(signal.SIGTERM)
            return spawn_term_proc

        with (
            patch.object(package.host_command, "start", side_effect=_start_and_term),
            patch.object(package.host_command, "stop") as spawn_term_stop,
            self.assertRaises(SystemExit) as spawn_ctx,
        ):
            package.run_step("demo-spawn-sigterm", ["sleep", "9999"], {})
        self.assertEqual(spawn_ctx.exception.code, 128 + int(signal.SIGTERM))
        spawn_term_stop.assert_called_once_with(spawn_term_proc, grace=12.0)
        self.assertIs(signal.getsignal(signal.SIGTERM), orig_handler)

        # 7. SIGTERM arriving during handler install, during except's SIG_IGN swap, or during
        #    normal-exit restore never aborts child teardown or leaks the SIGTERM handler.
        real_signal = signal.signal

        def _term_on_install(sig: int, handler: object) -> object:
            prev = real_signal(sig, handler)
            if sig == signal.SIGTERM and callable(handler):
                signal.raise_signal(signal.SIGTERM)
            return prev

        with (
            patch.object(package.signal, "signal", side_effect=_term_on_install),
            patch.object(package.host_command, "start") as start_mock,
            self.assertRaises(SystemExit) as inst_ctx,
        ):
            package.run_step("demo-install-sigterm", ["true"], {})
        self.assertEqual(inst_ctx.exception.code, 128 + int(signal.SIGTERM))
        start_mock.assert_not_called()
        self.assertIs(signal.getsignal(signal.SIGTERM), orig_handler)

        def _term_on_ign(sig: int, handler: object) -> object:
            if sig == signal.SIGTERM and handler == signal.SIG_IGN:
                signal.raise_signal(signal.SIGTERM)
            return real_signal(sig, handler)

        ign_proc = MagicMock()
        ign_proc.stdout = io.BytesIO(b"")
        ign_proc.wait.side_effect = SystemExit(128 + int(signal.SIGTERM))
        with (
            patch.object(package.signal, "signal", side_effect=_term_on_ign),
            patch.object(package.host_command, "start", return_value=ign_proc),
            patch.object(package.host_command, "stop") as ign_stop,
            self.assertRaises(SystemExit) as ign_ctx,
        ):
            package.run_step("demo-ign-sigterm", ["sleep", "9999"], {})
        self.assertEqual(ign_ctx.exception.code, 128 + int(signal.SIGTERM))
        ign_stop.assert_called_once_with(ign_proc, grace=12.0)
        self.assertIs(signal.getsignal(signal.SIGTERM), orig_handler)

        def _term_on_restore(sig: int, handler: object) -> object:
            if sig == signal.SIGTERM and handler is orig_handler:
                signal.raise_signal(signal.SIGTERM)
            return real_signal(sig, handler)

        ok_proc = MagicMock()
        ok_proc.stdout = io.BytesIO(b"")
        ok_proc.wait.return_value = 0
        ok_proc.returncode = 0
        with (
            patch.object(package.signal, "signal", side_effect=_term_on_restore),
            patch.object(package.host_command, "start", return_value=ok_proc),
            self.assertRaises(SystemExit) as rest_ctx,
        ):
            package.run_step("demo-restore-sigterm", ["true"], {})
        self.assertEqual(rest_ctx.exception.code, 128 + int(signal.SIGTERM))
        self.assertIs(signal.getsignal(signal.SIGTERM), orig_handler)


if __name__ == "__main__":
    unittest.main()
