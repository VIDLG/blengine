"""Compile the formal source/local-package RN iOS host and its native contract tests via SwiftPM.

This is build-only, not a clean npm tarball or artifact-only consumer gate.
Dependencies, ubrn-generated glue, and the combined Apple image must already
be prepared by the explicit host-check, bleng-check, and staging recipes.
"""

from __future__ import annotations

import argparse
import fcntl
import json
import os
import platform
import re
import shutil
import subprocess
from collections.abc import Generator
from contextlib import contextmanager
from pathlib import Path

from tools.platform.ios import preflight as ios_preflight
from tools.platform.ios import signing_identity

ROOT = Path(__file__).resolve().parents[2]
HOST_ROOT = ROOT / "tests/consumers/react-native-bleng"
IOS_ROOT = HOST_ROOT / "ios"
FORMAL_PACKAGE_ROOT = HOST_ROOT / "node_modules/@blengine/react-native-bleng"
FORMAL_PACKAGE_SWIFT = FORMAL_PACKAGE_ROOT / "Package.swift"
FORMAL_SPM_IMAGE = FORMAL_PACKAGE_ROOT / "apple/BlengFfiNative.xcframework"
RN_STAGED_ROOT = (
    Path(
        os.environ.get(
            "BLEHUB_APPLE_BLENG_STAGING_ROOT",
            str(ROOT / ".work/staged/apple-bleng"),
        )
    )
    .expanduser()
    .absolute()
)
XCODE_ENV_LOCAL = IOS_ROOT / ".xcode.env.local"
HOST_SCHEME = "BleHubBlengHost"
HOST_XCODEPROJ = IOS_ROOT / f"{HOST_SCHEME}.xcodeproj"
HOST_PROJECT = HOST_XCODEPROJ / "project.pbxproj"
SPM_SETUP_SCRIPT = HOST_ROOT / "node_modules/react-native/scripts/setup-apple-spm.js"
SPM_AUTOLINKING_MANIFEST = IOS_ROOT / "build/generated/autolinking/Package.swift"
SPM_XCFRAMEWORKS_MANIFEST = IOS_ROOT / "build/xcframeworks/Package.swift"
HOST_DERIVED_DATA = IOS_ROOT / "build/simulator-derived"
NATIVE_TEST_SOURCE = (
    IOS_ROOT / "BleHubBlengHostNativeTests/BleHubBlengHostNativeTests.swift"
)
LOG_ROOT = ROOT / ".work/logs"
SPM_LOG = LOG_ROOT / "react-native-bleng-ios-spm-sync.log"
BUILD_LOCK = ROOT / ".work/react-native-bleng-ios-consumer/spm-build.lock"
HOST_LOG = LOG_ROOT / "react-native-bleng-ios-native-test-build.log"
DEVICE_DERIVED_DATA = IOS_ROOT / "build/device-derived"
DEVICE_LOG = LOG_ROOT / "react-native-bleng-ios-device-build.log"
DEVICE_BUILD_SECONDS = 2700.0
DEVICE_BUNDLE_SUFFIX = "bleng-rn-host"
STAGED_FILES = (
    "Package.swift",
    "Sources/BlengFfi/bleng_core.swift",
    "Sources/BlengFfi/bleng_ffi.swift",
    "BlengFfiNative.xcframework/Info.plist",
    *(
        f"BlengFfiNative.xcframework/{variant}/{name}"
        for variant in ("ios-arm64", "ios-arm64_x86_64-simulator")
        for name in (
            "libbleng_ffi.a",
            "Headers/BlengFfiNative/bleng_coreFFI.h",
            "Headers/BlengFfiNative/bleng_ffiFFI.h",
            "Headers/BlengFfiNative/module.modulemap",
        )
    ),
)


class BlengIOSConsumerError(RuntimeError):
    """The build-only formal consumer boundary could not be validated."""


