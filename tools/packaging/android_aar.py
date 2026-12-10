"""Formal two-component (`bleng_core` + `bleng_ffi`) BLeng Android AAR build and ELF audit."""

from __future__ import annotations

import argparse
import io
import os
import re
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

from tools.packaging.android_uniffi import DEFAULT_LIBRARY_NAME, TARGETS, _ndk_host_tag
from tools.platform.android.toolchain import toolchain_environment

PROJECT_ROOT = Path(__file__).resolve().parents[2]
WORK_ROOT = PROJECT_ROOT / ".work" / "android-bleng"
TARGET_ROOT = PROJECT_ROOT / ".work" / "cargo-target" / "bleng-ffi-android"
GENERATED_ROOT = WORK_ROOT / "generated"
MAVEN_ROOT = PROJECT_ROOT / ".work" / "staged" / "android-bleng-maven"
BLENG_VERSION = (PROJECT_ROOT / "VERSION").read_text(encoding="utf-8").strip()
ARTIFACT_PATH = Path(f"dev/blengine/bleng/{BLENG_VERSION}/bleng-{BLENG_VERSION}.aar")
BLENG_LIBRARY_NAME = "libbleng_ffi.so"
PACKAGING_PROJECT = PROJECT_ROOT / "crates/bleng-ffi/android"
CONFIG = PROJECT_ROOT / "crates/bleng-ffi/android/uniffi.bleng.android.toml"
MANIFEST = PROJECT_ROOT / "crates/bleng-ffi/Cargo.toml"
FORBIDDEN = (
    "foreignprobe",
    "foreign_probe",
    "asyncprobe",
    "async_spike",
    "ffi_test",
    "test_harness",
    "toy",
)
CENTRAL_METHODS = {
    "owner_id",
    "is_active",
    "active_owner_start",
    "last_close",
    "start",
    "shutdown",
    "shutdown_receipt",
    "begin_observe_adapter",
    "begin_observe_companion_presence",
    "begin_query_devices",
    "begin_adopt_platform",
    "adopt_peripheral",
    "begin_scan",
}
REQUIRED_CLASSES = {
    "dev/bleng_core/AdapterSnapshot.class",
    "dev/bleng_ffi/BlengFfiException.class",
    "dev/bleng_ffi/Central.class",
    "dev/bleng_ffi/ForeignResourceCount.class",
    "dev/bleng_ffi/CentralFfiException.class",
    # The backend crate's Java seams, shipped with the image their native methods live in: the
    # forwarding seam and the platform-bound companion-presence service.
    "dev/blengine/bleng/rust/BlengSeam.class",
    "dev/blengine/bleng/rust/CompanionDeviceService.class",
    # The Android seam's retention entry point, shipped with the image it forwards to.
    "dev/blengine/bleng/rust/CentralLifetime.class",
}
REQUIRED_CONSUMER_RULES = (
    "-keep class dev.bleng_core.** { *; }",
    "-keep class dev.bleng_ffi.** { *; }",
)


def run_step(label: str, command: list[str], environment: dict[str, str]) -> None:
    """Keep build output in BLeng logs, retaining failure status and detail."""
    log = WORK_ROOT / "logs" / f"{label}.log"
    print(f"[android-bleng] {label}; log={log}", flush=True)
    result = subprocess.run(
        [
            sys.executable,
            "-m",
            "tools.io.run_quiet",
            *(["--no-tty", "--progress-seconds", "30"] if os.name == "posix" else []),
            str(log),
            "--",
            *command,
        ],
        cwd=PROJECT_ROOT,
        env=environment,
        stdin=subprocess.DEVNULL,
        check=False,
        timeout=1800,
    )
    if result.returncode:
        raise RuntimeError(
            f"{label} failed with exit code {result.returncode}; see {log}"
        )


