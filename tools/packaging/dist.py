"""Build and verify one distributable package under `dist/`.

**Why `dist/` and not `.work/staged`.** `.work/` is a build cache: machine-local, deletable, no
manifest, and it holds tool output (`android/.cxx`, `.gradle`, `site/`) that must never reach an
integrator. `dist/` is the *deliverable*: one directory per package name and version, the payload in
the ecosystem's own shape, and one `manifest.json` that answers "which artifact do I install, and
where did it come from" without reading this file or a justfile.

The manifest identifies each package kind:

| kind | payload | who installs it |
|---|---|---|
| `npm` | a `pnpm pack` tarball | pnpm/npm |
| `pub` | a deterministic `.tar.gz` Flutter FFI plugin archive | pub / Flutter |
| `maven` | a local Maven repository (`<group path>/<artifact>/<version>/…`) | Gradle |
| `swiftpm` | local SwiftPM test tree (`Package.swift` + XCFramework + Swift sources) | CI and native tests. Only the XCFramework ZIP ships. |
| `cli` | verified Apple Silicon executable in a versioned `.tar.gz` | macOS CLI and MCP users |

Packing does not publish anything; `private: true` is recorded as-is for development packages.

**Why `pnpm pack` for npm.** `npm pack` exits with `Exit handler never called!` on this host (npm 11
+ node 26), and pnpm already reads the same `files` allowlist. The allowlist is the first line of
defence — this tool is the second: it *re-derives* what the payload contains and refuses caches,
absolute paths and checkout-relative references.

**Why a local Maven repository.** Staging writes `dev.blengine:bleng` into `.work/staged/android-bleng-maven`.
An integrator wants one `maven { url }`, so the payload is a repository directory whose relative
layout is the coordinate itself — switching to a hosted Maven repository later changes only the
repository URL, not the dependency coordinate.
"""

from __future__ import annotations

import argparse
import fnmatch
import hashlib
import json
import lzma
import plistlib
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import urllib.parse
import zipfile
import zlib
from dataclasses import dataclass
from pathlib import Path, PurePosixPath
from xml.parsers.expat import ExpatError

_TAR_ERRORS = (tarfile.TarError, OSError, EOFError, zlib.error, lzma.LZMAError)
_ZIP_ERRORS = (
    zipfile.BadZipFile,
    OSError,
    EOFError,
    zlib.error,
    lzma.LZMAError,
    NotImplementedError,
)


def _load_json_object(path: Path, label: str) -> dict:
    _check_regular_file(path, f"invalid {label} {path}: not a regular file")
    try:
        parsed = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as error:
        raise PackageError(f"invalid {label} {path}: {error}") from error
    if not isinstance(parsed, dict):
        raise PackageError(f"{label} must be a JSON object: {path}")
    return parsed


def _check_regular_file(path: Path, missing_message: str) -> None:
    """Require `path` to be a non-symlink regular file; wrap `OSError` as `PackageError`."""
    try:
        if path.is_symlink() or not path.is_file():
            raise PackageError(missing_message)
    except OSError as error:
        raise PackageError(f"cannot inspect {path}: {error}") from error


def _check_package_dir(directory: Path) -> Path:
    """Require a non-symlink package directory carrying a non-symlink regular `manifest.json`."""
    try:
        if directory.is_symlink() or not directory.is_dir():
            raise PackageError(f"package directory must not be a symlink: {directory}")
        manifest_path = directory / "manifest.json"
        if manifest_path.is_symlink() or not manifest_path.is_file():
            raise PackageError(f"no manifest.json in {directory}")
    except OSError as error:
        raise PackageError(
            f"cannot inspect package directory {directory}: {error}"
        ) from error
    return manifest_path


def _validate_single_segment(value: object, label: str) -> str:
    if (
        not isinstance(value, str)
        or not value
        or value in {".", ".."}
        or "/" in value
        or "\\" in value
        or any(ch.isspace() or ord(ch) < 0x20 or ord(ch) == 0x7F for ch in value)
        or Path(value).name != value
    ):
        raise PackageError(f"invalid {label}: {value!r}")
    return value


def _validate_package_name(
    value: object, *, kind: str, label: str = "package name"
) -> str:
    if not isinstance(value, str) or not value:
        raise PackageError(f"invalid {label}: {value!r}")
    if value.lower() == RELEASE_DIRECTORY:
        raise PackageError(f"reserved {label}: {value!r}")
    if kind == "npm" and value.startswith("@"):
        parts = value.split("/")
        if len(parts) != 2 or len(parts[0]) < 2:
            raise PackageError(f"invalid {label}: {value!r}")
        _validate_single_segment(parts[0], label)
        _validate_single_segment(parts[1], label)
        return value
    if value.startswith("@"):
        raise PackageError(f"invalid {label}: {value!r}")
    return _validate_single_segment(value, label)


from tools.io.digest import sha256_file as _sha256_file
from tools.packaging import android_audit, desktop_cli, release_assets
from tools.packaging.archive import (  # noqa: F401 - canonical re-exports
    ABSOLUTE_PATH_MARKERS,
    BUILD_FACING_NAMES,
    BUILD_FACING_SUFFIXES,
    CHECKOUT_RELATIVE_MARKERS,
    FORBIDDEN_DIRECTORIES,
    OS_METADATA_NAMES,
    PackageError,
    _deterministic_tarball,
    _deterministic_zip,
    _safe_child,
    _walk_tree,
    check_tree,
    copy_file_cow,
)
from tools.packaging.changelog import (
    SEMVER_RE,
    ChangelogError,
    find_release_notes,
    render_release_notes_markdown,
)
from tools.packaging.release_assets import APPLE_TARGET, DESKTOP, SLICES


def sha256(path: Path) -> str:
    """Compute SHA-256 hex digest of a file, surfacing I/O errors as `PackageError`."""
    try:
        return _sha256_file(path)
    except OSError as error:
        raise PackageError(f"cannot read {path}: {error}") from error


PROJECT_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_DIST = PROJECT_ROOT / "dist"

MAVEN_PAYLOAD = "repo"
SWIFTPM_PAYLOAD = "swiftpm"
RELEASE_DIRECTORY = "release"
# The machine-readable half of one release directory (package → asset → sha256).
RELEASE_INDEX = "release.json"
FLUTTER_APPLE_ROOTS = ("ios/flutter_bleng", "macos/flutter_bleng")
MOBILE_SWIFT_MANIFESTS = {
    release_assets.REACT_NATIVE.package: (Path("package/Package.swift"),),
    release_assets.FLUTTER.package: tuple(
        Path("flutter_bleng", root, "Package.swift") for root in FLUTTER_APPLE_ROOTS
    ),
}
SWIFTPM_PACKAGE_NAME = re.compile(r'Package\s*\(\s*name:\s*"([^"]+)"')
SWIFTPM_BINARY_PATH = re.compile(
    r'\.binaryTarget\(\s*name:\s*"([^"]+)",\s*path:\s*"([^"]+)"',
    re.DOTALL,
)
# Directories and internal staging markers inside a staged SwiftPM package that are never package content.
SWIFTPM_CACHE_DIRECTORIES = frozenset({".swiftpm", ".build", "build"})
SWIFTPM_STAGING_METADATA_PATTERNS = (".bleng-fingerprint.json", "*.flavor")


@dataclass(frozen=True)
class Packed:
    """One built package, as recorded in its manifest."""

    name: str
    version: str
    kind: str
    tarball: Path | None
    manifest: Path


def git_revision(root: Path = PROJECT_ROOT) -> tuple[str | None, bool]:
    """`(HEAD, dirty)`; both absent outside a git checkout rather than raising."""
    try:
        head = subprocess.run(
            ["git", "rev-parse", "HEAD"],
            cwd=root,
            capture_output=True,
            text=True,
            check=True,
        ).stdout.strip()
        status = subprocess.run(
            ["git", "status", "--porcelain", "-uno"],
            cwd=root,
            capture_output=True,
            text=True,
            check=True,
        ).stdout
        return head or None, bool(status.strip())
    except (subprocess.CalledProcessError, FileNotFoundError):
        return None, False


# --------------------------------------------------------------------------------------------------
# npm
# --------------------------------------------------------------------------------------------------


def _validate_tar_members(
    archive: tarfile.TarFile,
    *,
    root_name: str,
    label: str,
    kind: str = "tarball",
) -> None:
    """Fail closed on links, special devices, non-empty dirs, traversal, out-of-root paths, and collisions."""
    seen: set[str] = set()
    file_paths: set[str] = set()
    all_paths: set[str] = set()
    for member in archive.getmembers():
        if member.issym() or member.islnk():
            raise PackageError(f"{label}: link entry in {kind}: {member.name}")
        if not (member.isfile() or member.isdir()):
            raise PackageError(f"{label}: special entry in {kind}: {member.name}")
        raw_name = member.name
        if member.isdir():
            if member.size != 0:
                raise PackageError(
                    f"{label}: non-empty directory entry in {kind}: {raw_name}"
                )
            stripped = raw_name.removesuffix("/")
        else:
            if raw_name.endswith("/"):
                raise PackageError(f"{label}: invalid {kind} path: {raw_name}")
            stripped = raw_name
        raw_parts = stripped.split("/")
        posix = PurePosixPath(stripped)
        normalized = posix.as_posix()
        if (
            not stripped
            or "\x00" in raw_name
            or raw_name.startswith("/")
            or "\\" in raw_name
            or ".." in posix.parts
            or "." in raw_parts
            or "" in raw_parts
            or not posix.parts
            or posix.parts[0] != root_name
        ):
            raise PackageError(f"{label}: invalid {kind} path: {raw_name}")
        if normalized in seen:
            raise PackageError(f"{label}: duplicate {kind} entry: {raw_name}")
        seen.add(normalized)
        all_paths.add(normalized)
        if member.isfile():
            file_paths.add(normalized)
    for path in all_paths:
        parts = path.split("/")
        for i in range(1, len(parts)):
            ancestor = "/".join(parts[:i])
            if ancestor in file_paths:
                raise PackageError(
                    f"{label}: file/directory collision in {kind}: {ancestor}"
                )


def _required_entry_points(unpacked: Path, declared: dict) -> list[str]:
    """Files the manifest's own `files` allowlist promises, plus `main` and `LICENSE`."""
    missing: list[str] = []
    package_root = unpacked / "package"
    if not (package_root / "LICENSE").is_file():
        missing.append("required file missing: LICENSE")
    main = declared.get("main")
    if isinstance(main, str):
        try:
            main_target = _safe_child(package_root, main, "main entry point")
        except PackageError as error:
            missing.append(str(error))
        else:
            if not main_target.is_file():
                missing.append(f"main entry point missing: {main}")
    files = declared.get("files")
    if isinstance(files, list):
        for entry in files:
            if not isinstance(entry, str):
                continue
            try:
                target = _safe_child(package_root, entry.rstrip("/"), "`files` entry")
            except PackageError as error:
                missing.append(str(error))
                continue
            found = target.is_file() or (target.is_dir() and any(target.iterdir()))
            if not found:
                missing.append(f"`files` entry matched nothing: {entry}")
    return missing


def _prune_other_versions(destination: Path, keep: str) -> None:
    """One name holds one version: a stale `dist/<name>/0.0.0` is never a second answer."""
    root = destination.parent
    if root.is_symlink() or not root.is_dir():
        return
    for sibling in root.iterdir():
        if sibling.name == keep:
            continue
        if sibling.is_dir() and not sibling.is_symlink():
            shutil.rmtree(sibling)
        else:
            sibling.unlink()


def _validate_dist_root(dist: Path) -> Path:
    """Reject symlinked or non-directory `dist` roots while allowing a missing checkout root."""
    root = Path(dist)
    try:
        if root.is_symlink():
            raise PackageError(f"dist root must not be a symlink: {root}")
        if root.exists() and not root.is_dir():
            raise PackageError(f"dist root must be a directory: {root}")
    except OSError as error:
        raise PackageError(f"cannot inspect dist root {root}: {error}") from error
    return root


def _publish_package_dir(
    dist_root: Path, staged_dir: Path, name: str, version: str, label: str
) -> Path:
    """Atomically swap a fully validated staged package directory into `dist/<name>/<version>`."""
    root = _validate_dist_root(dist_root)
    destination = _safe_child(root, f"{name}/{version}", label)
    try:
        cur = root
        for part in Path(f"{name}/{version}").parts:
            cur = cur / part
            if cur.is_symlink():
                raise PackageError(f"{label} must not be a symlink: {cur}")
            if cur.exists() and not cur.is_dir():
                raise PackageError(f"{label} must be a directory: {cur}")
        if destination.is_dir():
            manifest_existing = destination / "manifest.json"
            if manifest_existing.is_symlink():
                raise PackageError(f"refusing symlink manifest: {manifest_existing}")
            for child in destination.iterdir():
                if child.is_symlink():
                    raise PackageError(
                        f"refusing symlink in package destination: {child}"
                    )
        destination.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=destination.parent) as swap_dir:
            candidate = Path(swap_dir) / "candidate"
            shutil.copytree(
                staged_dir, candidate, symlinks=True, copy_function=copy_file_cow
            )
            previous = Path(swap_dir) / "previous"
            if destination.exists():
                destination.rename(previous)
            try:
                candidate.rename(destination)
            except OSError:
                if previous.exists():
                    previous.rename(destination)
                raise
        _prune_other_versions(destination, version)
    except (OSError, shutil.Error) as error:
        raise PackageError(f"cannot publish {label} {destination}: {error}") from error
    return destination


def _git_fields() -> dict:
    head, dirty = git_revision()
    return {"git_rev": head, "git_dirty": dirty}


def package_npm(
    source: Path,
    dist: Path = DEFAULT_DIST,
    runner=subprocess.run,
) -> Packed:
    """Pack `source` with pnpm, place it under `dist/<name>/<version>`, and write a manifest."""
    source = Path(source).resolve()
    declared = _load_json_object(source / "package.json", "package.json")
    name = _validate_package_name(declared.get("name"), kind="npm")
    version = _validate_single_segment(declared.get("version"), "npm package version")

    with tempfile.TemporaryDirectory() as scratch:
        packed_dir = Path(scratch)
        try:
            runner(
                ["pnpm", "pack", "--pack-destination", str(packed_dir)],
                cwd=source,
                check=True,
                capture_output=True,
                text=True,
            )
        except FileNotFoundError as error:
            raise PackageError(
                "pnpm is not on PATH (run this under `pixi run`)"
            ) from error
        except subprocess.CalledProcessError as error:
            raise PackageError(
                f"pnpm pack failed: {error.stderr or error.stdout}"
            ) from error
        tarballs = sorted(
            path for path in packed_dir.iterdir() if path.name.endswith(".tgz")
        )
        if len(tarballs) != 1:
            raise PackageError(
                f"pnpm pack produced {len(tarballs)} tarballs, expected 1"
            )
        staged_tarball = tarballs[0]

        # Validate (and inject LICENSE if absent) in staging before touching dist/.
        unpacked = packed_dir / "unpacked"
        unpacked.mkdir()
        try:
            with tarfile.open(staged_tarball) as archive:
                _validate_tar_members(
                    archive, root_name="package", label=staged_tarball.name
                )
                archive.extractall(unpacked, filter="data")
                entries = len(archive.getmembers())
        except _TAR_ERRORS as error:
            raise PackageError(
                f"cannot extract staged npm tarball {staged_tarball.name}: {error}"
            ) from error
        package_root = unpacked / "package"
        injected_license = False
        if (
            package_root.is_dir()
            and not (package_root / "LICENSE").is_file()
            and (PROJECT_ROOT / "LICENSE").is_file()
        ):
            shutil.copy2(PROJECT_ROOT / "LICENSE", package_root / "LICENSE")
            injected_license = True
        violations = check_tree(unpacked)
        violations += _required_entry_points(unpacked, declared)
        if violations:
            raise PackageError("; ".join(violations))
        if injected_license:
            _deterministic_tarball(package_root, staged_tarball)
            with tarfile.open(staged_tarball) as archive:
                entries = len(archive.getmembers())
        unpacked_bytes = sum(
            path.stat().st_size for path in _walk_tree(unpacked) if path.is_file()
        )

        stage_pkg = packed_dir / "stage-pkg"
        stage_pkg.mkdir()
        staged_final_tarball = stage_pkg / staged_tarball.name
        shutil.move(str(staged_tarball), staged_final_tarball)
        manifest = {
            "kind": "npm",
            "name": name,
            "version": version,
            "private": bool(declared.get("private", False)),
            "tarball": staged_final_tarball.name,
            "sha256": sha256(staged_final_tarball),
            "bytes": staged_final_tarball.stat().st_size,
            "entries": entries,
            "unpacked_bytes": unpacked_bytes,
            "packer": "pnpm pack",
            "source": source.relative_to(PROJECT_ROOT).as_posix()
            if source.is_relative_to(PROJECT_ROOT)
            else str(source),
            **_git_fields(),
        }
        (stage_pkg / "manifest.json").write_text(
            json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )
        destination = _publish_package_dir(
            Path(dist), stage_pkg, name, version, "npm package destination"
        )
        tarball = destination / staged_final_tarball.name
        manifest_path = destination / "manifest.json"
    return Packed(
        name=name, version=version, kind="npm", tarball=tarball, manifest=manifest_path
    )