def _require_executable(name: str) -> str:
    executable = shutil.which(name)
    if executable is None:
        raise BlengIOSConsumerError(f"missing required executable: {name}")
    return executable


def _write_xcode_node_binary(node: str, *, path: Path | None = None) -> None:
    """Pin the resolved node binary for Xcode's React Native script build phases."""
    target = XCODE_ENV_LOCAL if path is None else path
    desired = f"export NODE_BINARY={node}\n"
    try:
        if target.is_file() and target.read_text(encoding="utf-8") == desired:
            return
    except (OSError, UnicodeError):
        pass
    target.write_text(desired, encoding="utf-8", newline="\n")


def _run(
    command: list[str],
    *,
    cwd: Path,
    log: Path,
    timeout: int,
    env: dict[str, str] | None = None,
) -> None:
    log.parent.mkdir(parents=True, exist_ok=True)
    failure = ""
    with log.open("w", encoding="utf-8") as output:
        try:
            result = subprocess.run(
                command,
                cwd=cwd,
                stdin=subprocess.DEVNULL,
                stdout=output,
                stderr=subprocess.STDOUT,
                text=True,
                check=False,
                timeout=timeout,
                env=env,
            )
        except subprocess.TimeoutExpired:
            failure = f"command timed out after {timeout}s"
        else:
            if result.returncode:
                failure = f"command failed with exit code {result.returncode}"
    if failure:
        tail = "\n".join(
            log.read_text(encoding="utf-8", errors="replace").splitlines()[-80:]
        )
        raise BlengIOSConsumerError(f"{failure}; full log: {log}\n{tail}")


@contextmanager
def _build_lock() -> Generator[None, None, None]:
    """Serialize this owner's SwiftPM sync and build; never adopt another writer."""
    BUILD_LOCK.parent.mkdir(parents=True, exist_ok=True)
    fd = os.open(BUILD_LOCK, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "a") as stream:
        try:
            fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise BlengIOSConsumerError(
                "formal iOS build owner is already active"
            ) from error
        try:
            yield
        finally:
            fcntl.flock(stream, fcntl.LOCK_UN)


def _installed_rn_version() -> str:
    package_json = HOST_ROOT / "node_modules/react-native/package.json"
    try:
        package = json.loads(package_json.read_text(encoding="utf-8"))
        version = package["version"]
        if not isinstance(version, str) or not re.fullmatch(
            r"[0-9]+\.[0-9]+\.[0-9]+(?:[-+].*)?", version
        ):
            raise ValueError
    except (OSError, UnicodeError, ValueError, TypeError, KeyError) as error:
        raise BlengIOSConsumerError(
            "cannot determine installed React Native version"
        ) from error
    return version


def validate_formal_spm_package() -> None:
    """Verify the formal RN package and generated SwiftPM autolinking manifest."""
    if not FORMAL_PACKAGE_SWIFT.is_file():
        raise BlengIOSConsumerError(
            f"missing formal RN SwiftPM manifest: {FORMAL_PACKAGE_SWIFT}"
        )
    if not (FORMAL_SPM_IMAGE / "Info.plist").is_file():
        raise BlengIOSConsumerError(
            f"missing staged SwiftPM binaryTarget XCFramework: {FORMAL_SPM_IMAGE}"
        )
    package_text = FORMAL_PACKAGE_SWIFT.read_text(encoding="utf-8")
    for token in ("BlengReactNative", "BlengFfiNative", "ReactHeaders"):
        if token not in package_text:
            raise BlengIOSConsumerError(
                f"formal Package.swift is missing expected symbol {token!r}"
            )
    if not SPM_AUTOLINKING_MANIFEST.is_file():
        raise BlengIOSConsumerError(
            f"missing generated SwiftPM autolinking manifest: {SPM_AUTOLINKING_MANIFEST}; "
            "run with --refresh-spm"
        )
    autolinking_text = SPM_AUTOLINKING_MANIFEST.read_text(encoding="utf-8")
    if "BlengReactNative" not in autolinking_text:
        raise BlengIOSConsumerError(
            "generated SwiftPM autolinking manifest does not include BlengReactNative"
        )
    if not SPM_XCFRAMEWORKS_MANIFEST.is_file():
        raise BlengIOSConsumerError(
            f"missing generated React Native SwiftPM xcframeworks manifest: {SPM_XCFRAMEWORKS_MANIFEST}; "
            "run with --refresh-spm"
        )


