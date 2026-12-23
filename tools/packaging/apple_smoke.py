"""Build the packed BlengFfi package for iOS Simulator and macOS in isolation."""

import argparse
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

from tools.packaging import dist


def smoke(root: Path) -> None:
    source = root / "bleng-apple" / dist._default_version()
    if source.is_symlink():
        raise dist.PackageError(f"refusing symlinked package directory: {source}")
    dist.verify_package(source)
    with tempfile.TemporaryDirectory(prefix="bleng-apple-smoke-") as tmp:
        scratch = Path(tmp).resolve()
        if scratch.is_relative_to(dist.PROJECT_ROOT):
            raise dist.PackageError("set TMPDIR outside the checkout for apple-smoke")
        packed = shutil.copytree(source, scratch / "artifact", symlinks=True)
        manifest = dist.verify_package(packed)
        if manifest["kind"] != "swiftpm" or manifest["package"]["name"] != "BlengFfi":
            raise dist.PackageError(
                f"expected the BlengFfi SwiftPM package in {source}"
            )
        package = packed / dist.SWIFTPM_PAYLOAD / "BlengFfi"
        home, temp = scratch / "home", scratch / "tmp"
        home.mkdir()
        temp.mkdir()
        env = os.environ.copy()
        env.update(HOME=str(home), CFFIXED_USER_HOME=str(home), TMPDIR=str(temp))
        print(f"apple-smoke: {source} -> {package}", flush=True)
        for platform in ("iOS Simulator", "macOS"):
            subprocess.run(
                [
                    "xcodebuild",
                    "-scheme",
                    "BlengFfi",
                    "-destination",
                    f"generic/platform={platform}",
                    "-derivedDataPath",
                    str(scratch / f"DerivedData-{platform}"),
                    "-disableAutomaticPackageResolution",
                    "-skipPackageUpdates",
                    "-disablePackageRepositoryCache",
                    "-packageAuthorizationProvider",
                    "netrc",
                    "CODE_SIGNING_ALLOWED=NO",
                    "CODE_SIGNING_REQUIRED=NO",
                    "build",
                ],
                cwd=package,
                env=env,
                check=True,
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
        subprocess.CalledProcessError,
    ) as error:
        raise SystemExit(f"apple-smoke: {error}") from error