def verify_npm(directory: Path, manifest: dict) -> dict:
    """Re-check one npm payload against its manifest."""
    expected_name = manifest.get("name")
    expected_version = manifest.get("version")
    expected_sha = manifest.get("sha256")
    expected_bytes = manifest.get("bytes")
    if (
        not isinstance(expected_name, str)
        or not expected_name
        or not isinstance(expected_version, str)
        or not expected_version
        or not isinstance(expected_sha, str)
        or not expected_sha
        or type(expected_bytes) is not int
    ):
        raise PackageError(f"malformed npm manifest fields in {directory}")
    _validate_package_name(expected_name, kind="npm")
    _validate_single_segment(expected_version, "npm package version")
    tarball = _safe_child(directory, manifest.get("tarball"), "tarball")
    _validate_single_segment(manifest.get("tarball"), "tarball")
    if not tarball.is_file():
        raise PackageError(f"manifest names a missing tarball: {tarball}")
    if sha256(tarball) != expected_sha:
        raise PackageError(f"sha256 does not match the manifest: {tarball}")
    if tarball.stat().st_size != expected_bytes:
        raise PackageError(f"size does not match the manifest: {tarball}")

    with tempfile.TemporaryDirectory() as scratch:
        unpacked = Path(scratch)
        try:
            with tarfile.open(tarball) as archive:
                _validate_tar_members(archive, root_name="package", label=tarball.name)
                archive.extractall(unpacked, filter="data")
        except _TAR_ERRORS as error:
            raise PackageError(
                f"cannot extract npm tarball {tarball}: {error}"
            ) from error
        pkg_json_path = unpacked / "package" / "package.json"
        if not pkg_json_path.is_file():
            raise PackageError(f"npm tarball {tarball} is missing package/package.json")
        declared = _load_json_object(
            pkg_json_path, f"package/package.json in {tarball}"
        )
        if declared.get("name") != expected_name:
            raise PackageError(
                f"package name {declared.get('name')!r} != {expected_name!r}"
            )
        if declared.get("version") != expected_version:
            raise PackageError(
                f"package version {declared.get('version')!r} != {expected_version!r}"
            )
        violations = check_tree(unpacked)
        violations += _required_entry_points(unpacked, declared)

    if violations:
        raise PackageError("; ".join(violations))
    return manifest


# --------------------------------------------------------------------------------------------------
# pub (Flutter / Dart FFI plugin archive)
# --------------------------------------------------------------------------------------------------

PUB_ALLOWLIST = (
    "pubspec.yaml",
    "analysis_options.yaml",
    "README.md",
    "README.zh-CN.md",
    "API.md",
    "API.zh.md",
    "LICENSE",
    "lib",
    "hook",
    "android",
    "ios",
    "macos",
)
PUB_REQUIRED_FILES = (
    "pubspec.yaml",
    "LICENSE",
    "lib/flutter_bleng.dart",
    "hook/build.dart",
    "android/build.gradle",
    *(
        f"{root}/{file}"
        for root in FLUTTER_APPLE_ROOTS
        for file in (
            "Package.swift",
            "Sources/CBlengFfiAnchor/bleng_ffi_anchor.c",
            "Sources/CBlengFfiAnchor/include/bleng_ffi_anchor.h",
        )
    ),
)
PUB_EXCLUDED_FILES = frozenset({"local.properties"})
# Local checkout SwiftPM binary target staging directory; never shipped in pub archives.
PUB_EXCLUDED_DIRS = frozenset({"apple"})


def _parse_pubspec_header(pubspec_path: Path) -> tuple[str, str]:
    _check_regular_file(pubspec_path, f"missing pubspec.yaml: {pubspec_path}")
    try:
        text = pubspec_path.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as error:
        raise PackageError(f"invalid pubspec.yaml {pubspec_path}: {error}") from error
    name_match = re.search(r"^name:\s*([^\s#]+)", text, re.MULTILINE)
    version_match = re.search(r"^version:\s*([^\s#]+)", text, re.MULTILINE)
    if not name_match or not version_match:
        raise PackageError(f"pubspec.yaml missing name or version: {pubspec_path}")
    return name_match.group(1).strip(), version_match.group(1).strip()


def _copy_pub_entry(src: Path, dst: Path) -> None:
    if (
        src.name in OS_METADATA_NAMES
        or src.name in PUB_EXCLUDED_FILES
        or src.name in PUB_EXCLUDED_DIRS
    ):
        return
    if src.is_symlink():
        raise PackageError(f"refusing to package symlink: {src}")
    try:
        if src.is_dir():
            if src.name in FORBIDDEN_DIRECTORIES:
                return
            dst.mkdir(parents=True, exist_ok=True)
            for child in sorted(src.iterdir()):
                _copy_pub_entry(child, dst / child.name)
            return
        if src.is_file():
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst)
            return
    except OSError as error:
        raise PackageError(f"cannot copy pub source {src}: {error}") from error
    raise PackageError(f"refusing special file in pub source: {src}")


def package_pub(source: Path, dist: Path = DEFAULT_DIST) -> Packed:
    """Pack a Flutter/Dart package source tree into `dist/<name>/<version>/<name>-<version>.tar.gz`."""
    source = Path(source).resolve()
    raw_name, raw_version = _parse_pubspec_header(source / "pubspec.yaml")
    name = _validate_package_name(raw_name, kind="pub")
    version = _validate_single_segment(raw_version, "pub package version")

    with tempfile.TemporaryDirectory() as scratch:
        staging_parent = Path(scratch) / "source"
        staging_parent.mkdir()
        staged_root = _safe_child(staging_parent, name, "pub staging root")
        staged_root.mkdir(parents=True, exist_ok=True)
        for item in PUB_ALLOWLIST:
            candidate = source / item
            try:
                present = candidate.exists() or candidate.is_symlink()
            except OSError as error:
                raise PackageError(
                    f"cannot inspect pub source {candidate}: {error}"
                ) from error
            if present:
                _copy_pub_entry(candidate, staged_root / item)
        if (
            not (staged_root / "LICENSE").is_file()
            and (PROJECT_ROOT / "LICENSE").is_file()
        ):
            shutil.copy2(PROJECT_ROOT / "LICENSE", staged_root / "LICENSE")

        violations = check_tree(staging_parent)
        for required in PUB_REQUIRED_FILES:
            if not (staged_root / required).is_file():
                violations.append(f"required pub file missing: {required}")
        if violations:
            raise PackageError("; ".join(violations))

        stage_pkg = Path(scratch) / "stage-pkg"
        stage_pkg.mkdir()
        staged_tarball = stage_pkg / f"{name}-{version}.tar.gz"
        _deterministic_tarball(staged_root, staged_tarball)

        with tarfile.open(staged_tarball) as archive:
            entries = len(archive.getmembers())
            unpacked_bytes = sum(m.size for m in archive.getmembers() if m.isfile())

        manifest = {
            "kind": "pub",
            "name": name,
            "version": version,
            "private": True,
            "tarball": staged_tarball.name,
            "sha256": sha256(staged_tarball),
            "bytes": staged_tarball.stat().st_size,
            "entries": entries,
            "unpacked_bytes": unpacked_bytes,
            "packer": "dist pub",
            "source": source.relative_to(PROJECT_ROOT).as_posix()
            if source.is_relative_to(PROJECT_ROOT)
            else str(source),
            **_git_fields(),
        }
        (stage_pkg / "manifest.json").write_text(
            json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )
        destination = _publish_package_dir(
            Path(dist), stage_pkg, name, version, "pub package destination"
        )
        tarball = destination / staged_tarball.name
        manifest_path = destination / "manifest.json"
    return Packed(
        name=name, version=version, kind="pub", tarball=tarball, manifest=manifest_path
    )


def verify_pub(directory: Path, manifest: dict) -> dict:
    """Re-check one Flutter/Dart pub archive against its manifest."""
    expected_name = manifest.get("name")
    expected_version = manifest.get("version")
    expected_sha = manifest.get("sha256")
    expected_bytes = manifest.get("bytes")
    if (
        not isinstance(expected_name, str)
        or not expected_name
        or not isinstance(expected_version, str)
        or not expected_version
        or not isinstance(expected_sha, str)
        or not expected_sha
        or type(expected_bytes) is not int
    ):
        raise PackageError(f"malformed pub manifest fields in {directory}")
    _validate_single_segment(expected_version, "pub package version")
    tarball = _safe_child(directory, manifest.get("tarball"), "tarball")
    _validate_single_segment(manifest.get("tarball"), "tarball")
    if not tarball.is_file():
        raise PackageError(f"manifest names a missing tarball: {tarball}")
    if sha256(tarball) != expected_sha:
        raise PackageError(f"sha256 does not match the manifest: {tarball}")
    if tarball.stat().st_size != expected_bytes:
        raise PackageError(f"size does not match the manifest: {tarball}")

    with tempfile.TemporaryDirectory() as scratch:
        unpacked = Path(scratch)
        package_root = _safe_child(unpacked, expected_name, "package name")
        _validate_package_name(expected_name, kind="pub", label="pub package name")
        if package_root.parent != unpacked:
            raise PackageError(f"invalid pub package name: {expected_name!r}")
        try:
            with tarfile.open(tarball) as archive:
                _validate_tar_members(
                    archive, root_name=package_root.name, label=tarball.name
                )
                archive.extractall(unpacked, filter="data")
        except _TAR_ERRORS as error:
            raise PackageError(
                f"cannot extract pub tarball {tarball}: {error}"
            ) from error
        declared_name, declared_version = _parse_pubspec_header(
            package_root / "pubspec.yaml"
        )
        if declared_name != expected_name:
            raise PackageError(
                f"pub package name {declared_name!r} != {expected_name!r}"
            )
        if declared_version != expected_version:
            raise PackageError(
                f"pub package version {declared_version!r} != {expected_version!r}"
            )
        violations = check_tree(unpacked)
        for path in _walk_tree(package_root):
            rel = path.relative_to(package_root).as_posix()
            if path.name in PUB_EXCLUDED_DIRS:
                violations.append(f"excluded pub directory present: {rel}")
            elif path.name in PUB_EXCLUDED_FILES:
                violations.append(f"excluded pub file present: {rel}")
        for required in PUB_REQUIRED_FILES:
            if not (package_root / required).is_file():
                violations.append(f"required pub file missing: {required}")
    if violations:
        raise PackageError("; ".join(violations))
    return manifest


# --------------------------------------------------------------------------------------------------
# maven
# --------------------------------------------------------------------------------------------------


@dataclass(frozen=True)
class Coordinate:
    """One `group:artifact:version` and the directory that holds its files."""

    group: str
    artifact: str
    version: str
    directory: Path

    @property
    def label(self) -> str:
        return f"{self.group}:{self.artifact}:{self.version}"


def discover_coordinates(repo: Path) -> list[Coordinate]:
    """Every `<group path>/<artifact>/<version>/` that carries a `.pom`, read from the path itself."""
    repo = Path(repo)
    coordinates: list[Coordinate] = []
    for pom in _walk_tree(repo):
        if not pom.name.endswith(".pom"):
            continue
        if pom.is_symlink() or not pom.is_file():
            raise PackageError(f"{pom}: POM entry must be a regular file")
        directory = pom.parent
        # `<group path>/<artifact>/<version>/` — the version is the last segment.
        rel_parts = directory.relative_to(repo).parts
        if len(rel_parts) < 3:
            continue
        version = rel_parts[-1]
        artifact = rel_parts[-2]
        group_path = rel_parts[:-2]
        for segment in (*group_path, artifact, version):
            _validate_single_segment(segment, "Maven coordinate segment")
        if any("." in segment for segment in group_path):
            raise PackageError(
                f"{pom}: Maven group path must use directory segments, not dotted segment {group_path!r}"
            )
        expected = f"{artifact}-{version}.pom"
        if pom.name != expected:
            raise PackageError(f"{pom}: expected {expected} for its directory")
        coordinates.append(
            Coordinate(
                group=".".join(group_path),
                artifact=artifact,
                version=version,
                directory=directory,
            )
        )
    return coordinates


def _audit_android_payload(repo: Path, *, version: str | None = None) -> None:
    # The build job already audited JNI exports. Recheck the artifact and its Gradle
    # metadata after transfer, without requiring an NDK on the release assembly host.
    try:
        android_audit.audit_maven(repo, version=version)
        with zipfile.ZipFile(repo / android_audit.artifact_path(version)) as archive:
            android_audit.validate_aar_payload(archive)
    except (RuntimeError, ValueError, *_ZIP_ERRORS) as error:
        raise PackageError(f"invalid Android release payload: {error}") from error