def validate_bindings(root: Path) -> set[str]:
    """Reject default namespaces, extra components and mechanism-only probe surfaces."""
    expected = {
        Path("dev/bleng_core/bleng_core.kt"),
        Path("dev/bleng_ffi/bleng_ffi.kt"),
    }
    actual = {path.relative_to(root) for path in root.rglob("*.kt")}
    if actual != expected:
        raise RuntimeError(f"unexpected BLeng Kotlin files: {sorted(actual)}")
    symbols: set[str] = set()
    for relative, package in (
        (Path("dev/bleng_core/bleng_core.kt"), "dev.bleng_core"),
        (Path("dev/bleng_ffi/bleng_ffi.kt"), "dev.bleng_ffi"),
    ):
        text = (root / relative).read_text(encoding="utf-8")
        if not re.search(rf"^package {re.escape(package)}$", text, re.MULTILINE):
            raise RuntimeError(f"wrong Kotlin package in {relative}")
        if any(token in text.lower() for token in FORBIDDEN):
            raise RuntimeError(f"probe/test surface in {relative}")
        symbols.update(re.findall(r"\b(?:external )?fun ((?:uniffi|ffi)_\w+)\(", text))
    central_methods = {
        symbol.removeprefix("uniffi_bleng_ffi_fn_method_central_")
        for symbol in symbols
        if symbol.startswith("uniffi_bleng_ffi_fn_method_central_")
    }
    central_symbols = {
        # The image assembles its owner itself; there is no foreign-session constructor.
        "uniffi_bleng_ffi_fn_constructor_central_native_android",
        "uniffi_bleng_ffi_fn_constructor_central_native_apple",
        "uniffi_bleng_ffi_fn_clone_central",
        "uniffi_bleng_ffi_fn_free_central",
        *(f"uniffi_bleng_ffi_fn_method_central_{method}" for method in CENTRAL_METHODS),
    }
    if central_methods != CENTRAL_METHODS or not central_symbols <= symbols:
        raise RuntimeError(
            "unexpected Central object exports: "
            f"missing={sorted(central_symbols - symbols)}, methods={sorted(central_methods)}"
        )
    return symbols


def validate_symbols(symbols: set[str], expected: set[str]) -> None:
    """Require precisely the generated two-component FFI surface, not just a marker."""
    exports = {symbol for symbol in symbols if symbol.startswith(("uniffi_", "ffi_"))}
    known_components = {"bleng_core", "bleng_ffi"}
    components = {
        component
        for component in known_components
        if any(
            symbol.startswith(f"{prefix}_{component}_")
            for prefix in ("uniffi", "ffi")
            for symbol in exports
        )
    }
    if components != known_components:
        raise RuntimeError(f"unexpected UniFFI components: {sorted(components)}")
    if any(token in symbol.lower() for symbol in symbols for token in FORBIDDEN):
        raise RuntimeError("probe/test export in BLeng ELF")
    if exports != expected:
        raise RuntimeError(
            f"BLeng FFI export mismatch: missing={sorted(expected - exports)}, extra={sorted(exports - expected)}"
        )


def audit_aar(
    aar: Path,
    nm: Path,
    expected: set[str],
    *,
    library_name: str = DEFAULT_LIBRARY_NAME,
) -> None:
    """Inspect the actual AAR ELFs with NDK llvm-nm; one Rust image per ABI."""
    expected_images = {f"jni/{target.abi}/{library_name}" for target in TARGETS}
    with zipfile.ZipFile(aar) as archive:
        names = archive.namelist()
        try:
            consumer_rules = archive.read("proguard.txt").decode("utf-8").splitlines()
        except (KeyError, UnicodeDecodeError) as error:
            raise RuntimeError("AAR is missing UTF-8 consumer rules") from error
        missing_rules = set(REQUIRED_CONSUMER_RULES) - set(consumer_rules)
        if missing_rules:
            raise RuntimeError(f"AAR consumer rules missing: {sorted(missing_rules)}")
        images = {name for name in names if name.endswith(".so")}
        if images != expected_images or any(names.count(name) != 1 for name in images):
            raise RuntimeError(
                f"AAR must contain one BLeng Rust image per ABI: {sorted(images)}"
            )
        with zipfile.ZipFile(io.BytesIO(archive.read("classes.jar"))) as classes:
            class_names = classes.namelist()
            missing_classes = REQUIRED_CLASSES - set(class_names)
            if missing_classes:
                raise RuntimeError(
                    f"AAR lacks required generated component classes: {sorted(missing_classes)}"
                )
            if any(
                token in name.lower() for name in class_names for token in FORBIDDEN
            ):
                raise RuntimeError("probe/test class in BLeng AAR")
        for target in TARGETS:
            image = WORK_ROOT / "audit" / target.abi / library_name
            image.parent.mkdir(parents=True, exist_ok=True)
            image.write_bytes(archive.read(f"jni/{target.abi}/{library_name}"))
            if image.read_bytes()[:4] != b"\x7fELF":
                raise RuntimeError(f"not an ELF: {image}")
            result = subprocess.run(
                [
                    str(nm),
                    "--dynamic",
                    "--defined-only",
                    "--extern-only",
                    "--format=just-symbols",
                    str(image),
                ],
                capture_output=True,
                text=True,
                check=True,
                timeout=60,
            )
            validate_symbols(set(result.stdout.split()), expected)
            (image.parent / "exports.txt").write_text(result.stdout, encoding="utf-8")
            print(
                f"bleng_elf_audit_{target.abi}=bleng_core+bleng_ffi single-image",
                flush=True,
            )


