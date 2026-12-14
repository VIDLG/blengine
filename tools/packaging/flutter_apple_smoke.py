"""Build an isolated macOS Flutter app from matching, already packed DEV artifacts."""

import argparse
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

from tools.packaging import dist

ANCHOR_CHECK = (
    dist.PROJECT_ROOT / "integrations/flutter-bleng/scripts/generate-ios-ffi-anchor.py"
)
APP_NAME = "bleng_archive_smoke"


def _unpack(root: Path, scratch: Path) -> Path:
    version = dist._default_version()
    pub_dir = root / "flutter_bleng" / version
    apple_dir = root / "bleng-apple" / version
    pub = dist.verify_package(pub_dir)
    apple = dist.verify_package(apple_dir)
    for manifest, kind, name in (
        (pub, "pub", "flutter_bleng"),
        (apple, "swiftpm", "bleng-apple"),
    ):
        if (manifest["kind"], manifest["name"], manifest["version"]) != (
            kind,
            name,
            version,
        ):
            raise dist.PackageError(f"expected {name} {version} ({kind})")

    package = scratch / "flutter_bleng"
    with tarfile.open(pub_dir / pub["tarball"]) as archive:
        archive.extractall(scratch, filter="data")
    swift = package / "macos/flutter_bleng"
    framework = f"{dist.APPLE_TARGET}.xcframework"
    if dist.read_swift_package(swift).binary_targets != (
        (dist.APPLE_TARGET, f"apple/{framework}"),
    ):
        raise dist.PackageError("expected the DEV macOS local SwiftPM binary target")
    targets = apple["package"]["binary_targets"]
    if (
        len(targets) != 1
        or targets[0]["name"] != dist.APPLE_TARGET
        or targets[0]["path"] != f"BlengFfi/{framework}"
    ):
        raise dist.PackageError("expected the packed BlengFfiNative XCFramework")
    source = apple_dir / dist.SWIFTPM_PAYLOAD / targets[0]["path"]
    shutil.copytree(
        source, swift / "apple" / framework, copy_function=dist.copy_file_cow
    )
    print(
        f"flutter-apple-smoke: {version} pub_sha256={pub['sha256']} apple={source}",
        flush=True,
    )
    return package


def _environment(scratch: Path) -> dict[str, str]:
    home, temp = scratch / "home", scratch / "tmp"
    home.mkdir()
    temp.mkdir()
    signing = scratch / "adhoc.xcconfig"
    signing.write_text(
        "CODE_SIGN_STYLE = Manual\nCODE_SIGN_IDENTITY = -\nDEVELOPMENT_TEAM =\n",
        encoding="utf-8",
    )
    # Retain the offline package cache, but isolate Xcode, Flutter settings and
    # native asset hooks from the caller's credentials and dylib overrides.
    env = {
        key: os.environ[key]
        for key in ("PATH", "LANG", "DEVELOPER_DIR")
        if key in os.environ
    }
    env.update(
        HOME=str(home),
        CFFIXED_USER_HOME=str(home),
        TMPDIR=str(temp),
        PUB_CACHE=os.environ.get("PUB_CACHE", str(Path.home() / ".pub-cache")),
        XCODE_XCCONFIG_FILE=str(signing),
        FLUTTER_SWIFT_PACKAGE_MANAGER="true",
        CI="true",
        GIT_TERMINAL_PROMPT="0",
        GIT_ALLOW_PROTOCOL="file",
        DART_SUPPRESS_ANALYTICS="true",
    )
    return env


def smoke(root: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="bleng-flutter-apple-") as tmp:
        scratch = Path(tmp).resolve()
        if scratch.is_relative_to(dist.PROJECT_ROOT):
            raise dist.PackageError(
                "set TMPDIR outside the checkout for macos-archive-smoke"
            )
        package = _unpack(root, scratch)
        env = _environment(scratch)
        app = scratch / APP_NAME

        def run(*args: str | Path, cwd: Path = app) -> None:
            subprocess.run(args, cwd=cwd, env=env, check=True, stdin=subprocess.DEVNULL)

        flutter = ("flutter", "--no-version-check", "--suppress-analytics")
        run(
            *flutter,
            "create",
            "--empty",
            "--no-pub",
            "--offline",
            "--platforms=macos",
            APP_NAME,
            cwd=scratch,
        )
        (app / "pubspec.yaml").write_text(
            f"name: {APP_NAME}\n"
            "publish_to: none\n"
            "environment:\n  sdk: '>=3.10.0 <4.0.0'\n"
            "dependencies:\n  flutter:\n    sdk: flutter\n"
            "  flutter_bleng:\n    path: ../flutter_bleng\n",
            encoding="utf-8",
        )
        (app / "lib/main.dart").write_text(
            "import 'package:flutter/widgets.dart';\n"
            "import 'package:flutter_bleng/flutter_bleng.dart';\n"
            "void main() => runApp(Text('$BlengCentral', textDirection: TextDirection.ltr));\n",
            encoding="utf-8",
        )
        run(*flutter, "pub", "get", "--offline")
        for configuration in ("Debug", "Release"):
            print(f"flutter-apple-smoke: {configuration}", flush=True)
            run(*flutter, "build", "macos", "--no-pub", f"--{configuration.lower()}")
            bundle = (
                app / "build/macos/Build/Products" / configuration / f"{APP_NAME}.app"
            )
            run(
                sys.executable,
                ANCHOR_CHECK,
                "--check",
                "--generated-dir",
                package / "lib/src/generated",
                "--output",
                package
                / "macos/flutter_bleng/Sources/CBlengFfiAnchor/bleng_ffi_anchor.c",
                "--macos-app",
                bundle,
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--dist", type=Path, default=dist.DEFAULT_DIST)
    try:
        smoke(parser.parse_args().dist)
    except (
        dist.PackageError,
        OSError,
        ValueError,
        tarfile.TarError,
        subprocess.CalledProcessError,
    ) as error:
        raise SystemExit(f"flutter-apple-smoke: {error}") from error
