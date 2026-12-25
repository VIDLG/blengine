"""Build and audit the Java/JNI-only BLEngine Android Maven publication for RN and Flutter."""

from __future__ import annotations

import argparse
import contextlib
import fcntl
import os
import re
import shutil
import signal
import subprocess
import sys
import threading
import zipfile
from collections.abc import Generator
from contextlib import contextmanager
from pathlib import Path
from types import FrameType
from typing import IO

from tools.io import host_command
from tools.packaging.android_audit import (  # noqa: F401 - canonical re-exports
    ARTIFACT_PATH,
    BLENG_VERSION,
    ELF_MACHINE,
    FORBIDDEN,
    REQUIRED_CLASSES,
    REQUIRED_CONSUMER_RULES,
    artifact_path,
    audit_maven,
    validate_aar_payload,
    validate_classes,
    validate_manifest,
)
from tools.packaging.android_uniffi import DEFAULT_LIBRARY_NAME, TARGETS, _ndk_host_tag
from tools.platform.android.toolchain import toolchain_environment

PROJECT_ROOT = Path(__file__).resolve().parents[2]
WORK_ROOT = PROJECT_ROOT / ".work" / "android-bleng"
TARGET_ROOT = PROJECT_ROOT / ".work" / "cargo-target" / "bleng-ffi-android"
GENERATED_ROOT = WORK_ROOT / "generated"
MAVEN_ROOT = PROJECT_ROOT / ".work" / "staged" / "android-bleng-maven"
BLENG_LIBRARY_NAME = "libbleng_ffi.so"
PACKAGING_PROJECT = PROJECT_ROOT / "crates/bleng-ffi/android"
CONFIG = PROJECT_ROOT / "crates/bleng-ffi/android/uniffi.bleng.android.toml"
MANIFEST = PROJECT_ROOT / "crates/bleng-ffi/Cargo.toml"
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
REQUIRED_JNI_EXPORTS = {
    "Java_dev_blengine_bleng_rust_BlengSeam_initialize",
    "Java_dev_blengine_bleng_rust_BlengSeam_nativeCompanionPresence",
    "Java_dev_blengine_bleng_rust_CentralLifetime_hold",
    "Java_dev_blengine_bleng_rust_CentralLifetime_retire",
    # C-ABI Dart NativeFinalizer hook for Flutter Android isolate teardown / GC safety.
    "bleng_central_finalize_owner",
}


LOCK_PATH = WORK_ROOT / ".android-bleng.lock"


@contextmanager
def _package_lock() -> Generator[None, None, None]:
    """Serialize mutations to `.work/android-bleng` and `.work/staged/android-bleng-maven`."""
    LOCK_PATH.parent.mkdir(parents=True, exist_ok=True)
    fd = os.open(LOCK_PATH, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "a") as stream:
        try:
            fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise RuntimeError(
                "another android-bleng packaging/audit run is already active"
            ) from error
        try:
            yield
        finally:
            fcntl.flock(stream, fcntl.LOCK_UN)


def _forward_stream(stream: IO[bytes] | None) -> None:
    if stream is None:
        return
    write_failed = False
    try:
        while chunk := stream.readline():
            if write_failed:
                continue
            try:
                buffer = getattr(sys.stdout, "buffer", None)
                if buffer is not None:
                    buffer.write(chunk)
                    buffer.flush()
                else:
                    sys.stdout.write(chunk.decode("utf-8", errors="replace"))
                    sys.stdout.flush()
            except (OSError, ValueError):
                # Keep draining `stream` to EOF even if stdout closed so the child never
                # deadlocks on a full pipe buffer.
                write_failed = True
    except (OSError, ValueError):
        pass