def package_maven(
    repos: list[Path],
    dist: Path = DEFAULT_DIST,
    name: str = "bleng-android",
    group: str = "dev.blengine",
    version: str | None = None,
) -> Packed:
    """Merge staged Maven repositories into one local repository package under `dist/`.

    `name` is the **distribution label** (`bleng-android`, pairing with `bleng-apple`); `group` is
    the coordinate namespace every artifact must live under. Keeping them separate means `dist/`
    reads as a list of products, while `repo/` still mirrors the coordinates an integrator writes.
    """
    repos = [Path(repo).resolve() for repo in repos]
    try:
        missing = [repo for repo in repos if not repo.is_dir()]
    except OSError as error:
        raise PackageError(f"cannot inspect Maven repository: {error}") from error
    if missing:
        raise PackageError(
            "staged Maven repository missing: "
            + ", ".join(str(repo) for repo in missing)
            + " (run the Android staging recipe first)"
        )

    discovered: list[tuple[Coordinate, Path]] = []
    for repo in repos:
        for coordinate in discover_coordinates(repo):
            discovered.append((coordinate, repo))
    if not discovered:
        raise PackageError("no Maven coordinates found in the given repositories")

    versions = {coordinate.version for coordinate, _ in discovered}
    if len(versions) != 1:
        raise PackageError(
            f"one dist package holds one version, found {sorted(versions)}"
        )
    resolved_version = next(iter(versions)) if version is None else version
    _validate_single_segment(resolved_version, "Maven package version")
    if versions != {resolved_version}:
        raise PackageError(
            f"requested version {resolved_version} != staged {sorted(versions)}"
        )

    artifacts = [
        (coordinate.artifact, coordinate.group) for coordinate, _ in discovered
    ]
    if len({artifact for artifact, _ in artifacts}) != len(artifacts):
        raise PackageError(
            "two repositories publish the same artifact; merge is ambiguous"
        )
    unexpected = sorted(
        {coordinate_group for _, coordinate_group in artifacts} - {group}
    )
    if unexpected:
        raise PackageError(
            f"staged coordinates are in {unexpected}, but this package publishes {group!r}; "
            "rebuild the native staging after a group change"
        )

    _validate_package_name(name, kind="maven")
    _validate_single_segment(resolved_version, "Maven package version")
    with tempfile.TemporaryDirectory() as scratch:
        stage_pkg = Path(scratch) / "stage-pkg"
        payload = stage_pkg / MAVEN_PAYLOAD
        payload.mkdir(parents=True)

        coordinates_document = []
        for coordinate, repo in discovered:
            source_dir = coordinate.directory
            relative = source_dir.relative_to(repo)
            target_dir = payload / relative
            target_dir.mkdir(parents=True, exist_ok=True)
            files = []
            try:
                source_entries = sorted(source_dir.iterdir())
            except OSError as error:
                raise PackageError(
                    f"{name}: cannot read maven source {source_dir}: {error}"
                ) from error
            for source_file in source_entries:
                if source_file.name in OS_METADATA_NAMES:
                    continue
                if source_file.is_symlink():
                    raise PackageError(
                        f"{name}: refusing symlink in maven source: {source_file}"
                    )
                if not source_file.is_file() and not source_file.is_dir():
                    raise PackageError(
                        f"{name}: refusing special file in maven source: {source_file}"
                    )
                if not source_file.is_file():
                    continue
                target = target_dir / source_file.name
                try:
                    shutil.copy2(source_file, target, follow_symlinks=False)
                    size = target.stat().st_size
                except OSError as error:
                    raise PackageError(
                        f"{name}: cannot copy maven source {source_file}: {error}"
                    ) from error
                files.append(
                    {
                        "path": target.relative_to(payload).as_posix(),
                        "sha256": sha256(target),
                        "bytes": size,
                    }
                )
            coordinates_document.append(
                {
                    "group": coordinate.group,
                    "artifact": coordinate.artifact,
                    "version": coordinate.version,
                    "files": files,
                }
            )

        for path in _walk_tree(payload):
            if path.is_file() and path.suffix in android_audit.CHECKSUM_SUFFIXES:
                try:
                    android_audit.validate_checksum_sidecar(path)
                except (RuntimeError, OSError) as error:
                    raise PackageError(str(error)) from error

        violations = check_tree(payload)
        if violations:
            raise PackageError("; ".join(violations))

        payload_files = sum(
            len(coordinate["files"]) for coordinate in coordinates_document
        )
        payload_bytes = sum(
            artifact_file["bytes"]
            for coordinate in coordinates_document
            for artifact_file in coordinate["files"]
        )

        manifest = {
            "kind": "maven",
            "name": name,
            "group": group,
            "version": resolved_version,
            "payload": MAVEN_PAYLOAD,
            "coordinates": coordinates_document,
            "files": payload_files,
            "bytes": payload_bytes,
            "packer": "tools.packaging.dist maven",
            "sources": [
                repo.relative_to(PROJECT_ROOT).as_posix()
                if repo.is_relative_to(PROJECT_ROOT)
                else str(repo)
                for repo in repos
            ],
            **_git_fields(),
        }
        (stage_pkg / "manifest.json").write_text(
            json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )
        destination = _publish_package_dir(
            Path(dist), stage_pkg, name, resolved_version, "Maven package destination"
        )
        manifest_path = destination / "manifest.json"
    return Packed(
        name=name,
        version=resolved_version,
        kind="maven",
        tarball=None,
        manifest=manifest_path,
    )


def verify_maven(directory: Path, manifest: dict) -> dict:
    """Re-check a local Maven repository package against its manifest."""
    name = manifest.get("name")
    if not isinstance(name, str) or not name:
        raise PackageError(f"Maven manifest missing package name: {directory}")
    _validate_package_name(name, kind="maven")
    expected_version = manifest.get("version")
    if not isinstance(expected_version, str) or not expected_version:
        raise PackageError(f"Maven manifest missing package version: {directory}")
    _validate_single_segment(expected_version, "Maven package version")
    payload_rel = manifest.get("payload")
    payload = _safe_child(directory, payload_rel, "payload")
    _validate_single_segment(payload_rel, "Maven payload")
    if not payload.is_dir():
        raise PackageError(f"manifest names a missing payload: {payload}")

    violations: list[str] = []
    group = manifest.get("group")
    if not isinstance(group, str) or not group:
        raise PackageError(f"Maven manifest missing group: {directory}")
    coordinates = manifest.get("coordinates")
    if not isinstance(coordinates, list) or not coordinates:
        raise PackageError(f"Maven manifest lists no coordinates: {directory}")
    listed_paths: set[str] = set()
    allowed_dirs: set[str] = set()
    seen_coordinates: set[tuple[str, str, str]] = set()
    allowed_metadata_bases: dict[str, tuple[str, str, str]] = {}
    for coordinate in coordinates:
        if not isinstance(coordinate, dict):
            raise PackageError(f"invalid Maven coordinate entry: {coordinate!r}")
        if coordinate.get("group") != group:
            violations.append(
                f"{coordinate.get('artifact')}: group {coordinate.get('group')!r} != manifest {group!r}"
            )
        if coordinate.get("version") != expected_version:
            violations.append(
                f"{coordinate.get('artifact')}: version {coordinate.get('version')!r} != manifest {expected_version!r}"
            )
        coord_group = coordinate.get("group")
        coord_artifact = coordinate.get("artifact")
        coord_version = coordinate.get("version")
        if (
            not isinstance(coord_group, str)
            or not isinstance(coord_artifact, str)
            or not isinstance(coord_version, str)
        ):
            raise PackageError(f"invalid Maven coordinate fields: {coordinate!r}")
        coord_key = (coord_group, coord_artifact, coord_version)
        if coord_key in seen_coordinates:
            raise PackageError(
                f"duplicate Maven coordinate in manifest: "
                f"{coord_group}:{coord_artifact}:{coord_version}"
            )
        seen_coordinates.add(coord_key)
        coord_segments = [
            *coord_group.split("."),
            coord_artifact,
            coord_version,
        ]
        for seg in coord_segments:
            _validate_single_segment(seg, "Maven coordinate path segment")
        expected_dir = _safe_child(
            payload, "/".join(coord_segments), "coordinate directory"
        )
        for depth in range(1, len(coord_segments) + 1):
            allowed_dirs.add("/".join(coord_segments[:depth]))
        metadata_rel = (
            (expected_dir.parent / "maven-metadata.xml").relative_to(payload).as_posix()
        )
        allowed_metadata_bases[metadata_rel] = (
            coordinate["group"],
            coordinate["artifact"],
            coordinate["version"],
        )
        expected_resolved = expected_dir.resolve()
        coord_files = coordinate.get("files")
        if not isinstance(coord_files, list):
            raise PackageError(f"{coord_artifact}: Maven coordinate missing files list")
        for entry in coord_files:
            if not isinstance(entry, dict):
                raise PackageError(f"{coord_artifact}: invalid Maven file entry")
            entry_path = entry.get("path")
            entry_sha = entry.get("sha256")
            entry_bytes = entry.get("bytes")
            if (
                not isinstance(entry_path, str)
                or not entry_path
                or "\x00" in entry_path
                or not isinstance(entry_sha, str)
                or type(entry_bytes) is not int
            ):
                raise PackageError(
                    f"{coord_artifact}: malformed Maven file entry: {entry!r}"
                )
            rel_entry = Path(entry_path)
            listed_paths.add(entry_path)
            if rel_entry.is_absolute() or ".." in rel_entry.parts:
                violations.append(
                    f"{coord_artifact}: {entry_path} is not under the coordinate path"
                )
                continue
            path = _safe_child(payload, entry_path, f"{coord_artifact} file")
            if not path.is_file():
                violations.append(f"{coord_artifact}: missing {entry_path}")
                continue
            if not path.resolve().is_relative_to(expected_resolved):
                violations.append(
                    f"{coord_artifact}: {entry_path} is not under the coordinate path"
                )
                continue
            if sha256(path) != entry_sha:
                violations.append(f"{coord_artifact}: sha256 mismatch {entry_path}")
            if path.stat().st_size != entry_bytes:
                violations.append(f"{coord_artifact}: size mismatch {entry_path}")
        expected_pom_name = f"{coord_artifact}-{coord_version}.pom"
        expected_pom = _safe_child(
            expected_dir, expected_pom_name, f"{coord_artifact} POM"
        )
        if not expected_pom.is_file():
            violations.append(f"{coord_artifact}: missing {expected_pom_name}")

    payload_entries = _walk_tree(payload)
    for path in payload_entries:
        if path.is_symlink():
            continue
        rel = path.relative_to(payload).as_posix()
        if path.is_dir():
            if rel not in allowed_dirs:
                violations.append(f"unexpected Maven payload directory: {rel}")
            continue
        if not path.is_file():
            violations.append(f"special Maven payload file: {rel}")
            continue
        if path.suffix in android_audit.CHECKSUM_SUFFIXES:
            try:
                android_audit.validate_checksum_sidecar(path)
            except (RuntimeError, OSError) as error:
                violations.append(str(error))
        if rel in listed_paths:
            continue
        if path.suffix in android_audit.CHECKSUM_SUFFIXES:
            try:
                base_rel = (
                    android_audit.checksum_base(path).relative_to(payload).as_posix()
                )
            except RuntimeError:
                base_rel = rel
        else:
            base_rel = rel
        coord_meta = allowed_metadata_bases.get(base_rel)
        if coord_meta is None:
            violations.append(f"unlisted Maven payload file: {rel}")
        elif rel == base_rel:
            try:
                android_audit.validate_maven_metadata(
                    path,
                    group=coord_meta[0],
                    artifact=coord_meta[1],
                    version=coord_meta[2],
                )
            except (RuntimeError, OSError) as error:
                violations.append(str(error))

    violations += check_tree(payload)
    if violations:
        raise PackageError("; ".join(violations))
    return manifest


# --------------------------------------------------------------------------------------------------
# swiftpm (Apple)
# --------------------------------------------------------------------------------------------------


@dataclass(frozen=True)
class SwiftPackage:
    """One directory carrying a `Package.swift` — the SwiftPM package unit."""

    name: str
    directory: Path
    binary_targets: tuple[tuple[str, str], ...]


@dataclass(frozen=True)
class Slice:
    """One architecture slice of an XCFramework and the static library it holds."""

    identifier: str
    library: Path


FRAMEWORK_SUFFIX = ".xcframework"


def read_swift_package(directory: Path) -> SwiftPackage:
    """Parse `Package.swift` in `directory` without running `swift package`."""
    manifest = directory / "Package.swift"
    _check_regular_file(manifest, f"no Package.swift in {directory}")
    try:
        text = manifest.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as error:
        raise PackageError(f"cannot read {manifest}: {error}") from error
    name_match = SWIFTPM_PACKAGE_NAME.search(text)
    if not name_match:
        raise PackageError(f"{manifest}: Package(name: ...) not found")
    binary_targets = tuple(SWIFTPM_BINARY_PATH.findall(text))
    seen_targets: set[str] = set()
    for target_name, _ in binary_targets:
        if target_name in seen_targets:
            raise PackageError(f"{manifest}: duplicate binaryTarget {target_name!r}")
        seen_targets.add(target_name)
    return SwiftPackage(
        name=name_match.group(1),
        directory=directory,
        binary_targets=binary_targets,
    )


def framework_slices(framework: Path) -> list[Slice]:
    """Every slice directory that contains a static library; an empty list means a broken XCFramework."""
    slices: list[Slice] = []
    try:
        children = sorted(framework.iterdir())
        for child in children:
            if child.is_symlink() or not child.is_dir():
                continue
            libraries = sorted(
                path
                for path in child.iterdir()
                if path.name.endswith(".a") and not path.is_symlink() and path.is_file()
            )
            if libraries:
                slices.append(Slice(identifier=child.name, library=libraries[0]))
    except OSError as error:
        raise PackageError(
            f"cannot inspect XCFramework {framework}: {error}"
        ) from error
    return slices


def _default_version() -> str:
    return (PROJECT_ROOT / "VERSION").read_text(encoding="utf-8").strip()


def package_swiftpm(
    source: Path,
    dist: Path = DEFAULT_DIST,
    name: str = "bleng-apple",
    version: str | None = None,
) -> Packed:
    """Pack a staged Apple SwiftPM tree (`Package.swift` + XCFramework + Swift sources) into `dist/`."""
    raw_source = Path(source)
    try:
        if raw_source.is_symlink():
            raise PackageError(f"{name}: refusing symlinked SwiftPM root: {raw_source}")
        source = raw_source.resolve()
        is_source_dir = source.is_dir()
    except OSError as error:
        raise PackageError(
            f"cannot inspect staged Apple package {raw_source}: {error}"
        ) from error
    if not is_source_dir:
        raise PackageError(
            f"staged Apple package missing: {source} (run the Apple staging recipe first)"
        )
    pkg = read_swift_package(source)
    _validate_package_name(name, kind="swiftpm")
    _validate_single_segment(pkg.name, "SwiftPM package name")
    resolved_version = _validate_single_segment(
        _default_version() if version is None else version,
        "SwiftPM package version",
    )

    for target_name, rel_path in pkg.binary_targets:
        binary_dir = _safe_child(pkg.directory, rel_path, f"binaryTarget {target_name}")
        if not binary_dir.is_dir():
            raise PackageError(
                f"{pkg.name}: binaryTarget {target_name!r} ({rel_path}) is not next to Package.swift"
            )

    with tempfile.TemporaryDirectory() as scratch:
        stage_pkg = Path(scratch) / "stage-pkg"
        payload = stage_pkg / SWIFTPM_PAYLOAD
        payload.mkdir(parents=True)

        target = _safe_child(payload, pkg.name, "SwiftPM package")
        root_dir = pkg.directory.resolve()

        def _ignore_swiftpm(current: str, names: list[str]) -> set[str]:
            ignored: set[str] = set()
            at_root = Path(current).resolve() == root_dir
            for item in names:
                if (
                    item in OS_METADATA_NAMES
                    or any(
                        fnmatch.fnmatchcase(item, pattern)
                        for pattern in SWIFTPM_STAGING_METADATA_PATTERNS
                    )
                    or item in SWIFTPM_CACHE_DIRECTORIES
                    and (item != "build" or at_root)
                ):
                    ignored.add(item)
            return ignored

        try:
            shutil.copytree(
                pkg.directory,
                target,
                symlinks=True,
                ignore=_ignore_swiftpm,
                copy_function=copy_file_cow,
            )
            target.chmod(target.stat().st_mode | 0o700)
            for staged_dir in _walk_tree(target):
                if staged_dir.is_dir() and not staged_dir.is_symlink():
                    staged_dir.chmod(staged_dir.stat().st_mode | 0o700)
        except (OSError, shutil.Error) as error:
            raise PackageError(
                f"{pkg.name}: cannot stage SwiftPM source {pkg.directory}: {error}"
            ) from error
        violations = check_tree(payload)
        if violations:
            raise PackageError("; ".join(violations))
        try:
            for staged_dir in sorted(
                (p for p in _walk_tree(target) if p.is_dir() and not p.is_symlink()),
                key=lambda p: len(p.parts),
                reverse=True,
            ):
                if not any(staged_dir.iterdir()):
                    staged_dir.rmdir()
        except OSError as error:
            raise PackageError(
                f"{pkg.name}: cannot prune staged SwiftPM directory: {error}"
            ) from error

        frameworks = []
        for target_name, rel_path in pkg.binary_targets:
            framework_dir = target / rel_path
            if not framework_dir.is_dir():
                raise PackageError(
                    f"{pkg.name}: {rel_path} was excluded or missing after staging"
                )
            slices = framework_slices(framework_dir)
            if not slices:
                raise PackageError(
                    f"{pkg.name}: {rel_path} has no architecture slice with a library"
                )
            frameworks.append(
                {
                    "name": target_name,
                    "path": framework_dir.relative_to(payload).as_posix(),
                    "slices": [
                        {
                            "identifier": one.identifier,
                            "library": one.library.relative_to(payload).as_posix(),
                            "sha256": sha256(one.library),
                            "bytes": one.library.stat().st_size,
                        }
                        for one in slices
                    ],
                }
            )

        payload_files = [path for path in _walk_tree(payload) if path.is_file()]
        payload_bytes = sum(path.stat().st_size for path in payload_files)
        manifest_file = target / "Package.swift"
        manifest = {
            "kind": "swiftpm",
            "name": name,
            "version": resolved_version,
            "payload": SWIFTPM_PAYLOAD,
            "package": {
                "name": pkg.name,
                "manifest": manifest_file.relative_to(payload).as_posix(),
                "manifest_sha256": sha256(manifest_file),
                "binary_targets": frameworks,
                "files": {
                    path.relative_to(payload).as_posix(): sha256(path)
                    for path in payload_files
                },
            },
            "bytes": payload_bytes,
            "packer": "tools.packaging.dist swiftpm",
            "source": source.relative_to(PROJECT_ROOT).as_posix()
            if source.is_relative_to(PROJECT_ROOT)
            else str(source),
            **_git_fields(),
        }
        (stage_pkg / "manifest.json").write_text(
            json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )
        destination = _publish_package_dir(
            Path(dist), stage_pkg, name, resolved_version, "SwiftPM package destination"
        )
        manifest_path = destination / "manifest.json"
    return Packed(
        name=name,
        version=resolved_version,
        kind="swiftpm",
        tarball=None,
        manifest=manifest_path,
    )


