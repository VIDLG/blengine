"""Build the signed device `build-for-testing` products one native lane runs.

The lane itself never builds, signs or installs: it takes a signed `.app` and the manifest that
names it. This entry produces exactly those two things from the formal host project, using only
signing material already on this Mac (the same resolver the App device build uses), and prints the
tree digest the lane will refuse to run without.

It does not install, launch, register a device or touch an Apple account.
"""

from __future__ import annotations

import argparse
import plistlib
import re
import subprocess
import sys
from pathlib import Path

from tools.io import host_command
from tools.platform.ios import preflight as ios_preflight
from tools.platform.ios.app_artifact import fingerprint as tree_sha256
from tools.react_native.ios_consumer import (
    DEVICE_BUILD_SECONDS,
    DEVICE_DERIVED_DATA,
    HOST_SCHEME,
    HOST_XCODEPROJ,
    IOS_ROOT,
    NATIVE_TEST_TARGET,
    _build_lock,
    build,
    signed_bundle_id,
)

# The signed product may carry a UI-test bundle (the scene lane) or the native contract bundle;
# both are embedded in the App's PlugIns, which is where the installed product looks for them.
TEST_BUNDLES = (
    f"{ios_preflight.RN_UI_TEST_TARGET}.xctest",
    f"{NATIVE_TEST_TARGET}.xctest",
)

DERIVED_DATA = DEVICE_DERIVED_DATA
# Debug, not Release: this target uses `@testable import BlengReactNative`, which needs a
# module built with `-enable-testing`. A Release build has testability off by default, and the
# failure reads as "Unable to resolve Swift module dependency to a compatible module" — i.e. it
# looks like a missing slice, not a configuration choice. Testability is a property of the test
# harness here, not of the App under test.
CONFIGURATION = "Debug"
PRODUCTS = DERIVED_DATA / f"Build/Products/{CONFIGURATION}-iphoneos"


def _device_manifest(app: Path) -> Path | None:
    # DerivedData can span host renames, simulator builds and SDK upgrades.
    sdk = plistlib.loads((app / "Info.plist").read_bytes()).get("DTSDKName")
    if not isinstance(sdk, str) or not re.fullmatch(
        r"iphoneos[0-9]+(?:\.[0-9]+)*", sdk
    ):
        return None
    manifest = app.parent.parent / f"{HOST_SCHEME}_{sdk}-arm64.xctestrun"
    return manifest if manifest.is_file() and not manifest.is_symlink() else None


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--device", help="physical iPhone UDID (required unless --app is provided)"
    )
    parser.add_argument(
        "--refresh-spm",
        choices=("true", "false"),
        default="false",
        help=(
            "allow downloading missing SwiftPM RN XCFramework caches before building; "
            "ordinary builds reuse local caches offline"
        ),
    )
    parser.add_argument(
        "--app", type=Path, help="report the identity of this App instead of building"
    )
    args = parser.parse_args(argv)
    if args.app is not None:
        return _report(args.app)
    if not args.device:
        parser.error("--device is required unless --app is provided")
    try:
        # The same SwiftPM preparation the signed App build performs: staged image,
        # autolinking sync, then the project.
        build(refresh_spm=args.refresh_spm == "true")
        signing = ios_preflight.development_signing(args.device)
        bundle_id = signed_bundle_id(signing)
    except (OSError, ValueError, RuntimeError) as error:
        print(f"formal_ios_device_test_build=failed error={error}", file=sys.stderr)
        return 2
    # A profile's own shape decides how it may be consumed; follow what the resolver
    # reported instead of assuming one kind. Nothing here requests a provisioning update.
    code_signing = (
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
    )
    command = [
        "xcodebuild",
        "-project",
        str(HOST_XCODEPROJ),
        "-scheme",
        HOST_SCHEME,
        "-configuration",
        CONFIGURATION,
        "-sdk",
        "iphoneos",
        "-destination",
        f"platform=iOS,id={signing['device']}",
        "-derivedDataPath",
        str(DERIVED_DATA),
        *code_signing,
        f"PRODUCT_BUNDLE_IDENTIFIER={bundle_id}",
        "ONLY_ACTIVE_ARCH=YES",
        # Explicit, so a project-level default cannot silently disable `@testable import`.
        "ENABLE_TESTABILITY=YES",
        "build-for-testing",
    ]
    try:
        with _build_lock():
            completed = host_command.run(
                command,
                cwd=IOS_ROOT,
                timeout=DEVICE_BUILD_SECONDS,
                check=False,
            )
    except (
        host_command.HostCommandError,
        subprocess.TimeoutExpired,
        RuntimeError,
    ) as error:
        print(f"formal_ios_device_test_build=failed error={error}", file=sys.stderr)
        return 2
    if completed.returncode:
        tail = "\n".join((completed.stdout or "").splitlines()[-80:])
        if tail:
            print(tail, file=sys.stderr)
        print(
            f"formal_ios_device_test_build=failed exit={completed.returncode}",
            file=sys.stderr,
        )
        return 2
    app = PRODUCTS / f"{HOST_SCHEME}.app"

    if not app.is_dir():
        print(
            f"formal_ios_device_test_build=failed error=missing app: {app}",
            file=sys.stderr,
        )
        return 2
    # A hosted test bundle is embedded in the App's PlugIns, which is also where the installed
    # product looks for it; a logic-test bundle sits beside the App instead.
    bundle = next(
        (
            candidate
            for name in TEST_BUNDLES
            for candidate in (app / "PlugIns" / name, PRODUCTS / name)
            if candidate.exists()
        ),
        None,
    )
    if bundle is None:
        print(
            "formal_ios_device_test_build=failed error=no test bundle ("
            + ", ".join(TEST_BUNDLES)
            + ") next to or inside the App",
            file=sys.stderr,
        )
        return 2
    xctestrun = _device_manifest(app)
    if xctestrun is None:
        print(
            f"formal_ios_device_test_build=failed error=no matching xctestrun for {app}",
            file=sys.stderr,
        )
        return 2
    return _report(app, xctestrun=xctestrun)


def _report(app: Path, *, xctestrun: Path | None = None) -> int:
    if not app.is_dir() or app.is_symlink():
        print(
            f"formal_ios_device_test_build=failed error=missing App: {app}",
            file=sys.stderr,
        )
        return 2
    if not (app / "embedded.mobileprovision").is_file():
        print(
            "formal_ios_device_test_build=failed error=App is not signed",
            file=sys.stderr,
        )
        return 2
    print(f"formal_ios_device_app={app}")
    print(f"formal_ios_device_app_tree_sha256={tree_sha256(app)}")
    if xctestrun is not None:
        print(f"formal_ios_device_xctestrun={xctestrun}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