def run_step(label: str, command: list[str], environment: dict[str, str]) -> None:
    """Keep build output in BLEngine logs, retaining failure status and detail."""
    log = WORK_ROOT / "logs" / f"{label}.log"
    print(f"[android-bleng] {label}; log={log}", flush=True)
    install_sigterm = (
        hasattr(signal, "SIGTERM")
        and threading.current_thread() is threading.main_thread()
    )
    # Defer raising during handler install, child spawn, and teardown/restore so
    # Python's `signal.signal()` wrapper never aborts cleanup or leaves SIGTERM unrestored.
    defer_term = True
    pending_term: int | None = None

    def _stop_on_term(signum: int, _frame: FrameType | None) -> None:
        nonlocal defer_term, pending_term
        if defer_term:
            pending_term = signum
            return
        defer_term = True
        raise SystemExit(128 + signum)

    original_term = None
    process: subprocess.Popen[bytes] | None = None
    reader: threading.Thread | None = None
    # Exceed `tools.io.run_quiet`'s full 5 s SIGTERM + 5 s SIGKILL child-group drain
    # window so `run_quiet` always reaps `cargo`/`gradle` before being SIGKILLed itself.
    stop_grace = 12.0
    try:
        if install_sigterm:
            original_term = signal.signal(signal.SIGTERM, _stop_on_term)
            if pending_term is not None:
                raise SystemExit(128 + pending_term)
        try:
            try:
                process = host_command.start(
                    [
                        sys.executable,
                        "-m",
                        "tools.io.run_quiet",
                        *(
                            ["--no-tty", "--progress-seconds", "30"]
                            if os.name == "posix"
                            else []
                        ),
                        str(log),
                        "--",
                        *command,
                    ],
                    cwd=PROJECT_ROOT,
                    env=environment,
                )
                reader = threading.Thread(
                    target=_forward_stream,
                    args=(process.stdout,),
                    name=f"android-bleng-{label}-stdout",
                    daemon=True,
                )
                reader.start()
                defer_term = False
                try:
                    if pending_term is not None:
                        raise SystemExit(128 + pending_term)
                    process.wait(timeout=1800)
                finally:
                    defer_term = True
            except subprocess.TimeoutExpired:
                defer_term = True
                if install_sigterm:
                    signal.signal(signal.SIGTERM, signal.SIG_IGN)
                if process is not None:
                    host_command.stop(process, grace=stop_grace)
                raise RuntimeError(
                    f"{label} timed out after 1800s; see {log}"
                ) from None
            except BaseException:
                defer_term = True
                if install_sigterm:
                    signal.signal(signal.SIGTERM, signal.SIG_IGN)
                if process is not None:
                    host_command.stop(process, grace=stop_grace)
                raise
        finally:
            defer_term = True
            if reader is not None and reader.is_alive():
                reader.join(timeout=5.0)
            if (
                process is not None
                and process.stdout is not None
                and (reader is None or not reader.is_alive())
            ):
                with contextlib.suppress(OSError):
                    process.stdout.close()
    finally:
        defer_term = True
        if install_sigterm and original_term is not None:
            signal.signal(signal.SIGTERM, original_term)
    if pending_term is not None:
        raise SystemExit(128 + pending_term)
    if process.returncode:
        raise RuntimeError(
            f"{label} failed with exit code {process.returncode}; see {log}"
        )


def validate_bindings(root: Path) -> set[str]:
    """Read the ELF contract from the same Kotlin sources compiled by RN androidTest."""
    expected = {
        Path("dev/bleng_core/bleng_core.kt"),
        Path("dev/bleng_ffi/bleng_ffi.kt"),
    }
    actual = {path.relative_to(root) for path in root.rglob("*.kt")}
    if actual != expected:
        raise RuntimeError(f"unexpected BLEngine Kotlin files: {sorted(actual)}")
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
        raise RuntimeError("probe/test export in BLEngine ELF")
    if exports != expected:
        raise RuntimeError(
            f"BLEngine FFI export mismatch: missing={sorted(expected - exports)}, extra={sorted(exports - expected)}"
        )


def audit_aar(
    aar: Path,
    nm: Path,
    expected: set[str],
    *,
    library_name: str = DEFAULT_LIBRARY_NAME,
) -> None:
    """Allow only the Java seams, required Android packaging and one Rust image per ABI."""
    with zipfile.ZipFile(aar) as archive:
        validate_aar_payload(archive, library_name)
        for target in TARGETS:
            image = WORK_ROOT / "audit" / target.abi / library_name
            image.parent.mkdir(parents=True, exist_ok=True)
            data = archive.read(f"jni/{target.abi}/{library_name}")
            image.write_bytes(data)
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
            symbols = set(result.stdout.split())
            validate_symbols(symbols, expected)
            missing = REQUIRED_JNI_EXPORTS - symbols
            if missing:
                raise RuntimeError(
                    f"{target.abi} missing JNI exports: {sorted(missing)}"
                )
            (image.parent / "exports.txt").write_text(result.stdout, encoding="utf-8")
            print(
                f"bleng_elf_audit_{target.abi}=bleng_core+bleng_ffi single-image",
                flush=True,
            )


def gradle(project: Path, *tasks: str) -> list[str]:
    return [
        shutil.which("gradle") or "gradle",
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
        help="audit the already staged BLEngine AAR",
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
        with _package_lock():
            if args.audit_only:
                audit_maven(MAVEN_ROOT)
                audit_aar(
                    MAVEN_ROOT / ARTIFACT_PATH,
                    nm,
                    validate_bindings(GENERATED_ROOT / "kotlin"),
                    library_name=BLENG_LIBRARY_NAME,
                )
                return 0
            # Only this BLEngine lane's generated and published outputs are replaced.
            print("[android-bleng] resetting staging", flush=True)
            for root in (GENERATED_ROOT, MAVEN_ROOT):
                if root.exists():
                    shutil.rmtree(root)
            run_step(
                "host-library",
                [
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
                    "bleng_ffi.dll"
                    if sys.platform == "win32"
                    else "libbleng_ffi.dylib"
                    if sys.platform == "darwin"
                    else "libbleng_ffi.so"
                )
            )
            run_step(
                "generate-kotlin",
                [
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
                raise RuntimeError("published BLEngine AAR differs from audited build")
            audit_maven(MAVEN_ROOT)
            audit_aar(staged, nm, expected, library_name=BLENG_LIBRARY_NAME)
            print(f"bleng_android_aar={staged}")
            return 0
    except (
        OSError,
        RuntimeError,
        subprocess.SubprocessError,
        UnicodeDecodeError,
        zipfile.BadZipFile,
    ) as error:
        print(f"android-bleng: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