def verify_swiftpm(directory: Path, manifest: dict) -> dict:
    """Re-check a local SwiftPM package against its manifest."""
    top_name = manifest.get("name")
    if not isinstance(top_name, str) or not top_name:
        raise PackageError(f"SwiftPM manifest missing package name: {directory}")
    _validate_package_name(top_name, kind="swiftpm")
    top_version = manifest.get("version")
    if not isinstance(top_version, str) or not top_version:
        raise PackageError(f"SwiftPM manifest missing package version: {directory}")
    _validate_single_segment(top_version, "SwiftPM package version")
    payload_rel = manifest.get("payload")
    payload = _safe_child(directory, payload_rel, "payload")
    _validate_single_segment(payload_rel, "SwiftPM payload")
    if not payload.is_dir():
        raise PackageError(f"manifest names a missing payload: {payload}")

    violations: list[str] = []
    entry = manifest.get("package")
    if not isinstance(entry, dict):
        raise PackageError(f"SwiftPM manifest missing package section: {directory}")
    pkg_name = entry.get("name")
    manifest_sha = entry.get("manifest_sha256")
    binary_targets = entry.get("binary_targets")
    if (
        not isinstance(pkg_name, str)
        or not pkg_name
        or not isinstance(manifest_sha, str)
        or not isinstance(binary_targets, list)
    ):
        raise PackageError(f"malformed SwiftPM manifest package fields: {directory}")
    _validate_single_segment(pkg_name, "SwiftPM package name")
    manifest_rel = entry.get("manifest")
    if manifest_rel != f"{pkg_name}/Package.swift":
        raise PackageError(
            f"{pkg_name}: unexpected SwiftPM manifest path {manifest_rel!r}"
        )
    pkg_manifest = _safe_child(payload, manifest_rel, "Package.swift")
    try:
        manifest_exists = pkg_manifest.is_file()
    except OSError as error:
        raise PackageError(f"cannot inspect {pkg_manifest}: {error}") from error
    parsed_pkg: SwiftPackage | None = None
    if not manifest_exists:
        violations.append(f"{pkg_name}: missing {entry.get('manifest')}")
    else:
        if sha256(pkg_manifest) != manifest_sha:
            violations.append(f"{pkg_name}: Package.swift changed since it was packed")
        try:
            parsed_pkg = read_swift_package(payload / pkg_name)
        except PackageError as error:
            violations.append(str(error))
        else:
            if parsed_pkg.name != pkg_name:
                violations.append(
                    f"{pkg_name}: Package.swift declares {parsed_pkg.name!r}"
                )

    expected_targets: dict[str, str] | None = None
    if parsed_pkg is not None:
        expected_targets = {}
        for target_name, rel_path in parsed_pkg.binary_targets:
            binary_dir = _safe_child(
                payload / pkg_name, rel_path, f"binaryTarget {target_name}"
            )
            canonical_rel = binary_dir.relative_to(payload).as_posix()
            if not canonical_rel.startswith(f"{pkg_name}/"):
                raise PackageError(
                    f"{pkg_name}: binaryTarget {target_name!r} resolves outside package root: {rel_path!r}"
                )
            expected_targets[target_name] = canonical_rel

    seen_targets: set[str] = set()
    for framework in binary_targets:
        if (
            not isinstance(framework, dict)
            or not isinstance(framework.get("name"), str)
            or not framework["name"]
        ):
            raise PackageError(f"{pkg_name}: malformed binary_target entry")
        fw_name = framework["name"]
        if fw_name in seen_targets:
            raise PackageError(f"{pkg_name}: duplicate binary_target {fw_name!r}")
        seen_targets.add(fw_name)
        slices = framework.get("slices")
        if not isinstance(slices, list) or not slices:
            raise PackageError(f"{pkg_name}: malformed or empty binary_target slices")
        framework_rel = framework.get("path")
        if not isinstance(framework_rel, str) or not framework_rel.startswith(
            f"{pkg_name}/"
        ):
            raise PackageError(
                f"{pkg_name}: binary_target path outside package root: {framework_rel!r}"
            )
        path = _safe_child(payload, framework_rel, "binary target")
        canonical_fw_rel = path.relative_to(payload).as_posix()
        if framework_rel != canonical_fw_rel or not canonical_fw_rel.startswith(
            f"{pkg_name}/"
        ):
            raise PackageError(
                f"{pkg_name}: non-canonical binary_target path: {framework_rel!r}"
            )
        if expected_targets is not None:
            if fw_name not in expected_targets:
                raise PackageError(
                    f"{pkg_name}: binary_target {fw_name!r} not declared in Package.swift"
                )
            if canonical_fw_rel != expected_targets[fw_name]:
                raise PackageError(
                    f"{pkg_name}: binary_target {fw_name!r} path {framework_rel!r} "
                    f"!= Package.swift {expected_targets[fw_name]!r}"
                )
        if not path.is_dir():
            violations.append(f"{pkg_name}: missing {framework_rel}")
            continue
        actual_slices = {
            one.identifier: one.library.relative_to(payload).as_posix()
            for one in framework_slices(path)
        }
        present = set(actual_slices)
        declared_slices = set()
        for one in slices:
            if (
                not isinstance(one, dict)
                or not isinstance(one.get("identifier"), str)
                or not one["identifier"]
                or not isinstance(one.get("sha256"), str)
                or type(one.get("bytes")) is not int
                or one["bytes"] < 0
            ):
                raise PackageError(f"{pkg_name}: malformed slice entry")
            if one["identifier"] in declared_slices:
                raise PackageError(
                    f"{pkg_name}: duplicate slice identifier {one['identifier']!r}"
                )
            declared_slices.add(one["identifier"])
        if present != declared_slices:
            violations.append(
                f"{pkg_name}: {framework_rel} slices {sorted(present)} != "
                f"{sorted(declared_slices)}"
            )
        for one in slices:
            lib_rel = one.get("library")
            expected_lib_rel = actual_slices.get(one["identifier"])
            if (
                not isinstance(lib_rel, str)
                or (expected_lib_rel is not None and lib_rel != expected_lib_rel)
                or not lib_rel.startswith(f"{canonical_fw_rel}/{one['identifier']}/")
            ):
                raise PackageError(
                    f"{pkg_name}: slice {one['identifier']!r} library mismatch: {lib_rel!r}"
                )
            library = _safe_child(payload, lib_rel, "slice library")
            if (
                not library.is_file()
                or sha256(library) != one["sha256"]
                or library.stat().st_size != one["bytes"]
            ):
                violations.append(f"{pkg_name}: {lib_rel} missing or changed")
    if expected_targets is not None and seen_targets != set(expected_targets):
        violations.append(
            f"{pkg_name}: binary_targets {sorted(seen_targets)} != "
            f"Package.swift {sorted(expected_targets)}"
        )

    declared_files = entry.get("files")
    if not isinstance(declared_files, dict):
        violations.append(f"{entry['name']}: manifest missing files map")
    else:
        allowed_dirs: set[str] = {pkg_name}
        for rel in declared_files:
            if not isinstance(rel, str):
                continue
            if not rel.startswith(f"{pkg_name}/"):
                violations.append(
                    f"{pkg_name}: declared file outside package root: {rel}"
                )
                continue
            parts = rel.split("/")
            for depth in range(1, len(parts)):
                allowed_dirs.add("/".join(parts[:depth]))
        actual_files: dict[str, Path] = {}
        for path in _walk_tree(payload):
            if path.is_symlink():
                continue
            rel = path.relative_to(payload).as_posix()
            if path.is_dir():
                if rel not in allowed_dirs:
                    violations.append(f"{entry['name']}: unexpected directory {rel}")
                continue
            if not path.is_file():
                violations.append(f"{entry['name']}: special file {rel}")
                continue
            actual_files[rel] = path
        for rel in sorted(set(declared_files) - set(actual_files)):
            violations.append(f"{entry['name']}: missing {rel}")
        for rel in sorted(set(actual_files) - set(declared_files)):
            violations.append(f"{entry['name']}: unlisted file {rel}")
        for rel, expected_sha in sorted(declared_files.items()):
            path = actual_files.get(rel)
            if path is not None and sha256(path) != expected_sha:
                violations.append(f"{entry['name']}: sha256 mismatch {rel}")

    violations += check_tree(payload)
    if violations:
        raise PackageError("; ".join(violations))
    return manifest


def package_desktop_cli(binary: Path, dist: Path = DEFAULT_DIST) -> Packed:
    """Stage the exact archive exercised on macOS, preserving its mode across CI hosts."""
    version = _default_version()
    if not SEMVER_RE.fullmatch(version):
        raise PackageError(f"invalid CLI version: {version!r}")
    source = binary.absolute()
    with tempfile.TemporaryDirectory() as scratch:
        directory = Path(scratch) / DESKTOP.package / version
        asset = directory / DESKTOP.filename(version)
        metadata = desktop_cli.stage(source, asset, version)
        manifest = {
            "name": DESKTOP.package,
            "kind": DESKTOP.kind,
            "version": version,
            "source": source.relative_to(PROJECT_ROOT).as_posix()
            if source.is_relative_to(PROJECT_ROOT)
            else str(source),
            "tarball": asset.name,
            "sha256": sha256(asset),
            "bytes": asset.stat().st_size,
            **metadata,
        }
        (directory / "manifest.json").write_text(
            json.dumps(manifest, indent=2, sort_keys=True) + "\n", "utf-8"
        )
        verify_package(directory)
        dest = _publish_package_dir(dist, directory, DESKTOP.package, version, "CLI")
    return Packed(
        DESKTOP.package,
        version,
        DESKTOP.kind,
        dest / asset.name,
        dest / "manifest.json",
    )


def _verify_desktop_cli(directory: Path, manifest: dict) -> dict:
    version = _default_version()
    filename = DESKTOP.filename(version)
    if (
        directory.parent.name != DESKTOP.package
        or directory.name != version
        or manifest.get("version") != version
        or manifest.get("name") != DESKTOP.package
        or manifest.get("tarball") != filename
    ):
        raise PackageError(
            f"expected {DESKTOP.package} version {version} in {directory}"
        )
    asset = _safe_child(directory, filename, "CLI archive")
    _check_regular_file(asset, f"missing CLI archive: {asset}")
    if asset.stat().st_size != manifest.get("bytes") or sha256(asset) != manifest.get(
        "sha256"
    ):
        raise PackageError(f"CLI archive size or sha256 mismatch: {asset}")
    desktop_cli.verify(asset, version, manifest)
    return manifest


# --------------------------------------------------------------------------------------------------
# release (GitHub Release assets)
# --------------------------------------------------------------------------------------------------


def _public_archive(package: str, kind: str, version: str) -> str:
    archive = release_assets.BY_PACKAGE.get(package)
    if archive is None or archive.kind != kind:
        raise PackageError(f"unexpected release package: {package} ({kind})")
    return archive.filename(version)


def _check_inventory(assets: set[str], version: str, *, complete: bool) -> None:
    expected = {a.filename(version) for a in release_assets.ARCHIVES}
    if assets - expected or (complete and assets != expected):
        raise PackageError(
            f"release archive mismatch: missing={sorted(expected - assets)}, "
            f"extra={sorted(assets - expected)}"
        )


def _release_contents(manifest: dict, asset: Path) -> str:
    """Describe the archive attached to the release."""
    kind = manifest.get("kind", "npm")
    if kind == "maven":
        coordinates = manifest.get("coordinates")
        if not isinstance(coordinates, list) or not all(
            isinstance(c, dict)
            and isinstance(c.get("group"), str)
            and isinstance(c.get("artifact"), str)
            for c in coordinates
        ):
            raise PackageError(f"malformed Maven coordinates for {asset.name}")
        return ", ".join(
            f"{coordinate['group']}:{coordinate['artifact']}"
            for coordinate in coordinates
        )
    if kind == DESKTOP.kind:
        return "macOS arm64 CLI and MCP stdio server (Apple backend, no lab tools)"
    if kind == "xcframework":
        framework = manifest.get("framework")
        if not isinstance(framework, str) or not framework:
            raise PackageError(f"malformed xcframework metadata for {asset.name}")
        return f"{framework} (SwiftPM binaryTarget)"
    # Rewriting Package.swift can change both the compressed size and the directory entries.
    try:
        with tarfile.open(asset) as archive:
            entries = len(archive.getmembers())
    except _TAR_ERRORS as error:
        raise PackageError(
            f"cannot read release archive {asset.name}: {error}"
        ) from error
    suffix = " (Flutter FFI plugin)" if kind == "pub" else ""
    return f"{asset.stat().st_size} B, {entries} entries{suffix}"


def _single_version(directories: list[Path]) -> str:
    """The one version a release may hold."""
    versions: set[str] = set()
    for directory in directories:
        manifest_path = _check_package_dir(directory)
        manifest = _load_json_object(manifest_path, "package manifest")
        ver = _validate_single_segment(manifest.get("version"), "package version")
        versions.add(ver)
    if len(versions) != 1:
        raise PackageError(f"one release holds one version, found {sorted(versions)}")
    return next(iter(versions))


def _release_index(
    assets: list[tuple[str, str, dict]], release: Path, version: str
) -> dict:
    """The machine-readable half of a release: package → asset → sha256, and what it provides."""
    entries = []
    for name, kind, manifest in assets:
        entry: dict = {
            "asset": name,
            "bytes": (release / name).stat().st_size,
            "kind": kind,
            "package": manifest["name"],
            "sha256": sha256(release / name),
            "version": manifest["version"],
        }
        if kind == "maven":
            extract_to = _validate_single_segment(
                manifest.get("payload"), f"Maven extract_to for {name}"
            )
            coordinates = manifest.get("coordinates")
            if not isinstance(coordinates, list) or not coordinates:
                raise PackageError(f"malformed Maven release metadata for {name}")
            rendered_coords: list[str] = []
            for coordinate in coordinates:
                if (
                    not isinstance(coordinate, dict)
                    or not isinstance(coordinate.get("group"), str)
                    or not coordinate["group"]
                    or not isinstance(coordinate.get("artifact"), str)
                    or not coordinate["artifact"]
                ):
                    raise PackageError(f"malformed Maven coordinate for {name}")
                coord_version = coordinate.get("version", version)
                if not isinstance(coord_version, str) or not coord_version:
                    raise PackageError(f"malformed Maven coordinate version for {name}")
                rendered_coords.append(
                    f"{coordinate['group']}:{coordinate['artifact']}:{coord_version}"
                )
            if len(set(rendered_coords)) != len(rendered_coords):
                raise PackageError(f"duplicate Maven coordinates for {name}")
            entry["extract_to"] = extract_to
            entry["coordinates"] = rendered_coords
        elif kind == DESKTOP.kind:
            if entry["sha256"] != manifest["sha256"]:
                raise PackageError(f"CLI archive changed during export: {name}")
            entry.update(desktop_cli.verify(release / name, version, manifest))
        elif kind == "xcframework":
            entry["framework"] = manifest["framework"]
            entry["binary_target"] = manifest["binary_target"]
        entries.append(entry)
    return {"assets": entries, "schema": 1, "version": version}


