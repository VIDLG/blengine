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

PROJECT_ROOT = Path(__file__).resolve().parents[2]

TARGET_BASE = Path(
    os.environ.get("CARGO_TARGET_DIR", PROJECT_ROOT / ".work" / "cargo-target")
)
XCFRAMEWORK_NAME = "BleHubUniFfiNative.xcframework"
SWIFT_MODULE_NAME = "BleHubUniFfi"


@dataclass(frozen=True)
class PackageLayout:
    manifest: Path
    target_dir: Path
    work_root: Path
    package_root: Path
    components: tuple[str, ...]
    static_library_name: str

    @property
    def bleng(self) -> bool:
        return self.components == ("blehub", "bleng", "bleng_supervisor")

    @property
    def bindings_root(self) -> Path:
        return self.work_root / "bindings"

    @property
    def libraries_root(self) -> Path:
        return self.work_root / "libraries"

    @property
    def headers_root(self) -> Path:
        return self.work_root / "headers"


def _package_layout(bleng: bool = False) -> PackageLayout:
    if bleng:
        return PackageLayout(
            manifest=PROJECT_ROOT / "crates" / "bleng-uniffi" / "Cargo.toml",
            target_dir=TARGET_BASE / "bleng-uniffi-apple",
            work_root=PROJECT_ROOT / ".work" / "bleng-uniffi-apple",
            package_root=PROJECT_ROOT / ".work" / "staged" / "apple-bleng",
            components=("blehub", "bleng", "bleng_supervisor"),
            static_library_name="libbleng_uniffi.a",
        )
    return PackageLayout(
        manifest=PROJECT_ROOT / "crates" / "blehub-uniffi" / "Cargo.toml",
        target_dir=TARGET_BASE / "blehub-uniffi-production",
        work_root=PROJECT_ROOT / ".work" / "blehub-uniffi-apple-production",
        package_root=PROJECT_ROOT / ".work" / "staged" / "apple-production",
        components=("blehub",),
        static_library_name="libblehub_uniffi.a",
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


RUST_TARGETS = (
    ("aarch64-apple-ios", "16.0", "IPHONEOS_DEPLOYMENT_TARGET"),
    ("aarch64-apple-ios-sim", "16.0", "IPHONEOS_DEPLOYMENT_TARGET"),
    ("x86_64-apple-ios", "16.0", "IPHONEOS_DEPLOYMENT_TARGET"),
    ("aarch64-apple-darwin", "13.0", "MACOSX_DEPLOYMENT_TARGET"),
    ("x86_64-apple-darwin", "13.0", "MACOSX_DEPLOYMENT_TARGET"),
)

PACKAGE_MANIFEST = """// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "BleHubUniFfi",
    platforms: [
        .iOS(.v16),
        .macOS(.v13),
    ],
    products: [
        .library(
            name: "BleHubUniFfi",
            targets: ["BleHubUniFfi"]
        ),
    ],
    targets: [
        .binaryTarget(
            name: "BleHubUniFfiNative",
            path: "BleHubUniFfiNative.xcframework"
        ),
        .target(
            name: "BleHubUniFfi",
            dependencies: ["BleHubUniFfiNative"],
            path: "Sources/BleHubUniFfi"
        ),
    ]
)
"""

#: Suffix of the bindings-only staging tree that sits next to a static package.
DESKTOP_BINDINGS_SUFFIX = "-bindings"

#: The C target's only compilation unit: SwiftPM needs an object per target.
DESKTOP_BINDINGS_C_SOURCE = """/* Header-only target: the C surface is the UniFFI header, so this file exists only to
   give SwiftPM a compilation unit. */
"""

DESKTOP_BINDINGS_MANIFEST = """// swift-tools-version: 5.9
import PackageDescription

// Bindings-only flavour of the staged UniFFI package: the Swift bindings and the C
// header, with NO Rust archive. A Rust process that already links `blehub` and then
// links the static flavour gets two copies of every `uniffi_*` symbol and two ticket
// registries, so the desktop host must build against this package and let the host
// binary supply the symbols. The RN/iOS direction keeps the static flavour.
let package = Package(
    name: "BleHubUniFfi",
    platforms: [
        .iOS(.v16),
        .macOS(.v13),
    ],
    products: [
        .library(
            name: "BleHubUniFfi",
            targets: ["BleHubUniFfi"]
        ),
    ],
    targets: [
        .target(
            name: "blehubFFI",
            path: "Sources/blehubFFI",
            publicHeadersPath: "include"
        ),
        .target(
            name: "BleHubUniFfi",
            dependencies: ["blehubFFI"],
            path: "Sources/BleHubUniFfi"
        ),
    ]
)
"""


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
    for target, deployment_target, environment_key in RUST_TARGETS:
        environment = os.environ.copy()
        environment[environment_key] = deployment_target
        environment["CARGO_TARGET_DIR"] = str(layout.target_dir)
        print(f"apple_uniffi_build_target={target}", flush=True)
        command = [
            cargo,
            "build",
            "--quiet",
            "--locked",
            "--manifest-path",
            str(layout.manifest),
            "--no-default-features",
            "--lib",
            "--release",
            "--target",
            target,
        ]
        _run(command, env=environment)
        library = layout.target_dir / target / "release" / layout.static_library_name
        if not library.is_file():
            raise RuntimeError(
                f"Cargo did not produce expected Apple archive: {library}"
            )


def _create_universal_archives(lipo: str, layout: PackageLayout) -> dict[str, Path]:
    library_name = layout.static_library_name
    slice_sources = {
        "ios-device": [
            layout.target_dir / "aarch64-apple-ios" / "release" / library_name
        ],
        "ios-simulator": [
            layout.target_dir / "aarch64-apple-ios-sim" / "release" / library_name,
            layout.target_dir / "x86_64-apple-ios" / "release" / library_name,
        ],
        "macos": [
            layout.target_dir / "aarch64-apple-darwin" / "release" / library_name,
            layout.target_dir / "x86_64-apple-darwin" / "release" / library_name,
        ],
    }
    archives: dict[str, Path] = {}
    for slice_name, sources in slice_sources.items():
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
    source = (
        layout.target_dir / "aarch64-apple-ios" / "release" / layout.static_library_name
    )
    environment = os.environ.copy()
    bindgen_target = "bleng-uniffi-bindgen" if layout.bleng else "blehub-uniffi-bindgen"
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


def _stage_headers(layout: PackageLayout) -> dict[str, Path]:
    header_roots: dict[str, Path] = {}
    for slice_name in ("ios-device", "ios-simulator", "macos"):
        destination = layout.headers_root / slice_name
        destination.mkdir(parents=True, exist_ok=True)
        for component in layout.components:
            header_name = f"{component}FFI.h"
            _ = shutil.copy2(
                layout.bindings_root / header_name, destination / header_name
            )
        _ = (destination / "module.modulemap").write_text(
            _module_map(layout.components), encoding="utf-8", newline="\n"
        )
        header_roots[slice_name] = destination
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
    for slice_name in ("ios-device", "ios-simulator", "macos"):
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


def _validate_component_symbols(
    nm: str, archives: dict[str, Path], layout: PackageLayout
) -> None:
    expected = set(layout.components)
    for slice_name, archive in archives.items():
        result = subprocess.run(
            [nm, "-gj", str(archive)],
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
                unexpected[0] if unexpected else result.stderr.strip().splitlines()[0]
            )
            raise RuntimeError(f"nm failed for {slice_name}: {detail}")
        actual: set[str] = set()
        for symbol in result.stdout.splitlines():
            if not symbol.startswith(("_uniffi_", "_ffi_")):
                continue
            if any(
                token in symbol.lower()
                for token in (
                    "ffi_test",
                    "ffitest",
                    "test_harness",
                    "foreignprobe",
                    "foreign_probe",
                    "asyncprobe",
                    "async_spike",
                )
            ):
                raise RuntimeError(
                    f"{slice_name} archive contains test-only UniFFI symbols"
                )
            # Generated family delimiters bound namespaces containing underscores.
            match = re.fullmatch(
                r"_uniffi_([a-z][a-z0-9_]*?)_(?:fn|checksum)_\w+"
                r"|_ffi_([a-z][a-z0-9_]*?)_"
                r"(?:uniffi_contract_version|rustbuffer_\w+|rust_future_\w+)",
                symbol,
            )
            if match is None:
                raise RuntimeError(f"unexpected {slice_name} UniFFI symbol: {symbol}")
            actual.add(match.group(1) or match.group(2))
        if actual != expected:
            raise RuntimeError(
                f"unexpected {slice_name} UniFFI components: "
                f"expected {sorted(expected)}, got {sorted(actual)}"
            )
    print("apple_uniffi_component_symbols=passed")


def _validate_architectures(lipo: str, archives: dict[str, Path]) -> None:
    expected = {
        "ios-device": {"arm64"},
        "ios-simulator": {"arm64", "x86_64"},
        "macos": {"arm64", "x86_64"},
    }
    for slice_name, archive in archives.items():
        result = subprocess.run(
            [lipo, "-archs", str(archive)],
            check=True,
            capture_output=True,
            text=True,
        )
        actual = set(result.stdout.strip().split())
        if actual != expected[slice_name]:
            message = (
                f"unexpected {slice_name} architectures: expected "
                f"{sorted(expected[slice_name])}, got {sorted(actual)}"
            )
            raise RuntimeError(message)
        print(f"apple_archive_{slice_name}_architectures={' '.join(sorted(actual))}")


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

    expected = {
        ("ios", None): {"arm64"},
        ("ios", "simulator"): {"arm64", "x86_64"},
        ("macos", None): {"arm64", "x86_64"},
    }
    if actual != expected:
        raise RuntimeError(
            f"unexpected XCFramework slices: expected {expected}, got {actual}"
        )

    modulemaps = sorted(xcframework.rglob("module.modulemap"))
    if len(modulemaps) != 3:
        raise RuntimeError(
            f"expected one module.modulemap per XCFramework slice, found {len(modulemaps)}"
        )
    expected_headers = {f"{component}FFI.h" for component in components}
    for modulemap in modulemaps:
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
    for component in layout.components:
        source_name = f"{component}.swift"
        _ = shutil.copy2(layout.bindings_root / source_name, source_root / source_name)
    _ = (layout.package_root / "Package.swift").write_text(
        PACKAGE_MANIFEST, encoding="utf-8", newline="\n"
    )
    _ = (layout.package_root / "BleHubUniFfi.flavor").write_text(
        "bleng\n" if layout.bleng else "production\n",
        encoding="utf-8",
        newline="\n",
    )
    _validate_xcframework(xcframework, layout.components)


def _write_desktop_bindings_package(
    layout: PackageLayout, header_roots: dict[str, Path]
) -> Path:
    """Stage the bindings-only package a Rust-owned process links against.

    `:param layout:` the package layout whose bindings and headers are already staged.
    `:param header_roots:` per-slice header directories from `_stage_headers`.
    `:returns:` the bindings-only package root.

    The static package ships `libblehub_uniffi.a`, which carries its own copy of
    `blehub` and of the UniFFI scaffolding. A Rust binary that already links `blehub`
    and then links that archive gets two definitions of every `uniffi_*` symbol; the
    linker keeps one of each, and the two ticket registries can disagree, so the
    backend handoff is no longer single-owner. This package ships the Swift bindings
    and the C header only.
    """
    root = layout.package_root.with_name(
        layout.package_root.name + DESKTOP_BINDINGS_SUFFIX
    )
    shutil.rmtree(root, ignore_errors=True)

    sources = root / "Sources" / SWIFT_MODULE_NAME
    sources.mkdir(parents=True)
    for component in layout.components:
        source_name = f"{component}.swift"
        _ = shutil.copy2(layout.bindings_root / source_name, sources / source_name)

    header_target = root / "Sources" / "blehubFFI"
    headers = header_target / "include"
    headers.mkdir(parents=True)
    for header in sorted(header_roots["macos"].iterdir()):
        _ = shutil.copy2(header, headers / header.name)
    _ = (header_target / "empty.c").write_text(
        DESKTOP_BINDINGS_C_SOURCE, encoding="utf-8", newline="\n"
    )

    _ = (root / "Package.swift").write_text(
        DESKTOP_BINDINGS_MANIFEST, encoding="utf-8", newline="\n"
    )
    _ = (root / "BleHubUniFfi.flavor").write_text(
        "production-bindings\n", encoding="utf-8", newline="\n"
    )

    # Fail closed if a future change reintroduces a Rust archive here: this package
    # exists precisely to contain none.
    archives = sorted(root.rglob("*.a")) + sorted(root.rglob("*.xcframework"))
    if archives:
        raise RuntimeError(
            f"the desktop bindings package must not contain a Rust archive: {archives}"
        )
    return root


def main() -> int:
    if sys.platform != "darwin":
        raise SystemExit("BleHub UniFFI Apple packaging requires macOS and Xcode")

    parser = argparse.ArgumentParser(
        description="Package the BleHub UniFFI library for Apple"
    )
    _ = parser.add_argument(
        "--bleng",
        action="store_true",
        help="build the two-component BLeng package",
    )
    arguments = parser.parse_args()
    layout = _package_layout(arguments.bleng)

    cargo = _required_executable("cargo")
    lipo = _required_executable("lipo")
    nm = _required_executable("nm")
    xcodebuild = _required_executable("xcodebuild")

    with _package_lock(layout):
        shutil.rmtree(layout.work_root, ignore_errors=True)
        shutil.rmtree(layout.package_root, ignore_errors=True)
        layout.bindings_root.mkdir(parents=True, exist_ok=True)

        _build_rust_slices(cargo, layout)
        archives = _create_universal_archives(lipo, layout)
        _generate_bindings(cargo, layout)
        header_roots = _stage_headers(layout)
        xcframework = _create_xcframework(xcodebuild, archives, header_roots, layout)
        _validate_architectures(lipo, archives)
        _validate_component_symbols(nm, archives, layout)
        _write_swift_package(xcframework, layout)
        flavor = "bleng" if layout.bleng else "production"
        print(f"blehub_uniffi_apple_{flavor}_package={layout.package_root}")
        if not layout.bleng:
            bindings = _write_desktop_bindings_package(layout, header_roots)
            print(f"blehub_uniffi_apple_{flavor}_bindings_package={bindings}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