def gradle(project: Path, *tasks: str) -> list[str]:
    return [
        "rtk",
        "gradle",
        "-p",
        str(project),
        "--project-cache-dir",
        str(WORK_ROOT / "packaging" / "project-cache"),
        *tasks,
        "--no-daemon",
    ]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--audit-only",
        action="store_true",
        help="audit the already staged BLeng AAR",
    )
    args = parser.parse_args()
    try:
        print("[android-bleng] toolchain-preflight started", flush=True)
        environment = toolchain_environment(build_only=True)
        print("[android-bleng] toolchain-preflight passed", flush=True)
        environment["CARGO_TARGET_DIR"] = str(TARGET_ROOT)
        host_tag, _ = _ndk_host_tag()
        nm = (
            Path(environment["ANDROID_NDK_HOME"])
            / "toolchains/llvm/prebuilt"
            / host_tag
            / "bin"
            / ("llvm-nm.exe" if sys.platform == "win32" else "llvm-nm")
        )
        if not nm.is_file():
            raise RuntimeError(f"missing NDK llvm-nm: {nm}")
        if args.audit_only:
            audit_aar(
                MAVEN_ROOT / ARTIFACT_PATH,
                nm,
                validate_bindings(GENERATED_ROOT / "kotlin"),
                library_name=BLENG_LIBRARY_NAME,
            )
            return 0
        # Only this BLeng lane's generated and published outputs are replaced.
        print("[android-bleng] resetting staging", flush=True)
        for root in (GENERATED_ROOT, MAVEN_ROOT):
            if root.exists():
                shutil.rmtree(root)
        run_step(
            "host-library",
            [
                "rtk",
                "cargo",
                "build",
                "--quiet",
                "--locked",
                "--manifest-path",
                str(MANIFEST),
                "--lib",
                "--release",
                "--target-dir",
                str(TARGET_ROOT),
            ],
            environment,
        )
        library = (
            TARGET_ROOT
            / "release"
            / (
                "libbleng_ffi.dll"
                if sys.platform == "win32"
                else "libbleng_ffi.dylib"
                if sys.platform == "darwin"
                else "libbleng_ffi.so"
            )
        )
        run_step(
            "generate-kotlin",
            [
                "rtk",
                "cargo",
                "run",
                "--quiet",
                "--locked",
                "--manifest-path",
                str(MANIFEST),
                "--release",
                "--features",
                "bindgen",
                "--target-dir",
                str(TARGET_ROOT),
                "--bin",
                "uniffi-bindgen",
                "--",
                "generate",
                str(library),
                "--language",
                "kotlin",
                "--config",
                str(CONFIG),
                "--out-dir",
                str(GENERATED_ROOT / "kotlin"),
                "--no-format",
            ],
            environment,
        )
        expected = validate_bindings(GENERATED_ROOT / "kotlin")
        run_step(
            "android-native",
            [
                sys.executable,
                "-m",
                "tools.packaging.android_uniffi",
                "--manifest",
                str(MANIFEST),
                "--library-name",
                BLENG_LIBRARY_NAME,
                "--target-dir",
                str(TARGET_ROOT),
                "--output-root",
                str(GENERATED_ROOT / "jni"),
            ],
            environment,
        )
        run_step(
            "assemble-aar",
            gradle(PACKAGING_PROJECT, ":bindings:assembleRelease"),
            environment,
        )
        built = WORK_ROOT / "packaging/bindings/outputs/aar/bindings-release.aar"
        audit_aar(built, nm, expected, library_name=BLENG_LIBRARY_NAME)
        run_step(
            "publish-aar",
            gradle(
                PACKAGING_PROJECT,
                ":bindings:publishReleasePublicationToBlengRepository",
            ),
            environment,
        )
        staged = MAVEN_ROOT / ARTIFACT_PATH
        if staged.read_bytes() != built.read_bytes():
            raise RuntimeError("published BLeng AAR differs from audited build")
        audit_aar(staged, nm, expected, library_name=BLENG_LIBRARY_NAME)
        print(f"bleng_android_aar={staged}")
        return 0
    except (
        OSError,
        RuntimeError,
        subprocess.SubprocessError,
        zipfile.BadZipFile,
    ) as error:
        print(f"android-bleng: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