def _release_url(version: str, asset: str) -> str:
    return f"https://github.com/VIDLG/blengine/releases/download/v{version}/{asset}"


_APPLE_SLICE_HEADER_FILES = (
    "module.modulemap",
    "bleng_coreFFI.h",
    "bleng_ffiFFI.h",
)


def _verify_apple_zip(path: Path) -> None:
    """Check SwiftPM's slice inventory, namespaced headers, and member hygiene in the ZIP."""
    root = f"{APPLE_TARGET}.xcframework"
    expected = {
        (spec.platform, spec.variant): sorted(spec.targets) for spec in SLICES.values()
    }
    identifiers: set[str] = set()
    try:
        with zipfile.ZipFile(path) as archive:
            seen: set[str] = set()
            file_members: set[str] = set()
            dir_members: set[str] = set()
            for member_info in archive.infolist():
                member_name = member_info.filename
                if (
                    member_info.orig_filename != member_info.filename
                    or "\x00" in member_info.orig_filename
                ):
                    raise PackageError(
                        f"{path.name}: NUL-truncated XCFramework ZIP path: {member_info.orig_filename!r}"
                    )
                if member_info.flag_bits & 0x1:
                    raise PackageError(
                        f"{path.name}: encrypted entry in XCFramework ZIP: {member_name}"
                    )
                mode = (member_info.external_attr >> 16) & 0o170000
                if stat.S_ISLNK(mode):
                    raise PackageError(
                        f"{path.name}: symlink in XCFramework ZIP: {member_name}"
                    )
                if mode != 0:
                    if member_info.is_dir():
                        if not stat.S_ISDIR(mode):
                            raise PackageError(
                                f"{path.name}: invalid directory mode in XCFramework ZIP: {member_name}"
                            )
                    elif not stat.S_ISREG(mode):
                        raise PackageError(
                            f"{path.name}: non-regular file mode in XCFramework ZIP: {member_name}"
                        )
                if member_info.is_dir():
                    if (
                        member_info.file_size != 0
                        or member_info.CRC != 0
                        or (
                            member_info.compress_type == zipfile.ZIP_STORED
                            and member_info.compress_size != 0
                        )
                        or archive.read(member_info)
                    ):
                        raise PackageError(
                            f"{path.name}: non-empty directory in XCFramework ZIP: {member_name}"
                        )
                    stripped = member_name.removesuffix("/")
                else:
                    if member_name.endswith("/"):
                        raise PackageError(
                            f"{path.name}: invalid XCFramework ZIP path: {member_name}"
                        )
                    stripped = member_name
                raw_parts = stripped.split("/")
                posix = PurePosixPath(stripped)
                normalized = posix.as_posix()
                if (
                    not stripped
                    or member_name.startswith("/")
                    or "\\" in member_name
                    or ".." in posix.parts
                    or "." in raw_parts
                    or "" in raw_parts
                    or not posix.parts
                    or posix.parts[0] != root
                ):
                    raise PackageError(
                        f"{path.name}: invalid XCFramework ZIP path: {member_name}"
                    )
                if normalized in seen:
                    raise PackageError(
                        f"{path.name}: duplicate XCFramework ZIP entry: {member_name}"
                    )
                seen.add(normalized)
                if member_info.is_dir():
                    dir_members.add(normalized)
                else:
                    file_members.add(normalized)

            info = plistlib.loads(archive.read(f"{root}/Info.plist"))
            if not isinstance(info, dict):
                raise PackageError(f"{path.name}: invalid XCFramework Info.plist root")
            libraries = info["AvailableLibraries"]
            if not isinstance(libraries, list):
                raise PackageError(f"{path.name}: invalid XCFramework slice list")
            expected_files = {f"{root}/Info.plist"}
            for library in libraries:
                if not isinstance(library, dict):
                    raise PackageError(f"{path.name}: invalid XCFramework slice entry")
                identifier = library["LibraryIdentifier"]
                platform = library["SupportedPlatform"]
                variant = library.get("SupportedPlatformVariant")
                architectures = library["SupportedArchitectures"]
                if (
                    not isinstance(identifier, str)
                    or not isinstance(platform, str)
                    or (variant is not None and not isinstance(variant, str))
                    or not isinstance(architectures, list)
                    or not all(isinstance(arch, str) for arch in architectures)
                    or not identifier.startswith(f"{platform}-")
                    or Path(identifier).name != identifier
                    or identifier in identifiers
                    or expected.pop((platform, variant), None) != sorted(architectures)
                ):
                    raise PackageError(
                        f"{path.name}: invalid XCFramework slice {identifier}"
                    )
                if library.get("HeadersPath") != "Headers":
                    raise PackageError(
                        f"{path.name}: invalid HeadersPath for {identifier}: "
                        f"{library.get('HeadersPath')!r}"
                    )
                identifiers.add(identifier)
                filename = library["LibraryPath"]
                if (
                    not isinstance(filename, str)
                    or not filename.endswith(".a")
                    or Path(filename).name != filename
                ):
                    raise PackageError(f"{path.name}: invalid library for {identifier}")
                member = f"{root}/{identifier}/{filename}"
                expected_files.add(member)
                for header in _APPLE_SLICE_HEADER_FILES:
                    expected_files.add(
                        f"{root}/{identifier}/Headers/{APPLE_TARGET}/{header}"
                    )
            if expected:
                raise PackageError(
                    f"{path.name}: missing XCFramework slices {list(expected)}"
                )
            if file_members != expected_files:
                missing = sorted(expected_files - file_members)
                extra = sorted(file_members - expected_files)
                raise PackageError(
                    f"{path.name}: XCFramework ZIP file mismatch "
                    f"(missing={missing}, extra={extra})"
                )
            allowed_dirs: set[str] = set()
            for expected_file in expected_files:
                parts = expected_file.split("/")
                for i in range(1, len(parts)):
                    allowed_dirs.add("/".join(parts[:i]))
            extra_dirs = dir_members - allowed_dirs
            if extra_dirs:
                raise PackageError(
                    f"{path.name}: unexpected XCFramework ZIP directories: {sorted(extra_dirs)}"
                )
            for member in sorted(expected_files):
                total = 0
                with archive.open(member) as payload:
                    while chunk := payload.read(1024 * 1024):
                        total += len(chunk)
                if total == 0:
                    raise PackageError(f"{path.name}: empty member {member}")
    except (
        *_ZIP_ERRORS,
        plistlib.InvalidFileException,
        ExpatError,
        LookupError,
        TypeError,
        ValueError,
        AttributeError,
        RuntimeError,
    ) as error:
        raise PackageError(f"{path.name}: invalid XCFramework ZIP: {error}") from error


def _verify_maven_release_archive(
    asset: Path, entry: dict, version: str, *, complete: bool
) -> None:
    """Verify the exported Android Maven tarball's structure, coordinates, and payload."""
    extract_to = entry.get("extract_to")
    try:
        _validate_single_segment(extract_to, "Maven extract_to")
    except PackageError as error:
        raise PackageError(f"{asset.name}: {error}") from error
    coordinates = entry.get("coordinates")
    if (
        not isinstance(coordinates, list)
        or not coordinates
        or not all(isinstance(coord, str) and coord for coord in coordinates)
        or len(set(coordinates)) != len(coordinates)
    ):
        raise PackageError(f"{asset.name}: invalid Maven coordinates in release index")
    with tempfile.TemporaryDirectory() as scratch:
        unpacked = Path(scratch)
        try:
            with tarfile.open(asset) as archive:
                _validate_tar_members(
                    archive,
                    root_name=extract_to,
                    label=asset.name,
                    kind="Maven tarball",
                )
                archive.extractall(unpacked, filter="data")
        except _TAR_ERRORS as error:
            raise PackageError(
                f"{asset.name}: cannot extract Maven tarball: {error}"
            ) from error
        repo = _safe_child(unpacked, extract_to, "Maven extract_to")
        if not repo.is_dir():
            raise PackageError(f"{asset.name}: missing extracted {extract_to}/")
        violations = check_tree(repo)
        if violations:
            raise PackageError(f"{asset.name}: {'; '.join(violations)}")
        discovered_coords = discover_coordinates(repo)
        discovered = {coord.label for coord in discovered_coords}
        if len(discovered_coords) != len(discovered):
            raise PackageError(
                f"{asset.name}: duplicate Maven coordinate directories in archive"
            )
        if discovered != set(coordinates):
            raise PackageError(
                f"{asset.name}: Maven coordinates {sorted(discovered)} != {sorted(coordinates)}"
            )
        wrong_versions = sorted(
            {coord.version for coord in discovered_coords if coord.version != version}
        )
        if wrong_versions:
            raise PackageError(
                f"{asset.name}: Maven coordinate versions {wrong_versions} != {version!r}"
            )
        allowed_coord_dirs = {coord.directory for coord in discovered_coords}
        allowed_metadata_files = {
            coord.directory.parent / "maven-metadata.xml" for coord in discovered_coords
        }
        allowed_dirs: set[Path] = {repo}
        for coord in discovered_coords:
            current = coord.directory
            while current != repo and current.is_relative_to(repo):
                allowed_dirs.add(current)
                current = current.parent
        for coord in discovered_coords:
            metadata_xml = coord.directory.parent / "maven-metadata.xml"
            if metadata_xml.is_file():
                try:
                    android_audit.validate_maven_metadata(
                        metadata_xml,
                        group=coord.group,
                        artifact=coord.artifact,
                        version=coord.version,
                    )
                except (RuntimeError, OSError) as error:
                    raise PackageError(f"{asset.name}: {error}") from error
        for path in _walk_tree(repo):
            if path.is_dir():
                if path not in allowed_dirs:
                    raise PackageError(
                        f"{asset.name}: unexpected directory in Maven tarball: "
                        f"{path.relative_to(repo).as_posix()}"
                    )
                continue
            if not path.is_file():
                continue
            if path.suffix in android_audit.CHECKSUM_SUFFIXES:
                try:
                    base = android_audit.checksum_base(path)
                except RuntimeError as error:
                    raise PackageError(f"{asset.name}: {error}") from error
            else:
                base = path
            if (
                path.parent not in allowed_coord_dirs
                and base not in allowed_metadata_files
            ):
                raise PackageError(
                    f"{asset.name}: unexpected file in Maven tarball: "
                    f"{path.relative_to(repo).as_posix()}"
                )
            if path.suffix in android_audit.CHECKSUM_SUFFIXES:
                try:
                    android_audit.validate_checksum_sidecar(path)
                except (RuntimeError, OSError) as error:
                    raise PackageError(f"{asset.name}: {error}") from error
        if complete:
            _audit_android_payload(repo, version=version)


def _verify_mobile_archive(
    asset: Path, package: str, members: tuple[Path, ...], url: str, checksum: str
) -> None:
    expected = (url, checksum)
    root_name = members[0].parts[0]
    try:
        with tarfile.open(asset) as archive:
            _validate_tar_members(archive, root_name=root_name, label=asset.name)
            if package == "flutter_bleng":
                for info in archive:
                    rel_parts = Path(info.name).parts[1:]
                    if PUB_EXCLUDED_DIRS.intersection(rel_parts):
                        raise PackageError(
                            f"{asset.name}: local staging path: {info.name}"
                        )
                    if PUB_EXCLUDED_FILES.intersection(rel_parts):
                        raise PackageError(
                            f"{asset.name}: excluded pub file: {info.name}"
                        )
                for required in PUB_REQUIRED_FILES:
                    info = archive.getmember(f"{package}/{required}")
                    if not info.isfile() or (
                        "CBlengFfiAnchor" in required and not info.size
                    ):
                        raise PackageError(
                            f"{asset.name}: invalid pub file: {info.name}"
                        )
            for member in members:
                info = archive.getmember(member.as_posix())
                stream = archive.extractfile(info) if info.isfile() else None
                if stream is None:
                    raise PackageError(f"{asset.name}: not a file: {member}")
                text = stream.read().decode("utf-8")
                targets = re.findall(
                    rf"\.binaryTarget\(\s*name:\s*\"{APPLE_TARGET}\",\s*"
                    r"url:\s*\"([^\"]+)\",\s*checksum:\s*\"([a-f0-9]{64})\"\s*\)",
                    text,
                )
                if (
                    targets != [expected]
                    or SWIFTPM_BINARY_PATH.search(text)
                    or f"apple/{APPLE_TARGET}.xcframework" in text
                ):
                    raise PackageError(
                        f"{asset.name}: {member} does not reference the exported {url}"
                    )
    except (KeyError, UnicodeError, *_TAR_ERRORS) as error:
        raise PackageError(
            f"{asset.name}: cannot read mobile package: {error}"
        ) from error


def _verify_mobile_assets(release: Path, assets: dict[str, dict], version: str) -> None:
    """Use the artifact version even when rebuilding in a randomly named scratch directory."""
    name = release_assets.APPLE.filename(version)
    native = assets.get(name, {})
    if name in assets:
        if (
            native.get("kind") != "xcframework"
            or native.get("binary_target") != APPLE_TARGET
            or native.get("framework") != f"{APPLE_TARGET}.xcframework"
        ):
            raise PackageError(f"{name}: invalid xcframework release index metadata")
        _verify_apple_zip(release / name)
    for asset, entry in assets.items():
        package = entry.get("package")
        members = MOBILE_SWIFT_MANIFESTS.get(package)
        if members is None:
            continue
        if (
            native.get("kind") != "xcframework"
            or native.get("binary_target") != APPLE_TARGET
        ):
            raise PackageError(f"{asset}: missing {name}")
        _verify_mobile_archive(
            release / asset,
            package,
            members,
            _release_url(version, name),
            native["sha256"],
        )


def _export_mobile_archive(
    source: Path,
    destination: Path,
    members: tuple[Path, ...],
    *,
    url: str,
    checksum: str,
) -> None:
    """Rewrite the packed input, never the checkout or the development archive."""
    with tempfile.TemporaryDirectory() as scratch:
        root = Path(scratch)
        root_name = members[0].parts[0]
        try:
            with tarfile.open(source) as archive:
                _validate_tar_members(archive, root_name=root_name, label=source.name)
                archive.extractall(root, filter="data")
        except _TAR_ERRORS as error:
            raise PackageError(
                f"{source.name}: cannot extract mobile package: {error}"
            ) from error
        for member in members:
            manifest = root / member
            if not manifest.is_file() or manifest.is_symlink():
                raise PackageError(f"{source.name}: missing SwiftPM manifest {member}")
            try:
                manifest_text = manifest.read_text("utf-8")
            except (OSError, UnicodeDecodeError) as error:
                raise PackageError(
                    f"{source.name}: invalid SwiftPM manifest {member}: {error}"
                ) from error
            rendered = render_release_swiftpm_manifest(
                manifest_text,
                binary_target=APPLE_TARGET,
                url=url,
                checksum=checksum,
            )
            # The checkout manifests also mention the local path in their comments.
            rendered = rendered.replace(
                f"`apple/{APPLE_TARGET}.xcframework`", "the local XCFramework"
            )
            manifest.write_text(rendered, encoding="utf-8", newline="\n")
        _deterministic_tarball(root / members[0].parts[0], destination)


