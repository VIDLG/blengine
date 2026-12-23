from __future__ import annotations

import argparse
import os
import plistlib
import re
import shutil
import subprocess
import sys
from collections.abc import Iterator
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path
from typing import cast

from tools.packaging.release_assets import (  # noqa: F401 - canonical re-exports
    IOS_DEPLOYMENT,
    SLICES,
    AppleSlice,
)

PROJECT_ROOT = Path(__file__).resolve().parents[2]

TARGET_BASE = Path(
    os.environ.get("CARGO_TARGET_DIR", PROJECT_ROOT / ".work" / "cargo-target")
)
XCFRAMEWORK_NAME = "BlengFfiNative.xcframework"
SWIFT_MODULE_NAME = "BlengFfi"


@dataclass(frozen=True)
class PackageLayout:
    manifest: Path
    target_dir: Path
    work_root: Path
    package_root: Path
    components: tuple[str, ...]
    static_library_name: str

    def cargo_target_dir(self, spec: AppleSlice) -> Path:
        # Cargo can reuse dependency objects across deployment target changes.
        return self.target_dir / f"{spec.platform}-{spec.deployment[0]}"

    def archive(self, spec: AppleSlice, target: str) -> Path:
        return (
            self.cargo_target_dir(spec) / target / "release" / self.static_library_name
        )

    @property
    def bindings_root(self) -> Path:
        return self.work_root / "bindings"

    @property
    def libraries_root(self) -> Path:
        return self.work_root / "libraries"

    @property
    def headers_root(self) -> Path:
        return self.work_root / "headers"


def _package_layout() -> PackageLayout:
    """The unified BLEngine layout (`bleng_core` + `bleng_ffi`) is the sole Apple UniFFI image."""
    return PackageLayout(
        manifest=PROJECT_ROOT / "crates" / "bleng-ffi" / "Cargo.toml",
        target_dir=TARGET_BASE / "bleng-ffi-apple",
        work_root=PROJECT_ROOT / ".work" / "bleng-ffi-apple",
        package_root=PROJECT_ROOT / ".work" / "staged" / "apple-bleng",
        components=("bleng_core", "bleng_ffi"),
        static_library_name="libbleng_ffi.a",
    )


@contextmanager
def _package_lock(layout: PackageLayout) -> Iterator[None]:
    """Serialize builders that clean and repopulate one shared staging tree."""
    if sys.platform != "darwin":
        yield
        return

    import fcntl

    lock_path = layout.work_root.parent / f"{layout.work_root.name}.lock"
    lock_path.parent.mkdir(parents=True, exist_ok=True)
    with lock_path.open("a+", encoding="utf-8") as lock:
        print(f"apple_package_lock=waiting path={lock_path}", flush=True)
        fcntl.flock(lock.fileno(), fcntl.LOCK_EX)
        try:
            print(f"apple_package_lock=acquired path={lock_path}", flush=True)
            yield
        finally:
            fcntl.flock(lock.fileno(), fcntl.LOCK_UN)


PACKAGE_MANIFEST_PATH = (
    PROJECT_ROOT / "crates" / "bleng-ffi" / "apple" / "Package.swift"
)
PACKAGE_MANIFEST = PACKAGE_MANIFEST_PATH.read_text(encoding="utf-8")


def _required_executable(name: str) -> str:
    executable = shutil.which(name)
    if executable is None:
        raise RuntimeError(f"missing required macOS executable: {name}")
    return executable


