"""Single-image boundaries for the formal Android BLEngine package."""

from __future__ import annotations

import io
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

from tools.packaging import android_aar as package
from tools.packaging import android_uniffi as native

# One reviewed contract, one copy. The audit constants live in `package_bleng_android`; this fixture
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
EXPECTED_CLASSES = package.REQUIRED_CLASSES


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


def write_aar(
    aar: Path,
    classes: set[str] = EXPECTED_CLASSES,
    consumer_rules: str | None = None,
) -> None:
    classes_buffer = io.BytesIO()
    with zipfile.ZipFile(classes_buffer, "w") as archive:
        for name in sorted(classes):
            archive.writestr(name, b"class")
    if consumer_rules is None:
        consumer_rules = "\n".join(package.REQUIRED_CONSUMER_RULES) + "\n"
    with zipfile.ZipFile(aar, "w") as archive:
        archive.writestr("classes.jar", classes_buffer.getvalue())
        archive.writestr("proguard.txt", consumer_rules)
        for target in native.TARGETS:
            archive.writestr(
                f"jni/{target.abi}/{package.BLENG_LIBRARY_NAME}", b"\x7fELFfixture"
            )


class BlengPackagingTests(unittest.TestCase):
    def test_consumer_rules_preserve_all_generated_namespaces(self) -> None:
        rules = (package.PACKAGING_PROJECT / "bindings/consumer-rules.pro").read_text(
            encoding="utf-8"
        )
        for namespace in (
            "dev.bleng_core.**",
            "dev.bleng_ffi.**",
            # The seam Rust calls by name; see the file's comment.
            "dev.blengine.bleng.rust.**",
        ):
            with self.subTest(namespace=namespace):
                self.assertIn(f"-keep class {namespace} {{ *; }}", rules)

    def test_jna_desktop_reference_is_suppressed(self) -> None:
        # `net.java.dev.jna:jna` references `java.awt.Component` from `getWindowHandle0`; Android
        # has no AWT, so a minifying app fails R8 outright unless the AAR suppresses it.
        rules = (package.PACKAGING_PROJECT / "bindings/consumer-rules.pro").read_text(
            encoding="utf-8"
        )
        self.assertIn("-dontwarn java.awt.**", rules)

    def test_jna_keeps_its_reflective_fields(self) -> None:
        # JNA reads its own fields (`Pointer.peer`, structure layouts) reflectively and its AAR
        # ships no rules: a minified release failed with "Can't obtain peer field ID for class
        # com.sun.jna.Pointer" on the first session.
        rules = (package.PACKAGING_PROJECT / "bindings/consumer-rules.pro").read_text(
            encoding="utf-8"
        )
        for rule in (
            "-keep class com.sun.jna.** { *; }",
            "-keepclassmembers class * extends com.sun.jna.** { *; }",
        ):
            with self.subTest(rule=rule):
                self.assertIn(rule, rules)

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

    def test_each_typed_class_is_required_before_elf_audit(self) -> None:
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

    def test_aar_audit_requires_generated_consumer_rules(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            aar = root / "bleng.aar"
            write_aar(aar, consumer_rules="")
            with (
                patch.object(package, "WORK_ROOT", root),
                patch.object(package, "validate_symbols"),
                patch.object(package.subprocess, "run") as run,
            ):
                run.return_value = subprocess.CompletedProcess(
                    [], 0, "\n".join(EXPECTED_EXPORTS), ""
                )
                with self.assertRaisesRegex(RuntimeError, "consumer rules"):
                    package.audit_aar(
                        aar,
                        root / "llvm-nm",
                        EXPECTED_EXPORTS,
                        library_name=package.BLENG_LIBRARY_NAME,
                    )
                run.assert_not_called()

    def test_aar_audit_inspects_each_elf_and_rejects_a_second_image(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            aar = root / "bleng.aar"
            exports = EXPECTED_EXPORTS
            write_aar(aar)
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
                    exports,
                    library_name=package.BLENG_LIBRARY_NAME,
                )
                self.assertEqual(len(native.TARGETS), run.call_count)
                for call in run.call_args_list:
                    self.assertIn("--dynamic", call.args[0])
                    self.assertIn("--defined-only", call.args[0])
            with zipfile.ZipFile(aar, "a") as archive:
                archive.writestr("jni/arm64-v8a/libsecond.so", b"\x7fELF")
            with self.assertRaises(RuntimeError):
                package.audit_aar(
                    aar,
                    root / "llvm-nm",
                    exports,
                    library_name=package.BLENG_LIBRARY_NAME,
                )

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


if __name__ == "__main__":
    unittest.main()