def _write_release(
    directories: list[Path],
    release: Path,
    version: str,
    *,
    changelog_root: Path | None = PROJECT_ROOT,
    complete: bool = False,
) -> Path:
    """Render one release directory from already-validated package directories."""
    release.mkdir(parents=True, exist_ok=True)

    assets: list[tuple[str, str, dict]] = []
    mobile: list[tuple[Path, Path, tuple[Path, ...]]] = []
    for directory in directories:
        manifest = (
            verify_package(directory)
            if complete
            else _load_json_object(directory / "manifest.json", "package manifest")
        )
        kind = manifest.get("kind", "npm")
        name = manifest.get("name")
        if not isinstance(kind, str) or not isinstance(name, str) or not name:
            raise PackageError(f"malformed package manifest in {directory}")
        public_kind = "xcframework" if kind == "swiftpm" else kind
        asset = release / _public_archive(name, public_kind, version)
        if any(filename == asset.name for filename, _, _ in assets):
            raise PackageError(f"duplicate release archive: {asset.name}")
        if kind in ("npm", "pub", DESKTOP.kind):
            if kind == DESKTOP.kind and not complete:
                manifest = verify_package(directory)
            source = _safe_child(directory, manifest.get("tarball"), "tarball")
            if not source.is_file():
                raise PackageError(f"missing package tarball: {source}")
            if name in MOBILE_SWIFT_MANIFESTS:
                mobile.append((source, asset, MOBILE_SWIFT_MANIFESTS[name]))
            else:
                shutil.copy2(source, asset)
        elif kind == "maven":
            payload_rel = manifest.get("payload")
            payload = _safe_child(directory, payload_rel, "payload")
            _validate_single_segment(payload_rel, "Maven payload")
            if not payload.is_dir():
                raise PackageError(f"missing Maven payload directory: {payload}")
            if complete:
                _audit_android_payload(payload, version=version)
            _deterministic_tarball(payload, asset)
        elif kind == "swiftpm":
            pkg = manifest.get("package")
            targets = pkg.get("binary_targets") if isinstance(pkg, dict) else None
            if (
                not isinstance(targets, list)
                or len(targets) != 1
                or not isinstance(targets[0], dict)
                or targets[0].get("name") != APPLE_TARGET
            ):
                raise PackageError(f"expected one {APPLE_TARGET} SwiftPM binary target")
            payload_dir = _safe_child(directory, manifest.get("payload"), "payload")
            framework = _safe_child(
                payload_dir, targets[0].get("path"), "binary target"
            )
            if not framework.is_dir():
                raise PackageError(f"missing SwiftPM binary target: {framework}")
            _deterministic_zip(framework, asset)
            manifest = {
                "kind": public_kind,
                "name": name,
                "version": version,
                "framework": framework.name,
                "binary_target": APPLE_TARGET,
            }
        else:
            raise PackageError(f"unexpected package input: {kind}")
        assets.append((asset.name, public_kind, manifest))

    _check_inventory({name for name, _, _ in assets}, version, complete=complete)

    # The ZIP must be final before either consumer can embed its digest. Index only
    # the resulting archive bytes, independent of package traversal order.
    if mobile:
        native = [
            asset
            for asset, kind, info in assets
            if kind == "xcframework" and info["binary_target"] == APPLE_TARGET
        ]
        if len(native) != 1:
            raise PackageError(
                f"mobile release requires exactly one {APPLE_TARGET} XCFramework ZIP, found {len(native)}"
            )
        checksum = sha256(release / native[0])
        for source, asset, members in mobile:
            _export_mobile_archive(
                source,
                asset,
                members,
                url=_release_url(version, native[0]),
                checksum=checksum,
            )

    release_index = _release_index(assets, release, version)
    _verify_mobile_assets(
        release, {a["asset"]: a for a in release_index["assets"]}, version
    )
    index = release / RELEASE_INDEX
    index.write_text(
        json.dumps(release_index, indent=2, sort_keys=True) + "\n",
        "utf-8",
    )

    checksums = release / "SHA256SUMS"
    checksums.write_text(
        "\n".join(
            f"{sha256(release / name)}  {name}"
            for name in [asset_name for asset_name, _, _ in assets] + [RELEASE_INDEX]
        )
        + "\n",
        "utf-8",
    )
    report = [
        f"# Release {version}",
        "",
    ]
    try:
        notes = (
            find_release_notes(version, root=changelog_root)
            if changelog_root is not None
            else None
        )
    except (ChangelogError, OSError, UnicodeDecodeError) as error:
        raise PackageError(f"invalid release notes for {version}: {error}") from error
    if notes is not None:
        report += render_release_notes_markdown(notes) + [""]
    report += [
        "<details>",
        "<summary>Artifacts, Checksums &amp; Installation</summary>",
        "",
        (
            "Verify downloaded release assets against `SHA256SUMS` (or inspect machine-readable "
            f"`{RELEASE_INDEX}`):"
        ),
        "",
        "```sh",
        "sha256sum -c SHA256SUMS",
        "```",
        "",
        "| Asset | Kind | Package | Contents |",
        "|---|---|---|---|",
    ]
    for name, kind, manifest in assets:
        report.append(
            f"| `{name}` | {kind} | {manifest['name']}@{version} | "
            f"{_release_contents(manifest, release / name)} |"
        )

    # The consuming snippets describe the files that are actually here: a dist that holds only an
    # npm package must not read like it also ships native archives, and names must match the assets.
    report += ["", "### Installation snippets", ""]
    for name, kind, manifest in assets:
        if kind == DESKTOP.kind:
            report += [
                (
                    "macOS (Apple Silicon) — not distribution-signed or notarized. "
                    "For offline MCP over stdio, run the executable with `mcp --backend fake`."
                ),
                "",
                "```sh",
                f"tar xzf {name}",
                f"./{manifest['extract_to']}/{DESKTOP.package} --help",
                "```",
                "",
            ]
    archives = [
        (name, manifest["payload"])
        for name, kind, manifest in assets
        if kind == "maven"
    ]
    if archives:
        report += ["```sh"]
        report += [f"tar xzf {name}  # -> {payload}/" for name, payload in archives]
        report += ["```", ""]
    npm_assets = [(name, manifest) for name, kind, manifest in assets if kind == "npm"]
    for name, manifest in npm_assets:
        report += [
            f"Install `{manifest['name']}`",
            "",
            "```sh",
            f"pnpm add file:./{name}",
            "```",
            "",
        ]
        if manifest["name"] == release_assets.TAURI.package:
            report += [
                (
                    f"Pair the Tauri 2 guest with `@tauri-apps/api` and the [Rust plugin at v{version}]"
                    f"(https://github.com/VIDLG/blengine/tree/v{version}/integrations/tauri-plugin-bleng). "
                    "Use the matching Git tag or checkout path. Enable `apple-backend` on Apple. "
                    "Android selects its backend automatically. Grant the required Tauri ACL permissions "
                    "(for example `bleng:default`). Tauri builds the Rust backend directly and needs "
                    "neither mobile binary."
                ),
                "",
            ]
    pub_assets = [(name, manifest) for name, kind, manifest in assets if kind == "pub"]
    if pub_assets:
        pub_name, pub_manifest = pub_assets[0]
        report += [
            "Flutter — extract the plugin archive and reference it from `pubspec.yaml`:",
            "",
            "```yaml",
            "dependencies:",
            f"  {pub_manifest['name']}:",
            f"    path: ./{pub_manifest['name']}  # extracted from {pub_name}",
            "```",
            "",
        ]
    if any(kind == "maven" for _, kind, _ in assets):
        report += [
            "Android — `settings.gradle.kts` (the extracted path) and the module dependency:",
            "",
            "```kotlin",
            'maven { url = uri("<abs path to repo>") }',
            f'api("dev.blengine:bleng:{version}")',
            "```",
            "",
        ]
    xcframeworks = [
        (name, manifest) for name, kind, manifest in assets if kind == "xcframework"
    ]
    if xcframeworks:
        report += [
            "iOS and macOS — SwiftPM (`Package.swift` binaryTarget against this GitHub Release):",
            "",
            "```swift",
        ]
        for asset_name, manifest in xcframeworks:
            digest = sha256(release / asset_name)
            report += [
                ".binaryTarget(",
                f'    name: "{manifest["binary_target"]}",',
                f'    url: "{_release_url(version, asset_name)}",',
                f'    checksum: "{digest}"',
                ")",
            ]
        report += ["```", ""]
    report += ["</details>", ""]
    (release / "RELEASE.md").write_text("\n".join(report), "utf-8")
    return release


def render_release_swiftpm_manifest(
    manifest_text: str,
    *,
    binary_target: str,
    url: str,
    checksum: str,
) -> str:
    """Rewrite a local-path SwiftPM `.binaryTarget` to a published `url:` + `checksum:` entry."""
    if not isinstance(checksum, str) or not re.fullmatch(r"[0-9a-f]{64}", checksum):
        raise PackageError(f"invalid SwiftPM binaryTarget checksum: {checksum!r}")
    if (
        not isinstance(url, str)
        or not url
        or '"' in url
        or "\\" in url
        or any(ch.isspace() or ord(ch) < 0x20 or ord(ch) == 0x7F for ch in url)
    ):
        raise PackageError(f"invalid SwiftPM binaryTarget url: {url!r}")
    pattern = re.compile(
        rf'(\.binaryTarget\(\s*\n(\s*)name:\s*"{re.escape(binary_target)}",\s*\n\2)path:\s*"[^"]+"(\s*\n\s*\))'
    )
    rendered, count = pattern.subn(
        lambda m: (
            f'{m.group(1)}url: "{url}",\n{m.group(2)}checksum: "{checksum}"{m.group(3)}'
        ),
        manifest_text,
    )
    if count != 1:
        raise PackageError(
            f"expected exactly one local-path .binaryTarget(name: {binary_target!r}) in Package.swift, found {count}"
        )
    return rendered


def render_rn_spm_from_release(
    *,
    base_url: str,
    dist: Path = DEFAULT_DIST,
    manifest: Path = PROJECT_ROOT
    / "integrations"
    / "react-native-bleng"
    / "Package.swift",
) -> str:
    """Render the release SwiftPM manifest using the xcframework checksum in `dist/release/`."""
    dist = _validate_dist_root(dist)
    root = dist / RELEASE_DIRECTORY
    try:
        if root.is_symlink():
            raise PackageError(f"release directory must not be a symlink: {root}")
        releases = (
            [
                path
                for path in sorted(root.iterdir())
                if path.is_dir() or path.is_symlink()
            ]
            if root.is_dir()
            else []
        )
    except OSError as error:
        raise PackageError(f"cannot read release directory {root}: {error}") from error
    for candidate in releases:
        if candidate.is_symlink():
            raise PackageError(
                f"release version directory must not be a symlink: {candidate}"
            )
    if len(releases) != 1:
        raise PackageError(
            f"expected one release directory under {root}; run `just package::release` first"
        )
    index_path = releases[0] / RELEASE_INDEX
    _check_regular_file(
        index_path, f"release is missing {RELEASE_INDEX}: {releases[0]}"
    )
    index = _load_json_object(index_path, RELEASE_INDEX)
    assets_list = index.get("assets")
    if not isinstance(assets_list, list):
        raise PackageError(f"release index missing assets list: {index_path}")
    xcframeworks = [
        entry
        for entry in assets_list
        if isinstance(entry, dict) and entry.get("kind") == "xcframework"
    ]
    if len(xcframeworks) != 1:
        raise PackageError(
            f"expected one xcframework release asset in {index_path}, "
            f"found {len(xcframeworks)}"
        )
    entry = xcframeworks[0]
    if not isinstance(base_url, str):
        raise PackageError(f"invalid release base_url: {base_url!r}")
    cleaned_base = base_url.rstrip("/")
    if (
        not cleaned_base
        or "?" in cleaned_base
        or "#" in cleaned_base
        or any(ch.isspace() or ord(ch) < 0x20 or ord(ch) == 0x7F for ch in cleaned_base)
    ):
        raise PackageError(f"invalid release base_url: {base_url!r}")
    try:
        parsed_base = urllib.parse.urlsplit(cleaned_base)
        _ = parsed_base.port
    except ValueError as error:
        raise PackageError(f"invalid release base_url: {base_url!r}") from error
    if (
        parsed_base.scheme not in {"http", "https"}
        or not parsed_base.hostname
        or parsed_base.username is not None
        or parsed_base.password is not None
        or parsed_base.query
        or parsed_base.fragment
    ):
        raise PackageError(f"invalid release base_url: {base_url!r}")
    asset_name = entry.get("asset")
    binary_target = entry.get("binary_target")
    expected_sha = entry.get("sha256")
    if (
        not isinstance(asset_name, str)
        or not isinstance(binary_target, str)
        or not isinstance(expected_sha, str)
    ):
        raise PackageError(f"malformed xcframework asset entry in {index_path}")
    _validate_single_segment(asset_name, "xcframework asset")
    asset_path = _safe_child(releases[0], asset_name, "xcframework asset")
    if not asset_path.is_file() or sha256(asset_path) != expected_sha:
        raise PackageError(f"xcframework asset digest mismatch: {asset_path}")
    url = f"{cleaned_base}/{asset_name}"
    manifest_path = Path(manifest)
    _check_regular_file(
        manifest_path,
        f"cannot read SwiftPM manifest {manifest_path}: not a regular file",
    )
    try:
        manifest_text = manifest_path.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as error:
        raise PackageError(
            f"cannot read SwiftPM manifest {manifest_path}: {error}"
        ) from error
    return render_release_swiftpm_manifest(
        manifest_text,
        binary_target=binary_target,
        url=url,
        checksum=expected_sha,
    )


def build_release(dist: Path = DEFAULT_DIST, *, complete: bool = False) -> Path:
    """Export public archives atomically. Publication requires all five SDKs and the CLI."""
    dist = _validate_dist_root(dist)
    directories = dist_packages(dist)
    if not directories:
        raise PackageError(f"nothing packed under {dist} (run `just package all`)")
    version = _single_version(directories)
    release_root = dist / RELEASE_DIRECTORY
    try:
        if release_root.is_symlink():
            raise PackageError(
                f"release directory must not be a symlink: {release_root}"
            )
        if release_root.exists() and not release_root.is_dir():
            raise PackageError(f"release root must be a directory: {release_root}")
        release = _safe_child(release_root, version, "release version")
        # An export is a snapshot of one version: a leftover `release/0.0.0` after a version bump is
        # never a second answer, and leaving it behind would make `verify` refuse two directories.
        with tempfile.TemporaryDirectory(dir=dist) as scratch:
            candidate_root = Path(scratch) / "candidate"
            candidate_root.mkdir()
            candidate_dir = _safe_child(candidate_root, version, "release version")
            candidate = _write_release(
                directories, candidate_dir, version, complete=complete
            )
            release.parent.mkdir(exist_ok=True)
            previous = Path(scratch) / "previous"
            if release.exists():
                release.rename(previous)
            try:
                candidate.rename(release)
            except OSError:
                if previous.exists():
                    previous.rename(release)
                raise
        _prune_other_versions(release, version)
    except OSError as error:
        raise PackageError(
            f"cannot build release under {release_root}: {error}"
        ) from error
    return release


def stale_release(dist: Path = DEFAULT_DIST) -> tuple[str, list[str]]:
    """Whether `dist/release/<version>/` still matches what the packages would produce.

    `absent` means nothing was exported yet — there is no wrong file set to fix, so it is not
    "stale". An export of an *older* version than the packages is leftover state and is reported
    `stale` (`stale-export:<version>`). `fresh`/`stale` otherwise compare every exported file
    (assets, `release.json`, `SHA256SUMS`, `RELEASE.md`) against a rebuild into a scratch directory.
    """
    try:
        dist = _validate_dist_root(dist)
        root = dist / RELEASE_DIRECTORY
        directories = dist_packages(dist)
        if not directories:
            if root.is_symlink():
                return "stale", [f"symlink-release-root:{root}"]
            if root.exists() and not root.is_dir():
                return "stale", [f"invalid-release-root:{root}"]
            if root.is_dir():
                strays = [path.name for path in sorted(root.iterdir())]
                if strays:
                    return "stale", [f"orphan-release:{name}" for name in strays]
            return "absent", []
        version = _single_version(directories)
        if root.is_symlink():
            raise PackageError(f"release directory must not be a symlink: {root}")
        if root.exists() and not root.is_dir():
            raise PackageError(f"release root must be a directory: {root}")
        release = _safe_child(root, version, "release version")
        entries = sorted(root.iterdir()) if root.is_dir() else []
    except (PackageError, OSError) as error:
        return "stale", [f"cannot-export:{error}"]

    symlinks = [path.name for path in entries if path.is_symlink()]
    if symlinks:
        return "stale", [f"symlink-export:{name}" for name in symlinks]
    non_dirs = [path.name for path in entries if not path.is_dir()]
    if non_dirs:
        return "stale", [f"stray-release-entry:{name}" for name in non_dirs]
    exports = [path.name for path in entries if path.is_dir()]
    # An older export after a version bump is leftover state: it is not this release's answer and
    # `verify` would refuse the two directories, so name it here instead of reporting `absent`.
    leftovers = [name for name in exports if name != version]
    if leftovers:
        return "stale", [f"stale-export:{name}" for name in leftovers]
    if not release.is_dir():
        return "absent", []
    try:
        stray_dirs = [
            path.relative_to(release).as_posix()
            for path in _walk_tree(release)
            if path.is_dir() and not path.is_symlink()
        ]
    except (PackageError, OSError) as error:
        return "stale", [f"cannot-export:{error}"]
    if stray_dirs:
        return "stale", [f"stray-dir:{name}" for name in stray_dirs]

    with tempfile.TemporaryDirectory() as scratch:
        try:
            rebuilt = _write_release(directories, Path(scratch), version)
            shipped_fp = _payload_fingerprint(release, exclude_manifest=False)
            rebuilt_fp = _payload_fingerprint(rebuilt, exclude_manifest=False)
        except (PackageError, OSError) as error:
            return "stale", [f"cannot-export:{error}"]
        changes = _fingerprint_changes(shipped_fp, rebuilt_fp)
    return ("fresh", []) if not changes else ("stale", changes)


