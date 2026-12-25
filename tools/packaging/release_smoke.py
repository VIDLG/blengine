"""Run an isolated consumer against verified release or development npm tarballs."""

from __future__ import annotations

import argparse
import json
import lzma
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zlib
from pathlib import Path

from tools.packaging import dist
from tools.packaging.release_assets import ARCHIVES

CONSUMER = Path("tests/consumers/packaged")
CONTRACT = Path("testkits/facade-contract.json")
PACKAGES = tuple(item.package for item in ARCHIVES if item.kind == "npm")


def _blengine_dependencies(package: dict) -> set[str]:
    names = set()
    for section in (
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ):
        deps = package.get(section, {})
        if not isinstance(deps, dict):
            raise dist.PackageError(f"invalid {section} in package.json")
        for name, spec in deps.items():
            if not isinstance(spec, str):
                raise dist.PackageError(f"invalid {section} spec for {name}")
            if name.startswith("@blengine/") or spec.startswith("npm:@blengine/"):
                names.add(name)
    return names


def _package_json(archive: tarfile.TarFile) -> dict:
    try:
        dist._validate_tar_members(
            archive, root_name="package", label=str(archive.name or "npm tarball")
        )
        manifest = archive.extractfile("package/package.json")
        if manifest is None:
            raise dist.PackageError(f"missing package.json in {archive.name}")
        parsed = json.load(manifest)
    except (
        KeyError,
        UnicodeDecodeError,
        json.JSONDecodeError,
        *dist._TAR_ERRORS,
    ) as error:
        raise dist.PackageError(
            f"invalid package.json in {archive.name}: {error}"
        ) from error
    if not isinstance(parsed, dict):
        raise dist.PackageError(f"package.json in {archive.name} must be a JSON object")
    return parsed


def _development_assets(root: Path) -> dict[str, tuple[Path, dict]]:
    assets = {}
    for name in PACKAGES:
        matches = list((root / name).glob("*/manifest.json"))
        if len(matches) != 1 or matches[0].is_symlink():
            raise dist.PackageError(f"expected one development manifest for {name}")
        path = matches[0]
        manifest = dist._load_json_object(path, f"development manifest for {name}")
        if manifest.get("name") != name or not path.resolve().is_relative_to(
            root.resolve()
        ):
            raise dist.PackageError(f"invalid development manifest for {name}")
        assets[name] = (path.parent, manifest)
    if len({directory.name for directory, _ in assets.values()}) != 1:
        raise dist.PackageError("development npm packages have different versions")
    return assets


def _release_assets(root: Path) -> dict[str, tuple[Path, dict]]:
    if not dist.verify_release(root)["releases"]:
        raise dist.PackageError("no release export; run just package::release first")
    release = next(p for p in (root / dist.RELEASE_DIRECTORY).iterdir() if p.is_dir())
    index = dist._load_json_object(release / dist.RELEASE_INDEX, dist.RELEASE_INDEX)
    assets = {}
    for name in PACKAGES:
        matches = [
            a
            for a in index.get("assets", [])
            if isinstance(a, dict) and a.get("package") == name
        ]
        if len(matches) != 1 or matches[0].get("kind") != "npm":
            raise dist.PackageError(f"expected one npm release asset for {name}")
        entry = matches[0]
        assets[name] = (release, {**entry, "name": name, "tarball": entry["asset"]})
    return assets


def _stage_assets(root: Path, scratch: Path, *, development: bool) -> dict[str, Path]:
    assets = _development_assets(root) if development else _release_assets(root)
    tarballs = {}
    for name, (directory, manifest) in assets.items():
        asset = manifest.get("tarball")
        if (
            manifest.get("kind") != "npm"
            or manifest.get("version") != directory.name
            or not isinstance(asset, str)
            or Path(asset).name != asset
            or not asset.endswith(".tgz")
            or directory.is_symlink()
            or not {"sha256", "bytes"} <= manifest.keys()
        ):
            raise dist.PackageError(f"invalid npm asset for {name}: {asset}")
        asset_path = dist._safe_child(directory, asset, f"npm asset for {name}")
        if not asset_path.is_file():
            raise dist.PackageError(f"invalid npm asset for {name}: {asset}")

        # Verify the exact copies pnpm will install, even if dist changes during smoke.
        target = scratch / "dist" / name / directory.name / asset
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(asset_path, target)
        dist.verify_npm(target.parent, manifest)
        # Even a warm cache or registry access must not hide an internal dependency.
        with tarfile.open(target) as archive:
            extra = _blengine_dependencies(_package_json(archive))
            if extra:
                raise dist.PackageError(f"{name} depends on {sorted(extra)}")
        tarballs[name] = target
    return tarballs