def _prepare_spm(
    *,
    node: str,
    refresh_spm: bool,
    environment: dict[str, str],
) -> None:
    """Sync React Native 0.89+ SwiftPM autolinking and prebuilt XCFramework slots.

    Ordinary builds pass `--download skip` so they never perform silent network downloads;
    passing `--refresh-spm` allows `--download auto` to fetch missing RN XCFramework caches.
    """
    download_mode = "auto" if refresh_spm else "skip"
    _run(
        [
            node,
            str(SPM_SETUP_SCRIPT),
            "update",
            "--yes",
            "--download",
            download_mode,
        ],
        cwd=HOST_ROOT,
        log=SPM_LOG,
        timeout=600 if refresh_spm else 180,
        env=environment,
    )


def build(*, refresh_spm: bool = False) -> None:
    if platform.system() != "Darwin":
        raise BlengIOSConsumerError("formal iOS consumer build requires macOS")
    with _build_lock():
        _build_locked(refresh_spm=refresh_spm)


def _build_locked(*, refresh_spm: bool) -> None:
    required = (
        HOST_PROJECT,
        NATIVE_TEST_SOURCE,
        FORMAL_PACKAGE_ROOT / "package.json",
        FORMAL_PACKAGE_SWIFT,
        FORMAL_PACKAGE_ROOT / "ios/NativeBlengBridge.h",
        FORMAL_PACKAGE_ROOT / "ios/NativeBlengBridge.mm",
        FORMAL_PACKAGE_ROOT / "cpp/generated/bleng_ffi.cpp",
        FORMAL_PACKAGE_ROOT / "cpp/generated/bleng_core.cpp",
        SPM_SETUP_SCRIPT,
        *(RN_STAGED_ROOT / rel for rel in STAGED_FILES),
    )
    missing = [str(path) for path in required if not path.is_file()]
    if missing:
        raise BlengIOSConsumerError(
            "formal host/native contract inputs are incomplete: " + ", ".join(missing)
        )
    _installed_rn_version()
    node = _require_executable("node")
    _write_xcode_node_binary(node)
    env = dict(
        os.environ,
        BLEHUB_APPLE_BLENG_STAGING_ROOT=str(RN_STAGED_ROOT),
    )
    _prepare_spm(node=node, refresh_spm=refresh_spm, environment=env)
    validate_formal_spm_package()
    xcodebuild = _require_executable("xcodebuild")
    unsigned = [
        "-configuration",
        "Debug",
        "-sdk",
        "iphonesimulator",
        "-destination",
        "generic/platform=iOS Simulator",
        "CODE_SIGNING_ALLOWED=NO",
        "CODE_SIGNING_REQUIRED=NO",
    ]
    _run(
        [
            xcodebuild,
            "-project",
            str(HOST_XCODEPROJ),
            "-scheme",
            HOST_SCHEME,
            "-derivedDataPath",
            str(HOST_DERIVED_DATA),
            *unsigned,
            "-only-testing:BleHubBlengHostNativeTests",
            "build-for-testing",
        ],
        cwd=IOS_ROOT,
        log=HOST_LOG,
        timeout=300,
        env=env,
    )
    products = HOST_DERIVED_DATA / "Build/Products/Debug-iphonesimulator"
    for executable in (
        products / f"{HOST_SCHEME}.app" / HOST_SCHEME,
        products / "BleHubBlengHostNativeTests.xctest/BleHubBlengHostNativeTests",
    ):
        if not executable.is_file() or executable.stat().st_size == 0:
            raise BlengIOSConsumerError(
                f"missing formal host/test executable: {executable}"
            )
    print(f"bleng_formal_host_native_test_derived_data={HOST_DERIVED_DATA}", flush=True)