def verify_release(dist: Path = DEFAULT_DIST, *, complete: bool = False) -> dict:
    """Re-check the release export: its index, its checksums, and every asset's bytes.

    Integrity only — it never re-packs (that is `verify_package` + `stale`). A release that lists
    an asset it does not carry, carries an asset its index does not list, or disagrees with
    `SHA256SUMS` is refused, and an export whose version is not the packed version is an orphan.
    """
    dist = _validate_dist_root(dist)
    root = dist / RELEASE_DIRECTORY
    try:
        if root.is_symlink():
            raise PackageError(f"release directory must not be a symlink: {root}")
        if root.exists() and not root.is_dir():
            raise PackageError(f"release root must be a directory: {root}")
        entries = sorted(root.iterdir()) if root.is_dir() else []
        for candidate in entries:
            if candidate.is_symlink():
                raise PackageError(
                    f"release version directory must not be a symlink: {candidate}"
                )
            if not candidate.is_dir():
                raise PackageError(
                    f"unexpected non-directory entry under release root: {candidate}"
                )
    except OSError as error:
        raise PackageError(f"cannot read release directory {root}: {error}") from error
    releases = entries
    if not releases:
        if complete:
            raise PackageError("missing complete release export")
        return {"releases": 0, "assets": 0}
    if len(releases) != 1:
        names = ", ".join(path.name for path in releases)
        raise PackageError(
            f"one release directory expected under {root}, found {names} "
            "(re-run `just package::release`)"
        )
    release = releases[0]
    version = release.name
    directories = dist_packages(dist)
    if not directories:
        raise PackageError(f"release export without packages: {release}")
    if _single_version(directories) != version:
        raise PackageError(
            f"release {version} does not match the packed version "
            f"({_single_version(directories)})"
        )

    index_path = release / RELEASE_INDEX
    _check_regular_file(index_path, f"release is missing {RELEASE_INDEX}: {release}")
    index = _load_json_object(index_path, RELEASE_INDEX)
    schema = index.get("schema")
    if type(schema) is not int or schema != 1:
        raise PackageError(f"release index schema {schema!r} is not 1")
    if index.get("version") != version:
        raise PackageError("release index names another version")

    assets_list = index.get("assets")
    if not isinstance(assets_list, list):
        raise PackageError("release index assets must be a list")
    expected: dict[str, dict] = {}
    for entry in assets_list:
        if not isinstance(entry, dict):
            raise PackageError(f"release index has a malformed asset entry: {entry!r}")
        asset = entry.get("asset")
        if (
            not isinstance(asset, str)
            or "\x00" in asset
            or Path(asset).name != asset
            or asset == RELEASE_INDEX
            or asset in expected
        ):
            raise PackageError(f"release index has a malformed asset: {asset!r}")
        if (
            entry.get("version") != version
            or not isinstance(entry.get("package"), str)
            or not isinstance(entry.get("kind"), str)
            or asset != _public_archive(entry["package"], entry["kind"], version)
        ):
            raise PackageError(f"unexpected release index entry: {asset}")
        path = release / asset
        _check_regular_file(path, f"release index names a missing asset: {asset}")
        try:
            actual_bytes = path.stat().st_size
        except OSError as error:
            raise PackageError(f"cannot stat release asset {path}: {error}") from error
        if type(entry.get("bytes")) is not int or actual_bytes != entry["bytes"]:
            raise PackageError(f"asset size does not match the index: {asset}")
        if not isinstance(entry.get("sha256"), str) or sha256(path) != entry["sha256"]:
            raise PackageError(f"asset sha256 does not match the index: {asset}")
        expected[asset] = entry
    if not expected:
        raise PackageError("release index lists no assets")
    _check_inventory(set(expected), version, complete=complete)
    try:
        release_names = {path.name for path in release.iterdir()}
    except OSError as error:
        raise PackageError(
            f"cannot inspect release directory {release}: {error}"
        ) from error
    extra = release_names - set(expected) - {RELEASE_INDEX, "SHA256SUMS", "RELEASE.md"}
    if extra:
        raise PackageError(f"unlisted release files: {sorted(extra)}")
    _verify_mobile_assets(release, expected, version)
    for asset, entry in expected.items():
        kind = entry.get("kind")
        if kind == "npm":
            verify_npm(
                release,
                {**entry, "name": entry["package"], "tarball": asset},
            )
        elif kind == "pub":
            verify_pub(
                release,
                {**entry, "name": entry["package"], "tarball": asset},
            )
        elif kind == DESKTOP.kind:
            desktop_cli.verify(release / asset, version, entry)
            staged = verify_package(
                _safe_child(dist, f"{DESKTOP.package}/{version}", "CLI package")
            )
            if (
                staged.get("kind") != DESKTOP.kind
                or staged["sha256"] != entry["sha256"]
            ):
                raise PackageError(
                    "released CLI differs from the verified staged archive"
                )
        elif kind == "maven":
            _verify_maven_release_archive(
                release / asset, entry, version, complete=complete
            )
    release_md = release / "RELEASE.md"
    _check_regular_file(release_md, f"release is missing RELEASE.md: {release}")

    sums_path = release / "SHA256SUMS"
    _check_regular_file(sums_path, f"release is missing SHA256SUMS: {release}")
    try:
        sums_text = sums_path.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as error:
        raise PackageError(f"invalid SHA256SUMS {sums_path}: {error}") from error
    listed: dict[str, str] = {}
    for line in sums_text.splitlines():
        parts = line.split("  ")
        if len(parts) != 2:
            raise PackageError(f"SHA256SUMS line is not `hash  name`: {line!r}")
        digest, name = parts
        if name in listed:
            raise PackageError(f"duplicate SHA256SUMS entry: {name}")
        listed[name] = digest
    if set(listed) != set(expected) | {RELEASE_INDEX}:
        raise PackageError("SHA256SUMS does not list exactly the release files")
    for name, digest in listed.items():
        if sha256(release / name) != digest:
            raise PackageError(f"SHA256SUMS digest does not match: {name}")
    return {"releases": 1, "assets": len(expected)}


# --------------------------------------------------------------------------------------------------
# dispatch
# --------------------------------------------------------------------------------------------------


def verify_package(directory: Path) -> dict:
    """Re-check one `dist/<name>/<version>/` directory against its manifest, by kind."""
    manifest_path = _check_package_dir(directory)
    manifest = _load_json_object(manifest_path, "package manifest")
    kind = manifest.get("kind", "npm")
    if kind == "npm":
        verified = verify_npm(directory, manifest)
        expected_entries = {"manifest.json", manifest["tarball"]}
    elif kind == DESKTOP.kind:
        verified = _verify_desktop_cli(directory, manifest)
        expected_entries = {"manifest.json", manifest["tarball"]}
    elif kind == "pub":
        verified = verify_pub(directory, manifest)
        expected_entries = {"manifest.json", manifest["tarball"]}
    elif kind == "maven":
        verified = verify_maven(directory, manifest)
        expected_entries = {"manifest.json", manifest["payload"]}
    elif kind == "swiftpm":
        verified = verify_swiftpm(directory, manifest)
        expected_entries = {"manifest.json", manifest["payload"]}
    else:
        raise PackageError(f"unknown manifest kind {kind!r} in {manifest_path}")
    try:
        root_entries = sorted(directory.iterdir())
    except OSError as error:
        raise PackageError(
            f"cannot inspect package directory {directory}: {error}"
        ) from error
    for child in root_entries:
        if child.is_symlink():
            raise PackageError(f"symlink in package directory: {child}")
        if child.name not in expected_entries:
            raise PackageError(f"unexpected entry in package directory: {child}")
    return verified


def dist_packages(dist: Path) -> list[Path]:
    """Every `<name>/<version>/` directory that carries a manifest (plus symlinked package slots).

    The depth is part of the definition: a package is `<dist>/<name>/<version>/` (an unscoped name)
    or `<dist>/@scope/<name>/<version>/` (an npm scope). A `manifest.json` that happens to sit
    *inside* a payload (a pod source tree can carry one) is not a package, and neither is the
    `release/` export. Symlinked scope/package/version directories are surfaced rather than skipped
    so downstream verification and staleness fail closed.
    """
    root = _validate_dist_root(dist)
    if not root.exists():
        return []
    found: list[Path] = []
    try:
        for top in sorted(root.iterdir()):
            if top.name == RELEASE_DIRECTORY:
                continue
            if top.is_symlink():
                found.append(top)
                continue
            if not top.is_dir():
                continue
            if top.name.startswith("@"):
                for pkg in sorted(top.iterdir()):
                    # A checkout upgraded from 0.3.0 can still have this retired package in its cache.
                    if (top.name, pkg.name) == (
                        "@blengine",
                        "bleng-core",
                    ) and not pkg.is_symlink():
                        continue
                    if pkg.is_symlink():
                        found.append(pkg)
                        continue
                    if not pkg.is_dir():
                        continue
                    for ver in sorted(pkg.iterdir()):
                        if ver.is_symlink():
                            found.append(ver)
                        elif ver.is_dir():
                            manifest = ver / "manifest.json"
                            if manifest.exists() or manifest.is_symlink():
                                found.append(ver)
            else:
                for ver in sorted(top.iterdir()):
                    if ver.is_symlink():
                        found.append(ver)
                    elif ver.is_dir():
                        manifest = ver / "manifest.json"
                        if manifest.exists() or manifest.is_symlink():
                            found.append(ver)
    except OSError as error:
        raise PackageError(f"cannot read dist root {root}: {error}") from error
    return sorted(found)


# --------------------------------------------------------------------------------------------------
# staleness
# --------------------------------------------------------------------------------------------------

# One report line stays readable; the count of what was not shown is printed after these.
_STALE_REASON_LIMIT = 8


def _input_path(recorded: str) -> Path:
    """A path as the manifest recorded it: checkout-relative, or absolute from another root."""
    if "\x00" in recorded:
        raise PackageError(f"invalid recorded source path: {recorded!r}")
    path = Path(recorded)
    return path if path.is_absolute() else PROJECT_ROOT / path


def _payload_fingerprint(
    directory: Path, *, exclude_manifest: bool = True
) -> dict[str, tuple[int, str]]:
    """Every payload file and directory of one package, keyed by its path inside the package."""
    fingerprint: dict[str, tuple[int, str]] = {}
    entries = _walk_tree(directory)
    for path in entries:
        if path.is_symlink():
            raise PackageError(f"symlink in payload: {path}")
        relative = path.relative_to(directory).as_posix()
        if path.is_dir():
            fingerprint[f"{relative}/"] = (0, "dir")
            continue
        if not path.is_file():
            raise PackageError(f"special entry in payload: {path}")
        if exclude_manifest and relative == "manifest.json":
            continue
        try:
            size = path.stat().st_size
        except OSError as error:
            raise PackageError(f"cannot stat payload file {path}: {error}") from error
        fingerprint[relative] = (size, sha256(path))
    return fingerprint


def _npm_payload(directory: Path) -> dict[str, tuple[int, str]]:
    """An npm or pub package's **content**: each tarball entry, not the tarball's bytes.

    Two machines can build a byte-different `.tgz` from identical sources (compression, tar headers),
    so staleness compares what is inside: a changed file is a changed package, a different container
    header is not. Delivery rules are still verified on the container by `verify_npm`/`verify_pub`.
    """
    manifest = _load_json_object(directory / "manifest.json", "package manifest")
    kind = manifest.get("kind", "npm")
    tarball_name = manifest.get("tarball")
    tarball = _safe_child(directory, tarball_name, "tarball")
    _validate_single_segment(tarball_name, "tarball")
    if not tarball.is_file():
        raise PackageError(
            f"manifest names a missing or non-regular tarball: {tarball}"
        )
    expected_entries = {"manifest.json", tarball_name}
    try:
        root_entries = sorted(directory.iterdir())
    except OSError as error:
        raise PackageError(
            f"cannot inspect package directory {directory}: {error}"
        ) from error
    for child in root_entries:
        if child.is_symlink():
            raise PackageError(f"symlink in package directory: {child}")
        if child.name not in expected_entries:
            raise PackageError(f"unexpected entry in package directory: {child}")
    if kind == "pub":
        expected_root = _validate_package_name(
            manifest.get("name"), kind="pub", label="pub package name"
        )
    else:
        expected_root = "package"
    payload: dict[str, tuple[int, str]] = {}
    dir_members: set[str] = set()
    try:
        with tarfile.open(tarball) as archive:
            _validate_tar_members(archive, root_name=expected_root, label=tarball.name)
            for member in archive.getmembers():
                if member.isdir():
                    dir_members.add(PurePosixPath(member.name.rstrip("/")).as_posix())
                    continue
                if not member.isfile():
                    continue
                extracted = archive.extractfile(member)
                assert extracted is not None
                payload[member.name] = (
                    member.size,
                    hashlib.sha256(extracted.read()).hexdigest(),
                )
    except _TAR_ERRORS as error:
        raise PackageError(f"cannot read npm tarball {tarball}: {error}") from error
    file_names = set(payload)
    for directory_entry in sorted(dir_members):
        if not any(name.startswith(f"{directory_entry}/") for name in file_names):
            payload[f"{directory_entry}/"] = (0, "dir")
    return payload


def _fingerprint_changes(
    shipped: dict[str, tuple[int, str]], rebuilt: dict[str, tuple[int, str]]
) -> list[str]:
    """What would change in `dist/` if this package were packed again, in stable order."""
    changes: list[str] = []
    for name in sorted(set(shipped) | set(rebuilt)):
        if name not in rebuilt:
            changes.append(f"stale-file:{name}")
        elif name not in shipped:
            changes.append(f"missing-file:{name}")
        elif shipped[name] != rebuilt[name]:
            changes.append(f"changed:{name}")
    return changes