def _stage_consumer(scratch: Path, specs: dict[str, str]) -> Path:
    source = dist.PROJECT_ROOT / CONSUMER
    host = scratch / CONSUMER
    shutil.copytree(
        source / "src", host / "src", ignore=shutil.ignore_patterns("node_modules")
    )
    for file in ("tsconfig.json", "jest.config.js"):
        shutil.copyfile(source / file, host / file)
    (scratch / CONTRACT).parent.mkdir(parents=True)
    shutil.copyfile(dist.PROJECT_ROOT / CONTRACT, scratch / CONTRACT)

    package = json.loads((source / "package.json").read_text("utf-8"))
    if _blengine_dependencies(package) != set(specs):
        raise dist.PackageError("packaged consumer does not match staged npm packages")
    package["dependencies"].update(specs)
    # Keep only the two explicit checks, not any install or pre/post hooks.
    package["scripts"] = {k: package["scripts"][k] for k in ("typecheck", "test")}
    (host / "package.json").write_text(json.dumps(package), encoding="utf-8")
    return host


def _verify_installed(host: Path, tarballs: dict[str, Path]) -> None:
    for name, tarball in tarballs.items():
        installed = host / "node_modules" / name
        with tarfile.open(tarball) as archive:
            declared = _package_json(archive)
            metadata = installed / "package.json"
            if not metadata.is_file():
                raise dist.PackageError(f"missing installed {name}/package.json")
            actual = dist._load_json_object(metadata, f"installed {name}/package.json")
            for field in (
                "name",
                "version",
                "main",
                "exports",
                "types",
                "react-native",
            ):
                if actual.get(field) != declared.get(field):
                    raise dist.PackageError(
                        f"installed {name}/package.json {field} differs from {tarball.name}"
                    )
            main = declared.get("main")
            entry = dist._safe_child(installed, main, f"main entry for {name}")
            if entry == installed:
                raise dist.PackageError(f"invalid main entry for {name}: {main!r}")
            try:
                member = archive.getmember(
                    (Path("package") / entry.relative_to(installed)).as_posix()
                )
                stream = archive.extractfile(member) if member.isfile() else None
                expected_bytes = stream.read() if stream is not None else None
            except (KeyError, *dist._TAR_ERRORS) as error:
                raise dist.PackageError(
                    f"missing or corrupt {name}/{main} in {tarball.name}: {error}"
                ) from error
            if (
                expected_bytes is None
                or not entry.is_file()
                or entry.read_bytes() != expected_bytes
            ):
                raise dist.PackageError(
                    f"installed {name}/{main} does not match {tarball.name}"
                )


def smoke(
    root: Path, *, allow_registry: bool = False, development: bool = False
) -> None:
    with tempfile.TemporaryDirectory(prefix="bleng-release-smoke-") as tmp:
        scratch = Path(tmp).resolve()
        if scratch.is_relative_to(dist.PROJECT_ROOT):
            raise dist.PackageError("set TMPDIR outside the checkout for release-smoke")
        tarballs = _stage_assets(root, scratch, development=development)
        specs = {
            name: f"file:../../../{path.relative_to(scratch).as_posix()}"
            for name, path in tarballs.items()
        }
        host = _stage_consumer(scratch, specs)
        env = os.environ.copy()
        env.pop("NODE_PATH", None)
        env.pop("NODE_OPTIONS", None)
        env["PATH"] = os.pathsep.join(
            p for p in os.get_exec_path() if "node_modules" not in Path(p).parts
        )
        policy = ["--offline"]
        if allow_registry:
            policy = ["--prefer-offline"] if development else []
        subprocess.run(
            ["pnpm", "install", *policy, "--ignore-scripts"],
            cwd=host,
            env=env,
            check=True,
        )
        _verify_installed(host, tarballs)
        for script in ("typecheck", "test"):
            subprocess.run(["pnpm", "run", script], cwd=host, env=env, check=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument(
        "--dist", type=Path, default=os.environ.get("BLENG_DIST", dist.DEFAULT_DIST)
    )
    parser.add_argument(
        "--development", action="store_true", help="use packed npm manifests"
    )
    policy = parser.add_mutually_exclusive_group()
    policy.add_argument(
        "--allow-registry", action="store_true", help="allow fetching dependencies"
    )
    policy.add_argument(
        "--offline",
        action="store_false",
        dest="allow_registry",
        help="require cached dependencies",
    )
    args = parser.parse_args()
    try:
        smoke(
            args.dist, allow_registry=args.allow_registry, development=args.development
        )
    except (
        dist.PackageError,
        OSError,
        ValueError,
        EOFError,
        zlib.error,
        lzma.LZMAError,
        tarfile.TarError,
        subprocess.CalledProcessError,
    ) as error:
        print(f"release-smoke: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