def signed_bundle_id(signing: dict) -> str:
    """Derive the signed bundle id from the resolved local provisioning profile pattern."""
    pattern = signing["application_identifier"]
    if pattern.endswith("*"):
        return pattern[:-1] + DEVICE_BUNDLE_SUFFIX
    return pattern


def build_device(*, device: str, refresh_spm: bool = False) -> Path:
    """Produce one signed physical-device App via SwiftPM for this device's local profile."""
    build(refresh_spm=refresh_spm)
    signing = ios_preflight.development_signing(device)
    bundle_id = signed_bundle_id(signing)
    xcodebuild = _require_executable("xcodebuild")
    command = [
        xcodebuild,
        "-project",
        str(HOST_XCODEPROJ),
        "-scheme",
        HOST_SCHEME,
        "-configuration",
        "Release",
        "-sdk",
        "iphoneos",
        "-destination",
        f"platform=iOS,id={signing['device']}",
        "-derivedDataPath",
        str(DEVICE_DERIVED_DATA),
        *(
            [
                "CODE_SIGN_STYLE=Automatic",
                "CODE_SIGN_IDENTITY=Apple Development",
                f"DEVELOPMENT_TEAM={signing['team']}",
            ]
            if signing["profile_is_xcode_managed"]
            else [
                "CODE_SIGN_STYLE=Manual",
                f"CODE_SIGN_IDENTITY={signing['identity']}",
                f"DEVELOPMENT_TEAM={signing['team']}",
                f"PROVISIONING_PROFILE_SPECIFIER={signing['profile']}",
            ]
        ),
        f"PRODUCT_BUNDLE_IDENTIFIER={bundle_id}",
        "ONLY_ACTIVE_ARCH=YES",
        "build",
    ]
    env = dict(
        os.environ,
        BLEHUB_APPLE_BLENG_STAGING_ROOT=str(RN_STAGED_ROOT),
    )
    signing_identity.run_signed_build(
        command,
        DEVICE_LOG,
        env=env,
        cwd=IOS_ROOT,
        timeout=DEVICE_BUILD_SECONDS,
    )
    products = DEVICE_DERIVED_DATA / "Build/Products/Release-iphoneos"
    app = products / f"{HOST_SCHEME}.app"
    executable = app / HOST_SCHEME
    if not executable.is_file() or executable.stat().st_size == 0:
        raise BlengIOSConsumerError(
            f"missing signed device executable: {executable}; see {DEVICE_LOG}"
        )
    if not (app / "embedded.mobileprovision").is_file():
        raise BlengIOSConsumerError(
            f"signed device App carries no provisioning profile: {app}"
        )
    ios_preflight.require_prebuilt(app, device=signing["device"])
    print(f"bleng_formal_host_device_app={app}", flush=True)
    print(f"bleng_formal_host_device_bundle_id={bundle_id}", flush=True)
    print(f"bleng_formal_host_device_signed_by={signing['identity']}", flush=True)
    return app


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--refresh-spm",
        action="store_true",
        help="allow SwiftPM artifact cache downloads during setup-apple-spm update; ordinary builds stay offline",
    )
    parser.add_argument(
        "--device",
        help=(
            "build a signed App for this physical UDID instead of the unsigned simulator "
            "one; requires local Team/identity/profile material and no Apple account"
        ),
    )
    args = parser.parse_args(argv)
    try:
        if args.device is None:
            build(refresh_spm=args.refresh_spm)
        else:
            build_device(device=args.device, refresh_spm=args.refresh_spm)
    except BlengIOSConsumerError as error:
        parser.exit(1, f"formal iOS consumer: {error}\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