def stale_package(directory: Path, runner=subprocess.run) -> tuple[str, list[str]]:
    """Whether re-running this package's recorded packer would change `dist/`.

    Returns `("fresh", [])`, `("stale", changes)` or `("unverifiable", reasons)`. The comparison
    is *content*, not timestamps: each input recorded in the manifest is packed again into a
    scratch dist and the two payload trees are compared file by file. `unverifiable` means a
    recorded input no longer exists (`.work/` is a deletable cache), which is a different answer
    from "out of date" and must not be reported as either.
    """
    manifest_path = _check_package_dir(directory)
    manifest = _load_json_object(manifest_path, "package manifest")
    kind = manifest.get("kind", "npm")
    if kind == DESKTOP.kind:
        verify_package(directory)
        recorded = manifest.get("source")
        if not isinstance(recorded, str) or not recorded:
            raise PackageError(f"manifest missing CLI source in {manifest_path}")
        binary = _input_path(recorded)
        if not binary.is_file():
            return "unverifiable", [f"input-gone:{binary}"]
        # A manifest is not authority to execute a program on the checking host.
        if (
            binary.is_symlink()
            or not binary.stat().st_mode & 0o100
            or sha256(binary) != manifest["binary_sha256"]
        ):
            return "stale", [f"stale-file:{binary}"]
        return "fresh", []
    if kind in ("npm", "pub"):
        source = manifest.get("source")
        if not isinstance(source, str) or not source:
            raise PackageError(f"manifest missing string source in {manifest_path}")
        sources = [_input_path(source)]
    elif kind == "maven":
        raw_sources = manifest.get("sources")
        if (
            not isinstance(raw_sources, list)
            or not raw_sources
            or not all(
                isinstance(recorded, str) and recorded for recorded in raw_sources
            )
        ):
            raise PackageError(f"manifest missing string sources in {manifest_path}")
        sources = [_input_path(recorded) for recorded in raw_sources]
    elif kind == "swiftpm":
        source = manifest.get("source")
        if not isinstance(source, str) or not source:
            raise PackageError(f"manifest missing string source in {manifest_path}")
        sources = [_input_path(source)]
    else:
        raise PackageError(f"unknown manifest kind {kind!r} in {manifest_path}")

    if kind in ("maven", "swiftpm"):
        pkg_name = manifest.get("name")
        pkg_version = manifest.get("version")
        if not isinstance(pkg_name, str) or not pkg_name:
            raise PackageError(f"manifest missing string name in {manifest_path}")
        _validate_package_name(pkg_name, kind=kind)
        _validate_single_segment(pkg_version, "package version")
        if kind == "maven":
            pkg_group = manifest.get("group")
            if not isinstance(pkg_group, str) or not pkg_group:
                raise PackageError(f"manifest missing string group in {manifest_path}")

    try:
        missing = [str(source) for source in sources if not source.is_dir()]
    except OSError as error:
        raise PackageError(
            f"invalid recorded source path in {manifest_path}: {error}"
        ) from error
    if missing:
        return "unverifiable", [f"input-gone:{path}" for path in missing]

    with tempfile.TemporaryDirectory() as scratch:
        rebuilt_root = Path(scratch)
        try:
            if kind == "npm":
                rebuilt = package_npm(sources[0], rebuilt_root, runner=runner)
            elif kind == "pub":
                rebuilt = package_pub(sources[0], rebuilt_root)
            elif kind == "maven":
                rebuilt = package_maven(
                    sources,
                    rebuilt_root,
                    manifest["name"],
                    manifest["group"],
                    manifest["version"],
                )
            else:
                rebuilt = package_swiftpm(
                    sources[0],
                    rebuilt_root,
                    manifest["name"],
                    manifest["version"],
                )
        except PackageError as error:
            # The recorded inputs no longer produce this package (a version bump, a renamed
            # coordinate, a delivery-rule violation): that is exactly "needs a rebuild".
            return "stale", [f"repack-failed:{error}"]
        changes = _fingerprint_changes(
            _npm_payload(directory)
            if kind in ("npm", "pub")
            else _payload_fingerprint(directory),
            _npm_payload(rebuilt.manifest.parent)
            if kind in ("npm", "pub")
            else _payload_fingerprint(rebuilt.manifest.parent),
        )
    return ("fresh", []) if not changes else ("stale", changes)


def _report_staleness(dist: Path, *, strict: bool = False) -> int:
    """Print one line per package plus the release; exit 1 when anything shipped is out of date."""
    try:
        directories = dist_packages(dist)
    except PackageError as error:
        print(f"dist=stale dir={dist} {error}")
        return 1
    counts = {"fresh": 0, "stale": 0, "unverifiable": 0}
    for directory in directories:
        pkg_name = directory.parent.name
        pkg_version = directory.name
        try:
            manifest_path = _check_package_dir(directory)
            manifest = _load_json_object(manifest_path, "package manifest")
            if isinstance(manifest.get("name"), str) and manifest["name"]:
                pkg_name = manifest["name"]
            if isinstance(manifest.get("version"), str) and manifest["version"]:
                pkg_version = manifest["version"]
            verdict, reasons = stale_package(directory)
        except PackageError as error:
            verdict, reasons = "stale", [str(error)]
        counts[verdict] += 1
        detail = _stale_detail(reasons)
        print(
            f"dist_package={verdict} name={pkg_name} "
            f"version={pkg_version} dir={directory}{detail}"
        )

    release_verdict, release_reasons = stale_release(dist)
    print(
        f"release={release_verdict} dir={Path(dist) / RELEASE_DIRECTORY}"
        f"{_stale_detail(release_reasons)}"
    )
    print(
        f"dist_packages={len(directories)} fresh={counts['fresh']} "
        f"stale={counts['stale']} unverifiable={counts['unverifiable']} "
        f"release={release_verdict}"
    )
    if counts["stale"] or release_verdict == "stale":
        return 1
    if strict and counts["unverifiable"]:
        return 1
    return 0


def _stale_detail(reasons: list[str]) -> str:
    """One report line stays readable; how many reasons were withheld is stated explicitly."""
    if not reasons:
        return ""
    shown = reasons[:_STALE_REASON_LIMIT]
    hidden = len(reasons) - len(shown)
    detail = " " + " ".join(shown)
    if hidden:
        detail += f" (+{hidden} more)"
    return detail


def _print_listing(dist: Path) -> int:
    directories = dist_packages(dist)
    for directory in directories:
        manifest_path = _check_package_dir(directory)
        manifest = _load_json_object(manifest_path, "package manifest")
        kind = manifest.get("kind", "npm")
        name = manifest.get("name")
        version = manifest.get("version")
        if (
            not isinstance(kind, str)
            or not isinstance(name, str)
            or not isinstance(version, str)
        ):
            raise PackageError(f"malformed package manifest in {directory}")
        if kind == "maven":
            coordinates = manifest.get("coordinates")
            if not isinstance(coordinates, list) or not all(
                isinstance(c, dict)
                and isinstance(c.get("group"), str)
                and isinstance(c.get("artifact"), str)
                for c in coordinates
            ):
                raise PackageError(f"malformed Maven coordinates in {directory}")
            detail = ", ".join(
                f"{coordinate['group']}:{coordinate['artifact']}"
                for coordinate in coordinates
            )
        elif kind == "swiftpm":
            pkg = manifest.get("package")
            if not isinstance(pkg, dict) or not isinstance(pkg.get("name"), str):
                raise PackageError(f"malformed SwiftPM metadata in {directory}")
            detail = pkg["name"]
        else:
            tarball = manifest.get("tarball", "")
            detail = tarball if isinstance(tarball, str) else repr(tarball)
        print(f"{kind:8} {name}@{version}  {detail}  {manifest.get('bytes', 0)} bytes")
    if not directories:
        print(f"dist={dist} is empty (run `just package rn`)")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    subcommands = parser.add_subparsers(dest="command", required=True)

    npm = subcommands.add_parser("npm", help="pack one npm source directory into dist/")
    npm.add_argument("source", type=Path)
    npm.add_argument("--dist", type=Path, default=DEFAULT_DIST)

    pub = subcommands.add_parser(
        "pub", help="pack one Flutter/Dart source directory into dist/"
    )
    pub.add_argument("source", type=Path)
    pub.add_argument("--dist", type=Path, default=DEFAULT_DIST)

    maven = subcommands.add_parser(
        "maven", help="merge staged Maven repositories into dist/"
    )
    maven.add_argument("--repo", type=Path, action="append", required=True)
    maven.add_argument("--name", default="bleng-android")
    maven.add_argument("--group", default="dev.blengine")
    maven.add_argument("--version", default=None)
    maven.add_argument("--dist", type=Path, default=DEFAULT_DIST)

    swiftpm = subcommands.add_parser(
        "swiftpm",
        help="pack a staged Apple SwiftPM tree (`Package.swift` + XCFramework) into dist/",
    )
    swiftpm.add_argument("--source", type=Path, required=True)
    swiftpm.add_argument("--name", default="bleng-apple")
    swiftpm.add_argument("--version", default=None)
    swiftpm.add_argument("--dist", type=Path, default=DEFAULT_DIST)

    cli = subcommands.add_parser(
        "desktop-cli", help="probe and pack a trusted macOS arm64 CLI"
    )
    cli.add_argument("--binary", type=Path, required=True)
    cli.add_argument("--dist", type=Path, default=DEFAULT_DIST)

    verify = subcommands.add_parser("verify", help="re-check every package under dist/")
    verify.add_argument("dist", type=Path, nargs="?", default=DEFAULT_DIST)
    verify.add_argument(
        "--complete",
        action="store_true",
        help="require all five SDK archives and the CLI",
    )
    verify.add_argument(
        "--allow-empty",
        action="store_true",
        help="pass when nothing was packed yet (a fresh checkout has no dist/)",
    )

    stale = subcommands.add_parser(
        "stale",
        help="report whether re-running each recorded packer would change dist/",
    )
    stale.add_argument("dist", type=Path, nargs="?", default=DEFAULT_DIST)
    stale.add_argument(
        "--strict",
        action="store_true",
        help="also fail when an input is gone, so freshness cannot be proven",
    )

    listing = subcommands.add_parser("list", help="print what dist/ holds")
    listing.add_argument("dist", type=Path, nargs="?", default=DEFAULT_DIST)

    release = subcommands.add_parser(
        "release", help="write the exact file set to attach to one GitHub Release"
    )
    release.add_argument("dist", type=Path, nargs="?", default=DEFAULT_DIST)
    release.add_argument(
        "--partial", action="store_true", help="allow a subset for package checks"
    )

    spm_release = subcommands.add_parser(
        "spm-release",
        help="render RN Package.swift with remote xcframework url + checksum from dist/release",
    )
    spm_release.add_argument(
        "--base-url",
        required=True,
        help="Release download base URL, e.g. https://github.com/VIDLG/blengine/releases/download/v0.1.0",
    )
    spm_release.add_argument("--dist", type=Path, default=DEFAULT_DIST)
    spm_release.add_argument(
        "--manifest",
        type=Path,
        default=PROJECT_ROOT / "integrations" / "react-native-bleng" / "Package.swift",
    )
    spm_release.add_argument("--out", type=Path, default=None)

    arguments = parser.parse_args(argv)
    if arguments.command == "desktop-cli":
        try:
            packed = package_desktop_cli(arguments.binary, arguments.dist)
        except (PackageError, OSError) as error:
            print(f"package=failed kind=cli reason={error}", file=sys.stderr)
            return 1
        print(
            f"package={packed.name} version={packed.version} kind=cli archive={packed.tarball}"
        )
        return 0

    if arguments.command == "npm":
        try:
            packed = package_npm(arguments.source, arguments.dist)
        except PackageError as error:
            print(f"package=failed kind=npm reason={error}", file=sys.stderr)
            return 1
        manifest = json.loads(packed.manifest.read_text(encoding="utf-8"))
        print(
            f"package={packed.name} version={packed.version} kind=npm entries={manifest['entries']} "
            f"bytes={manifest['bytes']} dir={packed.manifest.parent}"
        )
        return 0

    if arguments.command == "pub":
        try:
            packed = package_pub(arguments.source, arguments.dist)
        except PackageError as error:
            print(f"package=failed kind=pub reason={error}", file=sys.stderr)
            return 1
        manifest = json.loads(packed.manifest.read_text(encoding="utf-8"))
        print(
            f"package={packed.name} version={packed.version} kind=pub entries={manifest['entries']} "
            f"bytes={manifest['bytes']} dir={packed.manifest.parent}"
        )
        return 0

    if arguments.command == "maven":
        try:
            if arguments.name == release_assets.ANDROID.package:
                for repo in arguments.repo:
                    audit_version = arguments.version
                    try:
                        repo_is_dir = repo.is_dir()
                    except OSError as error:
                        raise PackageError(
                            f"cannot inspect Maven repository {repo}: {error}"
                        ) from error
                    if audit_version is None and repo_is_dir:
                        versions = {
                            coordinate.version
                            for coordinate in discover_coordinates(repo)
                        }
                        if len(versions) == 1:
                            audit_version = next(iter(versions))
                    _audit_android_payload(repo, version=audit_version)
            packed = package_maven(
                arguments.repo,
                arguments.dist,
                arguments.name,
                arguments.group,
                arguments.version,
            )
        except PackageError as error:
            print(f"package=failed kind=maven reason={error}", file=sys.stderr)
            return 1
        manifest = json.loads(packed.manifest.read_text(encoding="utf-8"))
        print(
            f"package={packed.name} version={packed.version} kind=maven "
            f"coordinates={len(manifest['coordinates'])} bytes={manifest['bytes']} "
            f"dir={packed.manifest.parent}"
        )
        return 0

    if arguments.command == "swiftpm":
        try:
            packed = package_swiftpm(
                arguments.source,
                arguments.dist,
                arguments.name,
                arguments.version,
            )
        except PackageError as error:
            print(f"package=failed kind=swiftpm reason={error}", file=sys.stderr)
            return 1
        manifest = json.loads(packed.manifest.read_text(encoding="utf-8"))
        print(
            f"package={packed.name} version={packed.version} kind=swiftpm "
            f"swift_package={manifest['package']['name']} bytes={manifest['bytes']} "
            f"dir={packed.manifest.parent}"
        )
        return 0

    if arguments.command == "list":
        try:
            return _print_listing(arguments.dist)
        except PackageError as error:
            print(f"dist_list=failed reason={error}", file=sys.stderr)
            return 1

    if arguments.command == "stale":
        return _report_staleness(arguments.dist, strict=arguments.strict)

    if arguments.command == "spm-release":
        try:
            rendered = render_rn_spm_from_release(
                base_url=arguments.base_url,
                dist=arguments.dist,
                manifest=arguments.manifest,
            )
        except PackageError as error:
            print(f"spm_release=failed reason={error}", file=sys.stderr)
            return 1
        if arguments.out is not None:
            try:
                out_path = arguments.out
                if out_path.is_symlink():
                    raise PackageError(f"refusing symlink output manifest: {out_path}")
                if out_path.exists() and not out_path.is_file():
                    raise PackageError(
                        f"output manifest is not a regular file: {out_path}"
                    )
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_text(rendered, encoding="utf-8", newline="\n")
            except (PackageError, OSError) as error:
                print(f"spm_release=failed reason={error}", file=sys.stderr)
                return 1
            print(f"spm_release_manifest={arguments.out}")
        else:
            sys.stdout.write(rendered)
        return 0

    if arguments.command == "release":
        try:
            release_directory = build_release(
                arguments.dist, complete=not arguments.partial
            )
        except PackageError as error:
            print(f"release=failed reason={error}", file=sys.stderr)
            return 1
        assets = sorted(
            path.name
            for path in release_directory.iterdir()
            if path.name not in ("RELEASE.md", "SHA256SUMS", RELEASE_INDEX)
        )
        print(f"release_dir={release_directory} assets={len(assets)}")
        for name in assets:
            print(f"  {name}")
        return 0

    dist = Path(arguments.dist)
    try:
        directories = dist_packages(dist)
    except PackageError as error:
        print(f"dist=failed dir={dist} reason={error}", file=sys.stderr)
        return 1
    failed = 0
    for directory in directories:
        try:
            verify_package(directory)
        except PackageError as error:
            print(
                f"dist_package=failed dir={directory} reason={error}", file=sys.stderr
            )
            failed += 1
    try:
        release = verify_release(dist, complete=arguments.complete)
    except PackageError as error:
        print(f"dist_release=failed reason={error}", file=sys.stderr)
        failed += 1
        release = {"releases": 0, "assets": 0}
    if failed:
        return 1
    if not directories and not release["releases"]:
        if arguments.allow_empty and not arguments.complete:
            print(f"dist_packages=0 (nothing packed under {dist}; gate passes)")
            return 0
        print(
            f"dist_packages=0 (nothing to verify under {dist})",
            file=sys.stderr,
        )
        return 1
    detail = f" release_assets={release['assets']}" if release["releases"] else ""
    print(f"dist_packages={len(directories)} verified={len(directories)}{detail}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