def _run(command: list[str], *, env: dict[str, str] | None = None) -> None:
    result = subprocess.run(
        command,
        check=False,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    if result.returncode != 0:
        print("+", " ".join(command), file=sys.stderr, flush=True)
        _ = sys.stderr.write(result.stdout)
        _ = result.check_returncode()


def _build_rust_slices(cargo: str, layout: PackageLayout) -> None:
    targets = (
        (spec, target) for spec in SLICES.values() for target in spec.targets.values()
    )
    for spec, target in targets:
        deployment_target, environment_key = spec.deployment
        environment = os.environ.copy()
        environment[environment_key] = deployment_target
        if spec.platform == "macos":
            # Some Xcode linkers produce an unaligned LINKEDIT string pool in
            # stripped host proc macros. Leave the shipped target profile alone.
            environment["CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_DEBUG"] = "1"
            environment["CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP"] = "none"
        environment["CARGO_TARGET_DIR"] = str(layout.cargo_target_dir(spec))
        print(f"apple_uniffi_build_target={target}", flush=True)
        command = [
            cargo,
            "build",
            "--quiet",
            "--locked",
            "--manifest-path",
            str(layout.manifest),
            "--no-default-features",
            "--features",
            "native-apple-owner",
            "--lib",
            "--release",
            "--target",
            target,
        ]
        _run(command, env=environment)
        library = layout.archive(spec, target)
        if not library.is_file():
            raise RuntimeError(
                f"Cargo did not produce expected Apple archive: {library}"
            )


def _create_universal_archives(lipo: str, layout: PackageLayout) -> dict[str, Path]:
    library_name = layout.static_library_name
    archives: dict[str, Path] = {}
    for slice_name, spec in SLICES.items():
        sources = [layout.archive(spec, target) for target in spec.targets.values()]
        destination = layout.libraries_root / slice_name / library_name
        destination.parent.mkdir(parents=True, exist_ok=True)
        if len(sources) == 1:
            _ = shutil.copy2(sources[0], destination)
        else:
            _run(
                [
                    lipo,
                    "-create",
                    *(str(source) for source in sources),
                    "-output",
                    str(destination),
                ]
            )
        archives[slice_name] = destination
    return archives


def _expected_binding_files(components: tuple[str, ...]) -> set[str]:
    return {
        f"{component}{suffix}"
        for component in components
        for suffix in (".swift", "FFI.h", "FFI.modulemap")
    }


def _validate_generated_surface(layout: PackageLayout) -> None:
    expected = _expected_binding_files(layout.components)
    actual = {path.name for path in layout.bindings_root.iterdir() if path.is_file()}
    if actual != expected:
        raise RuntimeError(
            "unexpected Apple UniFFI binding surface: expected "
            + f"{sorted(expected)}, got {sorted(actual)}"
        )

    forbidden = (
        "FfiTest",
        "ffi_test",
        "ffiTest",
        "test_harness",
        "BlengForeignProbe",
        "ForeignProbeError",
        "AsyncProbe",
    )
    for path in layout.bindings_root.iterdir():
        if path.is_file():
            source = path.read_text(encoding="utf-8")
            if any(token in source for token in forbidden):
                raise RuntimeError(
                    f"Apple UniFFI binding contains a test-only symbol: {path}"
                )


def _generate_bindings(cargo: str, layout: PackageLayout) -> None:
    device = SLICES["ios-device"]
    source = layout.archive(device, device.targets["arm64"])
    environment = os.environ.copy()
    bindgen_target = "bleng-ffi-bindgen"
    environment["CARGO_TARGET_DIR"] = str(TARGET_BASE / bindgen_target)
    _run(
        [
            cargo,
            "run",
            "--quiet",
            "--locked",
            "--manifest-path",
            str(layout.manifest),
            "--no-default-features",
            "--features",
            "bindgen",
            "--bin",
            "uniffi-bindgen",
            "--",
            "generate",
            str(source),
            "--language",
            "swift",
            "--out-dir",
            str(layout.bindings_root),
            "--no-format",
        ],
        env=environment,
    )
    required = [
        layout.bindings_root / name
        for name in _expected_binding_files(layout.components)
    ]
    missing = [path for path in required if not path.is_file()]
    if missing:
        raise RuntimeError(
            f"UniFFI did not generate expected Apple bindings: {missing}"
        )
    _validate_generated_surface(layout)


def _module_map(components: tuple[str, ...]) -> str:
    return "".join(
        f'module {component}FFI {{\n    header "{component}FFI.h"\n    export *\n}}\n'
        for component in components
    )


HEADER_NAMESPACE = "BlengFfiNative"


def _stage_headers(layout: PackageLayout) -> dict[str, Path]:
    header_roots: dict[str, Path] = {}
    for slice_name in SLICES:
        root = layout.headers_root / slice_name
        # Namespace static-library XCFramework headers and `module.modulemap` under
        # `Headers/BlengFfiNative/` so Xcode's `ProcessXCFramework` never collides with
        # other static-library XCFrameworks (e.g. React Native 0.89's
        # `ReactNativeHeaders.xcframework/Headers/module.modulemap`).
        destination = root / HEADER_NAMESPACE
        destination.mkdir(parents=True, exist_ok=True)
        for component in layout.components:
            header_name = f"{component}FFI.h"
            _ = shutil.copy2(
                layout.bindings_root / header_name, destination / header_name
            )
        _ = (destination / "module.modulemap").write_text(
            _module_map(layout.components), encoding="utf-8", newline="\n"
        )
        header_roots[slice_name] = root
    return header_roots


def _create_xcframework(
    xcodebuild: str,
    archives: dict[str, Path],
    header_roots: dict[str, Path],
    layout: PackageLayout,
) -> Path:
    layout.package_root.mkdir(parents=True, exist_ok=True)
    destination = layout.package_root / XCFRAMEWORK_NAME
    command = [xcodebuild, "-create-xcframework"]
    for slice_name in SLICES:
        command.extend(
            [
                "-library",
                str(archives[slice_name]),
                "-headers",
                str(header_roots[slice_name]),
            ]
        )
    command.extend(["-output", str(destination)])
    _run(command)
    _canonicalize_xcframework_info(destination)
    return destination


def _canonicalize_xcframework_info(xcframework: Path) -> None:
    """Stabilize Xcode's slice ordering without discarding any metadata."""
    info_path = xcframework / "Info.plist"
    info_value = cast(object, plistlib.loads(info_path.read_bytes()))
    if not isinstance(info_value, dict):
        raise TypeError("XCFramework Info.plist is not a dictionary")
    info = cast(dict[str, object], info_value)
    libraries_value = info.get("AvailableLibraries")
    if not isinstance(libraries_value, list):
        raise TypeError("XCFramework Info.plist has no AvailableLibraries array")

    libraries: dict[str, dict[str, object]] = {}
    for library_value in cast(list[object], libraries_value):
        if not isinstance(library_value, dict):
            raise TypeError("XCFramework contains an invalid library entry")
        library = cast(dict[str, object], library_value)
        identifier = library.get("LibraryIdentifier")
        if not isinstance(identifier, str) or not identifier.strip():
            raise TypeError(
                "XCFramework library entry has an invalid LibraryIdentifier"
            )
        if identifier in libraries:
            raise RuntimeError(f"duplicate XCFramework LibraryIdentifier: {identifier}")
        libraries[identifier] = library

    # Xcode may reorder AvailableLibraries even with fixed -library arguments.
    info["AvailableLibraries"] = [libraries[key] for key in sorted(libraries)]
    info_path.write_bytes(plistlib.dumps(info, fmt=plistlib.FMT_XML, sort_keys=True))


def _require_archives(archives: dict[str, Path]) -> None:
    if archives.keys() != SLICES.keys():
        raise RuntimeError(
            f"unexpected Apple archives: expected {sorted(SLICES)}, got {sorted(archives)}"
        )


REQUIRED_RETENTION_SYMBOLS = frozenset(
    {
        "_bleng_central_retain",
        "_bleng_central_retire",
        "_bleng_central_finalize_owner",
    }
)
FORBIDDEN_SYMBOL_TOKENS = (
    "ffi_test",
    "ffitest",
    "test_harness",
    "foreignprobe",
    "foreign_probe",
    "asyncprobe",
    "async_spike",
)
HEADER_SYMBOL_PATTERN = re.compile(r"\b(?:uniffi|ffi)_[a-z][a-z0-9_]+\b(?=\s*\()")


def _header_uniffi_symbols(layout: PackageLayout) -> set[str]:
    symbols: set[str] = set()
    for component in layout.components:
        header = layout.bindings_root / f"{component}FFI.h"
        if not header.is_file():
            raise RuntimeError(f"missing generated Apple UniFFI header: {header}")
        declared = HEADER_SYMBOL_PATTERN.findall(header.read_text(encoding="utf-8"))
        if not declared:
            raise RuntimeError(
                f"generated Apple UniFFI header declares no symbols: {header}"
            )
        symbols.update(f"_{name}" for name in declared)
    return symbols


def _validate_component_symbols(
    nm: str,
    archives: dict[str, Path],
    layout: PackageLayout,
    *,
    expected_symbols: set[str] | None = None,
) -> None:
    _require_archives(archives)
    expected = set(layout.components)
    # A fat archive can otherwise hide a missing export behind the host architecture.
    checks = ((name, arch) for name, spec in SLICES.items() for arch in spec.targets)
    for slice_name, arch in checks:
        result = subprocess.run(
            [nm, "-arch", arch, "-gjU", str(archives[slice_name])],
            check=False,
            capture_output=True,
            text=True,
        )
        # Apple nm reports LLVM bitcode version errors for Rust stdlib members
        # while still listing the exported Mach-O symbols. Do not hide other
        # errors, or accept an empty symbol table as successful inspection.
        known_diagnostics = ("Unknown attribute kind (105)", "no symbols")
        unexpected = [
            line
            for line in result.stderr.splitlines()
            if line.strip() and not any(kind in line for kind in known_diagnostics)
        ]
        if unexpected or (result.returncode != 0 and not result.stdout.strip()):
            detail = (
                unexpected[0] if unexpected else result.stderr.strip() or "no output"
            )
            raise RuntimeError(f"nm failed for {slice_name} ({arch}): {detail}")
        defined_symbols = {
            line.strip() for line in result.stdout.splitlines() if line.strip()
        }
        for symbol in sorted(defined_symbols):
            if any(token in symbol.lower() for token in FORBIDDEN_SYMBOL_TOKENS):
                raise RuntimeError(
                    f"{slice_name} ({arch}) archive contains test-only UniFFI symbols: {symbol}"
                )
        missing_retention = REQUIRED_RETENTION_SYMBOLS - defined_symbols
        if missing_retention:
            raise RuntimeError(
                f"{slice_name} ({arch}) archive missing required retention symbols: "
                f"{sorted(missing_retention)}"
            )
        actual: set[str] = set()
        actual_uniffi: set[str] = set()
        for symbol in defined_symbols:
            if not symbol.startswith(("_uniffi_", "_ffi_")):
                continue
            # Generated family delimiters bound namespaces containing underscores.
            match = re.fullmatch(
                r"_uniffi_([a-z][a-z0-9_]*?)_(?:fn|checksum)_\w+"
                r"|_ffi_([a-z][a-z0-9_]*?)_"
                r"(?:uniffi_contract_version|rustbuffer_\w+|rust_future_\w+)",
                symbol,
            )
            if match is None:
                raise RuntimeError(
                    f"unexpected {slice_name} UniFFI symbol ({arch}): {symbol}"
                )
            actual.add(match.group(1) or match.group(2))
            actual_uniffi.add(symbol)
        if actual != expected:
            raise RuntimeError(
                f"unexpected {slice_name} UniFFI components ({arch}): "
                f"expected {sorted(expected)}, got {sorted(actual)}"
            )
        if expected_symbols is not None and actual_uniffi != expected_symbols:
            missing = sorted(expected_symbols - actual_uniffi)
            extra = sorted(actual_uniffi - expected_symbols)
            raise RuntimeError(
                f"unexpected {slice_name} UniFFI symbol surface ({arch}): "
                f"missing={missing[:5]} ({len(missing)}), extra={extra[:5]} ({len(extra)})"
            )
    print("apple_uniffi_component_symbols=passed")


def _validate_architectures(lipo: str, archives: dict[str, Path]) -> None:
    _require_archives(archives)
    for slice_name, archive in archives.items():
        expected = set(SLICES[slice_name].targets)
        result = subprocess.run(
            [lipo, "-archs", str(archive)],
            check=True,
            capture_output=True,
            text=True,
        )
        actual = set(result.stdout.strip().split())
        if actual != expected:
            message = (
                f"unexpected {slice_name} architectures: expected "
                f"{sorted(expected)}, got {sorted(actual)}"
            )
            raise RuntimeError(message)
        print(f"apple_archive_{slice_name}_architectures={' '.join(sorted(actual))}")


def _version(value: str) -> tuple[int, int, int]:
    match = re.fullmatch(r"([0-9]+)(?:\.([0-9]+)(?:\.([0-9]+))?)?", value)
    if match is None:
        raise ValueError(f"invalid deployment version: {value!r}")
    major, minor, patch = match.groups(default="0")
    return int(major), int(minor), int(patch)


def _check_macos_load_commands(output: str, arch: str, minimum: str) -> None:
    # otool emits a separate archive(member): block for each Mach-O object.
    # Older Intel objects use LC_VERSION_MIN_MACOSX instead of LC_BUILD_VERSION.
    preamble, *members = re.split(r"(?m)^(?=\S.*\):$)", output)
    if not members or (
        preamble.strip() and not re.fullmatch(r"Archive : .+", preamble.strip())
    ):
        raise RuntimeError(
            f"invalid macOS {arch} otool output: missing archive members"
        )
    limit = _version(minimum)
    for member in members:
        name, _, commands = member.partition("\n")
        context = f"macOS {arch} {name}"
        kinds = re.findall(
            r"(?m)^[ \t]*cmd[ \t]+(LC_BUILD_VERSION|LC_VERSION_MIN_\w+)[ \t]*$",
            commands,
        )
        if kinds == ["LC_BUILD_VERSION"]:
            platforms = re.findall(r"(?m)^[ \t]*platform\b(.*)$", commands)
            if len(platforms) != 1 or platforms[0].strip().lower() not in (
                "1",
                "macos",
            ):
                raise RuntimeError(f"{context} unexpected Mach-O platform {platforms}")
            field = "minos"
        elif kinds == ["LC_VERSION_MIN_MACOSX"]:
            field = "version"
        else:
            raise RuntimeError(f"{context} invalid deployment load commands {kinds}")
        values = re.findall(rf"(?m)^[ \t]*{field}\b(.*)$", commands)
        try:
            (value,) = values
            actual = _version(value.strip())
        except ValueError as error:
            raise RuntimeError(f"{context} invalid {field} {values}") from error
        if actual > limit:
            raise RuntimeError(
                f"{context} {field} {value.strip()} exceeds deployment target {minimum}"
            )


def _validate_macos_deployment(xcrun: str, archives: dict[str, Path]) -> None:
    _require_archives(archives)
    spec = SLICES["macos"]
    for arch in spec.targets:
        result = subprocess.run(
            [xcrun, "otool", "-arch", arch, "-l", str(archives["macos"])],
            check=True,
            capture_output=True,
            text=True,
        )
        if result.stderr.strip():
            raise RuntimeError(
                f"otool failed for macOS {arch}: {result.stderr.strip()}"
            )
        _check_macos_load_commands(result.stdout, arch, spec.deployment[0])
        print(f"apple_archive_macos_{arch}_deployment_target={spec.deployment[0]}")


def _validate_xcframework(xcframework: Path, components: tuple[str, ...]) -> None:
    info_path = xcframework / "Info.plist"
    with info_path.open("rb") as info_file:
        info_value = cast(object, plistlib.load(info_file))
    if not isinstance(info_value, dict):
        raise TypeError("XCFramework Info.plist is not a dictionary")
    info = cast(dict[str, object], info_value)
    libraries_value = info.get("AvailableLibraries")
    if not isinstance(libraries_value, list):
        raise TypeError("XCFramework Info.plist has no AvailableLibraries array")

    libraries = cast(list[object], libraries_value)
    actual: dict[tuple[str, str | None], set[str]] = {}
    header_paths: list[tuple[object, object]] = []
    for library_value in libraries:
        if not isinstance(library_value, dict):
            raise TypeError("XCFramework contains an invalid library entry")
        library = cast(dict[str, object], library_value)
        platform = library.get("SupportedPlatform")
        variant = library.get("SupportedPlatformVariant")
        architectures_value = library.get("SupportedArchitectures")
        if not isinstance(platform, str) or not isinstance(architectures_value, list):
            raise TypeError("XCFramework library entry has invalid platform metadata")
        if variant is not None and not isinstance(variant, str):
            raise TypeError("XCFramework library entry has an invalid variant")
        architecture_values = cast(list[object], architectures_value)
        if not all(
            isinstance(architecture, str) for architecture in architecture_values
        ):
            raise TypeError("XCFramework library entry has invalid architectures")
        architectures = cast(list[str], architecture_values)
        key = (platform, variant)
        if key in actual:
            raise RuntimeError(f"duplicate XCFramework slice: {key}")
        actual[key] = set(architectures)
        header_paths.append(
            (library.get("LibraryIdentifier"), library.get("HeadersPath"))
        )

    expected = {
        (spec.platform, spec.variant): set(spec.targets) for spec in SLICES.values()
    }
    if actual != expected:
        raise RuntimeError(
            f"unexpected XCFramework slices: expected {expected}, got {actual}"
        )

    expected_maps: set[Path] = set()
    for identifier, headers in header_paths:
        if not isinstance(identifier, str) or headers != "Headers":
            raise RuntimeError(f"invalid XCFramework header location for {identifier}")
        expected_maps.add(
            xcframework / identifier / "Headers" / HEADER_NAMESPACE / "module.modulemap"
        )
    modulemaps = set(xcframework.rglob("module.modulemap"))
    if len(modulemaps) != len(SLICES) or modulemaps != expected_maps:
        raise RuntimeError(
            f"expected one namespaced module.modulemap per XCFramework slice, "
            f"found {sorted(modulemaps)}"
        )
    expected_headers = {f"{component}FFI.h" for component in components}
    for modulemap in sorted(modulemaps):
        if modulemap.read_text(encoding="utf-8") != _module_map(components):
            raise RuntimeError(f"unexpected XCFramework modulemap: {modulemap}")
        actual_headers = {path.name for path in modulemap.parent.glob("*.h")}
        if actual_headers != expected_headers:
            raise RuntimeError(
                f"unexpected XCFramework headers in {modulemap.parent}: "
                f"expected {sorted(expected_headers)}, got {sorted(actual_headers)}"
            )
    print("apple_xcframework_slices=passed")


def _write_swift_package(xcframework: Path, layout: PackageLayout) -> None:
    source_root = layout.package_root / "Sources" / SWIFT_MODULE_NAME
    source_root.mkdir(parents=True, exist_ok=True)
    # Xcode searches include/, not include/BlengFfiNative/. SwiftPM loads the
    # system target map explicitly; its headers forward to the selected slice.
    modules = source_root.parent / "BlengFfiModules"
    modules.mkdir(exist_ok=True)
    _ = (modules / "module.modulemap").write_text(
        _module_map(layout.components), encoding="utf-8", newline="\n"
    )
    for component in layout.components:
        header = f"{component}FFI.h"
        _ = (modules / header).write_text(
            f"#include <{HEADER_NAMESPACE}/{header}>\n", encoding="utf-8", newline="\n"
        )
        source_name = f"{component}.swift"
        _ = shutil.copy2(layout.bindings_root / source_name, source_root / source_name)
    _ = (layout.package_root / "Package.swift").write_text(
        PACKAGE_MANIFEST, encoding="utf-8", newline="\n"
    )
    _ = (layout.package_root / "BlengFfi.flavor").write_text(
        "bleng\n",
        encoding="utf-8",
        newline="\n",
    )
    _validate_xcframework(xcframework, layout.components)


def main() -> int:
    if sys.platform != "darwin":
        raise SystemExit("BLEngine UniFFI Apple packaging requires macOS and Xcode")

    parser = argparse.ArgumentParser(
        description="Package the BLEngine UniFFI library for Apple"
    )
    parser.parse_args()
    layout = _package_layout()

    cargo = _required_executable("cargo")
    lipo = _required_executable("lipo")
    nm = _required_executable("nm")
    xcrun = _required_executable("xcrun")
    xcodebuild = _required_executable("xcodebuild")

    with _package_lock(layout):
        shutil.rmtree(layout.work_root, ignore_errors=True)
        shutil.rmtree(layout.package_root, ignore_errors=True)
        layout.bindings_root.mkdir(parents=True, exist_ok=True)

        _build_rust_slices(cargo, layout)
        archives = _create_universal_archives(lipo, layout)
        _validate_architectures(lipo, archives)
        _validate_macos_deployment(xcrun, archives)
        _generate_bindings(cargo, layout)
        _validate_component_symbols(
            nm,
            archives,
            layout,
            expected_symbols=_header_uniffi_symbols(layout),
        )
        header_roots = _stage_headers(layout)
        xcframework = _create_xcframework(xcodebuild, archives, header_roots, layout)
        _write_swift_package(xcframework, layout)
        print(f"bleng_ffi_apple_package={layout.package_root}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
