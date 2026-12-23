"""Build and verify one distributable package under `dist/`.

**Why `dist/` and not `.work/staged`.** `.work/` is a build cache: machine-local, deletable, no
manifest, and it holds tool output (`android/.cxx`, `.gradle`, `site/`) that must never reach an
integrator. `dist/` is the *deliverable*: one directory per package name and version, the payload in
the ecosystem's own shape, and one `manifest.json` that answers "which artifact do I install, and
where did it come from" without reading this file or a justfile.

Four package kinds exist today, and the manifest says which one a directory is:

| kind | payload | who installs it |
|---|---|---|
| `npm` | a `pnpm pack` tarball | pnpm/npm |
| `pub` | a deterministic `.tar.gz` Flutter FFI plugin archive | pub / Flutter |
| `maven` | a local Maven repository (`<group path>/<artifact>/<version>/…`) | Gradle |
| `swiftpm` | local SwiftPM test tree (`Package.swift` + XCFramework + Swift sources) | CI and native tests. Only the XCFramework ZIP ships. |

All four are *packages*, never app releases: `private: true` is recorded as-is, nothing is
published, and a local `file:`/`maven { url }`/`:path` reference is how a consumer uses the result
during development.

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
import ctypes
import hashlib
import json
import os
import plistlib
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from dataclasses import dataclass
from pathlib import Path
from xml.parsers.expat import ExpatError

from tools.io.digest import sha256_file as sha256
from tools.packaging import android_audit, release_assets
from tools.packaging.changelog import (
    find_release_notes,
    render_release_notes_markdown,
)
from tools.packaging.release_assets import APPLE_TARGET, SLICES

PROJECT_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_DIST = PROJECT_ROOT / "dist"

# Directories that are tool output, never package content. Checked as *path segments of
# directories*: `android/build.gradle` is a file the package needs, `android/build/` is a cache.
FORBIDDEN_DIRECTORIES = frozenset(
    {
        "node_modules",
        ".build",
        ".cxx",
        ".gradle",
        ".kotlin",
        ".swiftpm",
        "site",
        "build",
        ".dart_tool",
        ".symlinks",
        "Pods",
    }
)
# Files whose content an integrator's build reads, so a machine-specific path inside one is a real
# defect rather than a comment in a document.
BUILD_FACING_SUFFIXES = (
    ".gradle",
    ".gradle.kts",
    ".json",
    ".kts",
    ".pom",
    ".module",
)
BUILD_FACING_NAMES = ("CMakeLists.txt", "Package.swift")
# Host filesystem metadata is never package content. It is refused from a payload (a Finder visit
# must not change what ships) and skipped when this tool copies a staged tree, so junk in `.work/`
# cannot poison `dist/` either.
OS_METADATA_NAMES = frozenset({".DS_Store", "__MACOSX", ".AppleDouble", ".LSOverride"})
ABSOLUTE_PATH_MARKERS = ("/Users/", "/home/", "/private/var/folders/", "C:\\Users\\")
CHECKOUT_RELATIVE_MARKERS = (".work/", "/../../")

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


class PackageError(RuntimeError):
    """The package could not be built or does not satisfy the delivery rules."""


@dataclass(frozen=True)
class Packed:
    """One built package, as recorded in its manifest."""

    name: str
    version: str
    kind: str
    tarball: Path | None
    manifest: Path


_DARWIN_CLONEFILE = None
if sys.platform == "darwin":
    try:
        _libsystem = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
        _libsystem.clonefile.argtypes = [
            ctypes.c_char_p,
            ctypes.c_char_p,
            ctypes.c_uint32,
        ]
        _libsystem.clonefile.restype = ctypes.c_int
        _DARWIN_CLONEFILE = _libsystem.clonefile
    except (OSError, AttributeError):
        _DARWIN_CLONEFILE = None


def copy_file_cow(src: str | os.PathLike[str], dst: str | os.PathLike[str]) -> str:
    """Copy one file using APFS copy-on-write clone when available, else `shutil.copy2`.

    Produces an independent inode (edits to one copy never mutate the other) while avoiding
    duplicate physical disk blocks for ~130 MB XCFramework archives on macOS APFS.
    """
    if _DARWIN_CLONEFILE is not None:
        src_bytes = os.fsencode(src)
        dst_bytes = os.fsencode(dst)
        if _DARWIN_CLONEFILE(src_bytes, dst_bytes, 0) == 0:
            return os.fspath(dst)
    return shutil.copy2(src, dst)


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


def _safe_child(root: Path, rel: object, label: str) -> Path:
    """Resolve one manifest-named relative path strictly within `root`, refusing symlinks."""
    if not isinstance(rel, str) or not rel:
        raise PackageError(f"invalid {label} path: {rel!r}")
    candidate_rel = Path(rel)
    if (
        candidate_rel.is_absolute()
        or not candidate_rel.parts
        or ".." in candidate_rel.parts
    ):
        raise PackageError(f"{label} escapes package directory: {rel!r}")
    cur = root
    for part in candidate_rel.parts:
        cur = cur / part
        if cur.is_symlink():
            raise PackageError(f"{label} must not be a symlink: {rel!r}")
    root_resolved = root.resolve()
    target = root / candidate_rel
    if not target.resolve().is_relative_to(root_resolved):
        raise PackageError(f"{label} escapes package directory: {rel!r}")
    return target


def check_tree(root: Path) -> list[str]:
    """The delivery rules that can be judged from an unpacked payload alone."""
    violations: list[str] = []
    for path in sorted(root.rglob("*")):
        relative = path.relative_to(root).as_posix()
        if path.is_symlink():
            violations.append(f"symlink shipped: {relative}")
            continue
        if path.is_dir():
            if path.name in FORBIDDEN_DIRECTORIES:
                violations.append(f"tool output shipped: {relative}/")
            elif path.name in OS_METADATA_NAMES:
                violations.append(f"host filesystem metadata shipped: {relative}/")
            continue
        if path.name in OS_METADATA_NAMES:
            violations.append(f"host filesystem metadata shipped: {relative}")
            continue
        if path.name.endswith(BUILD_FACING_SUFFIXES) or path.name in BUILD_FACING_NAMES:
            try:
                text = path.read_text(encoding="utf-8", errors="ignore")
            except OSError:
                continue
            for marker in ABSOLUTE_PATH_MARKERS:
                if marker in text:
                    violations.append(
                        f"absolute path in build-facing file: {relative} ({marker})"
                    )
            for marker in CHECKOUT_RELATIVE_MARKERS:
                if (
                    path.name == "Package.swift"
                    and marker == "/../../"
                    and ".work/" not in text
                ):
                    continue
                if marker in text:
                    violations.append(
                        f"checkout-relative reference: {relative} ({marker})"
                    )
    return violations


# --------------------------------------------------------------------------------------------------
# npm
# --------------------------------------------------------------------------------------------------


def _required_entry_points(unpacked: Path, declared: dict) -> list[str]:
    """Files the manifest's own `files` allowlist promises, plus `main` and `LICENSE`."""
    missing: list[str] = []
    package_root = unpacked / "package"
    if not (package_root / "LICENSE").is_file():
        missing.append("required file missing: LICENSE")
    main = declared.get("main")
    if isinstance(main, str) and not (package_root / main).is_file():
        missing.append(f"main entry point missing: {main}")
    files = declared.get("files")
    if isinstance(files, list):
        for entry in files:
            if not isinstance(entry, str):
                continue
            target = package_root / entry.rstrip("/")
            found = target.is_file() or (target.is_dir() and any(target.iterdir()))
            if not found:
                missing.append(f"`files` entry matched nothing: {entry}")
    return missing


def _prune_other_versions(destination: Path, keep: str) -> None:
    """One name holds one version: a stale `dist/<name>/0.0.0` is never a second answer."""
    root = destination.parent
    if not root.is_dir():
        return
    for sibling in root.iterdir():
        if sibling.is_dir() and sibling.name != keep:
            shutil.rmtree(sibling)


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
    declared = json.loads((source / "package.json").read_text(encoding="utf-8"))
    name = declared["name"]
    version = declared["version"]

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
        tarballs = sorted(packed_dir.glob("*.tgz"))
        if len(tarballs) != 1:
            raise PackageError(
                f"pnpm pack produced {len(tarballs)} tarballs, expected 1"
            )

        destination = Path(dist) / name / version
        destination.mkdir(parents=True, exist_ok=True)
        _prune_other_versions(destination, version)
        for stale in destination.glob("*.tgz"):
            stale.unlink()
        tarball = destination / tarballs[0].name
        shutil.move(str(tarballs[0]), tarball)

    with tempfile.TemporaryDirectory() as scratch:
        unpacked = Path(scratch)
        with tarfile.open(tarball) as archive:
            archive.extractall(unpacked, filter="data")
            entries = len(archive.getmembers())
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
            tarball.unlink(missing_ok=True)
            raise PackageError("; ".join(violations))
        if injected_license:
            _deterministic_tarball(package_root, tarball)
            with tarfile.open(tarball) as archive:
                entries = len(archive.getmembers())
        unpacked_bytes = sum(
            path.stat().st_size for path in unpacked.rglob("*") if path.is_file()
        )

    manifest = {
        "kind": "npm",
        "name": name,
        "version": version,
        "private": bool(declared.get("private", False)),
        "tarball": tarball.name,
        "sha256": sha256(tarball),
        "bytes": tarball.stat().st_size,
        "entries": entries,
        "unpacked_bytes": unpacked_bytes,
        "packer": "pnpm pack",
        "source": source.relative_to(PROJECT_ROOT).as_posix()
        if source.is_relative_to(PROJECT_ROOT)
        else str(source),
        **_git_fields(),
    }
    manifest_path = destination / "manifest.json"
    manifest_path.write_text(
        json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    return Packed(
        name=name, version=version, kind="npm", tarball=tarball, manifest=manifest_path
    )


def verify_npm(directory: Path, manifest: dict) -> dict:
    """Re-check one npm payload against its manifest."""
    tarball = _safe_child(directory, manifest.get("tarball"), "tarball")
    if not tarball.is_file():
        raise PackageError(f"manifest names a missing tarball: {tarball}")
    if sha256(tarball) != manifest["sha256"]:
        raise PackageError(f"sha256 does not match the manifest: {tarball}")
    if tarball.stat().st_size != manifest["bytes"]:
        raise PackageError(f"size does not match the manifest: {tarball}")

    with tempfile.TemporaryDirectory() as scratch:
        unpacked = Path(scratch)
        with tarfile.open(tarball) as archive:
            archive.extractall(unpacked, filter="data")
        declared = json.loads(
            (unpacked / "package" / "package.json").read_text(encoding="utf-8")
        )
        if declared.get("name") != manifest["name"]:
            raise PackageError(
                f"package name {declared.get('name')!r} != {manifest['name']!r}"
            )
        if declared.get("version") != manifest["version"]:
            raise PackageError(
                f"package version {declared.get('version')!r} != {manifest['version']!r}"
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
    if not pubspec_path.is_file():
        raise PackageError(f"missing pubspec.yaml: {pubspec_path}")
    text = pubspec_path.read_text(encoding="utf-8")
    name_match = re.search(r"^name:\s*([^\s#]+)", text, re.MULTILINE)
    version_match = re.search(r"^version:\s*([^\s#]+)", text, re.MULTILINE)
    if not name_match or not version_match:
        raise PackageError(f"pubspec.yaml missing name or version: {pubspec_path}")
    return name_match.group(1).strip(), version_match.group(1).strip()


def _copy_pub_entry(src: Path, dst: Path) -> None:
    if src.name in OS_METADATA_NAMES or src.name in PUB_EXCLUDED_FILES:
        return
    if src.is_symlink():
        raise PackageError(f"refusing to package symlink: {src}")
    if src.is_dir():
        if src.name in FORBIDDEN_DIRECTORIES or src.name in PUB_EXCLUDED_DIRS:
            return
        dst.mkdir(parents=True, exist_ok=True)
        for child in sorted(src.iterdir()):
            _copy_pub_entry(child, dst / child.name)
        return
    if src.is_file():
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst)


def package_pub(source: Path, dist: Path = DEFAULT_DIST) -> Packed:
    """Pack a Flutter/Dart package source tree into `dist/<name>/<version>/<name>-<version>.tar.gz`."""
    source = Path(source).resolve()
    name, version = _parse_pubspec_header(source / "pubspec.yaml")

    with tempfile.TemporaryDirectory() as scratch:
        staged_root = Path(scratch) / name
        staged_root.mkdir(parents=True, exist_ok=True)
        for item in PUB_ALLOWLIST:
            candidate = source / item
            if candidate.exists() or candidate.is_symlink():
                _copy_pub_entry(candidate, staged_root / item)
        if (
            not (staged_root / "LICENSE").is_file()
            and (PROJECT_ROOT / "LICENSE").is_file()
        ):
            shutil.copy2(PROJECT_ROOT / "LICENSE", staged_root / "LICENSE")

        violations = check_tree(staged_root.parent)
        for required in PUB_REQUIRED_FILES:
            if not (staged_root / required).is_file():
                violations.append(f"required pub file missing: {required}")
        if violations:
            raise PackageError("; ".join(violations))

        destination = Path(dist) / name / version
        destination.mkdir(parents=True, exist_ok=True)
        _prune_other_versions(destination, version)
        for stale in destination.glob("*.tar.gz"):
            stale.unlink()
        tarball = destination / f"{name}-{version}.tar.gz"
        _deterministic_tarball(staged_root, tarball)

    with tarfile.open(tarball) as archive:
        entries = len(archive.getmembers())
        unpacked_bytes = sum(m.size for m in archive.getmembers() if m.isfile())

    manifest = {
        "kind": "pub",
        "name": name,
        "version": version,
        "private": True,
        "tarball": tarball.name,
        "sha256": sha256(tarball),
        "bytes": tarball.stat().st_size,
        "entries": entries,
        "unpacked_bytes": unpacked_bytes,
        "packer": "dist pub",
        "source": source.relative_to(PROJECT_ROOT).as_posix()
        if source.is_relative_to(PROJECT_ROOT)
        else str(source),
        **_git_fields(),
    }
    manifest_path = destination / "manifest.json"
    manifest_path.write_text(
        json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    return Packed(
        name=name, version=version, kind="pub", tarball=tarball, manifest=manifest_path
    )


def verify_pub(directory: Path, manifest: dict) -> dict:
    """Re-check one Flutter/Dart pub archive against its manifest."""
    tarball = _safe_child(directory, manifest.get("tarball"), "tarball")
    if not tarball.is_file():
        raise PackageError(f"manifest names a missing tarball: {tarball}")
    if sha256(tarball) != manifest["sha256"]:
        raise PackageError(f"sha256 does not match the manifest: {tarball}")
    if tarball.stat().st_size != manifest["bytes"]:
        raise PackageError(f"size does not match the manifest: {tarball}")

    with tempfile.TemporaryDirectory() as scratch:
        unpacked = Path(scratch)
        with tarfile.open(tarball) as archive:
            archive.extractall(unpacked, filter="data")
        package_root = _safe_child(unpacked, manifest.get("name"), "package name")
        declared_name, declared_version = _parse_pubspec_header(
            package_root / "pubspec.yaml"
        )
        if declared_name != manifest["name"]:
            raise PackageError(
                f"pub package name {declared_name!r} != {manifest['name']!r}"
            )
        if declared_version != manifest["version"]:
            raise PackageError(
                f"pub package version {declared_version!r} != {manifest['version']!r}"
            )
        violations = check_tree(unpacked)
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
    for pom in sorted(repo.rglob("*.pom")):
        directory = pom.parent
        # `<group path>/<artifact>/<version>/` — the version is the last segment.
        version = directory.name
        artifact = directory.parent.name
        group_path = directory.parent.parent.relative_to(repo).parts
        if not group_path:
            continue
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
    except (OSError, RuntimeError, ValueError, zipfile.BadZipFile) as error:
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
    missing = [repo for repo in repos if not repo.is_dir()]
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
    resolved_version = version or next(iter(versions))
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

    destination = Path(dist) / name / resolved_version
    if destination.exists():
        shutil.rmtree(destination)
    _prune_other_versions(destination, resolved_version)
    payload = destination / MAVEN_PAYLOAD
    payload.mkdir(parents=True)

    coordinates_document = []
    for coordinate, repo in discovered:
        source_dir = coordinate.directory
        relative = source_dir.relative_to(repo)
        target_dir = payload / relative
        target_dir.mkdir(parents=True, exist_ok=True)
        files = []
        for source_file in sorted(source_dir.iterdir()):
            if source_file.name in OS_METADATA_NAMES:
                continue
            if source_file.is_symlink():
                shutil.rmtree(destination)
                raise PackageError(
                    f"{name}: refusing symlink in maven source: {source_file}"
                )
            if not source_file.is_file():
                continue
            target = target_dir / source_file.name
            shutil.copy2(source_file, target, follow_symlinks=False)
            files.append(
                {
                    "path": target.relative_to(payload).as_posix(),
                    "sha256": sha256(target),
                    "bytes": target.stat().st_size,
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

    violations = check_tree(payload)
    if violations:
        shutil.rmtree(destination)
        raise PackageError("; ".join(violations))

    payload_files = sum(len(coordinate["files"]) for coordinate in coordinates_document)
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
    manifest_path = destination / "manifest.json"
    manifest_path.write_text(
        json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    return Packed(
        name=name,
        version=resolved_version,
        kind="maven",
        tarball=None,
        manifest=manifest_path,
    )


def verify_maven(directory: Path, manifest: dict) -> dict:
    """Re-check a local Maven repository package against its manifest."""
    payload = _safe_child(directory, manifest.get("payload"), "payload")
    if not payload.is_dir():
        raise PackageError(f"manifest names a missing payload: {payload}")

    violations: list[str] = []
    group = manifest.get("group")
    listed_paths: set[str] = set()
    allowed_metadata_bases: set[str] = set()
    for coordinate in manifest["coordinates"]:
        if group is not None and coordinate["group"] != group:
            violations.append(
                f"{coordinate['artifact']}: group {coordinate['group']!r} != manifest {group!r}"
            )
        coord_segments = [
            *coordinate["group"].split("."),
            coordinate["artifact"],
            coordinate["version"],
        ]
        if any(
            not isinstance(seg, str)
            or not seg
            or seg in {".", ".."}
            or "/" in seg
            or "\\" in seg
            for seg in coord_segments
        ):
            raise PackageError(
                f"invalid Maven coordinate path segments: {coord_segments!r}"
            )
        expected_dir = _safe_child(
            payload, "/".join(coord_segments), "coordinate directory"
        )
        allowed_metadata_bases.add(
            (expected_dir.parent / "maven-metadata.xml").relative_to(payload).as_posix()
        )
        expected_resolved = expected_dir.resolve()
        for entry in coordinate["files"]:
            rel_entry = Path(entry["path"])
            listed_paths.add(entry["path"])
            if rel_entry.is_absolute() or ".." in rel_entry.parts:
                violations.append(
                    f"{coordinate['artifact']}: {entry['path']} is not under the coordinate path"
                )
                continue
            path = payload / rel_entry
            if path.is_symlink() or not path.is_file():
                violations.append(f"{coordinate['artifact']}: missing {entry['path']}")
                continue
            if not path.resolve().is_relative_to(expected_resolved):
                violations.append(
                    f"{coordinate['artifact']}: {entry['path']} is not under the coordinate path"
                )
                continue
            if sha256(path) != entry["sha256"]:
                violations.append(
                    f"{coordinate['artifact']}: sha256 mismatch {entry['path']}"
                )
            if path.stat().st_size != entry["bytes"]:
                violations.append(
                    f"{coordinate['artifact']}: size mismatch {entry['path']}"
                )
        expected_pom = (
            expected_dir / f"{coordinate['artifact']}-{coordinate['version']}.pom"
        )
        if expected_pom.is_symlink() or not expected_pom.is_file():
            violations.append(f"{coordinate['artifact']}: missing {expected_pom.name}")

    for path in sorted(payload.rglob("*")):
        if path.is_symlink() or not path.is_file():
            continue
        rel = path.relative_to(payload).as_posix()
        if rel in listed_paths:
            continue
        base_rel = (
            path.with_suffix("").relative_to(payload).as_posix()
            if path.suffix in {".md5", ".sha1", ".sha256", ".sha512"}
            else rel
        )
        if base_rel not in allowed_metadata_bases:
            violations.append(f"unlisted Maven payload file: {rel}")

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
    if not manifest.is_file():
        raise PackageError(f"no Package.swift in {directory}")
    text = manifest.read_text(encoding="utf-8")
    name_match = SWIFTPM_PACKAGE_NAME.search(text)
    if not name_match:
        raise PackageError(f"{manifest}: Package(name: ...) not found")
    return SwiftPackage(
        name=name_match.group(1),
        directory=directory,
        binary_targets=tuple(SWIFTPM_BINARY_PATH.findall(text)),
    )


def framework_slices(framework: Path) -> list[Slice]:
    """Every slice directory that contains a static library; an empty list means a broken XCFramework."""
    slices: list[Slice] = []
    for child in sorted(framework.iterdir()):
        if not child.is_dir():
            continue
        libraries = sorted(child.glob("*.a"))
        if libraries:
            slices.append(Slice(identifier=child.name, library=libraries[0]))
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
    if raw_source.is_symlink():
        raise PackageError(f"{name}: refusing symlinked SwiftPM root: {raw_source}")
    source = raw_source.resolve()
    if not source.is_dir():
        raise PackageError(
            f"staged Apple package missing: {source} (run the Apple staging recipe first)"
        )
    pkg = read_swift_package(source)
    resolved_version = version or _default_version()

    for target_name, rel_path in pkg.binary_targets:
        if not (pkg.directory / rel_path).is_dir():
            raise PackageError(
                f"{pkg.name}: binaryTarget {target_name!r} ({rel_path}) is not next to Package.swift"
            )

    destination = Path(dist) / name / resolved_version
    if destination.exists():
        shutil.rmtree(destination)
    _prune_other_versions(destination, resolved_version)
    payload = destination / SWIFTPM_PAYLOAD
    payload.mkdir(parents=True)

    target = payload / pkg.name
    shutil.copytree(
        pkg.directory,
        target,
        symlinks=True,
        ignore=shutil.ignore_patterns(
            *SWIFTPM_CACHE_DIRECTORIES,
            *SWIFTPM_STAGING_METADATA_PATTERNS,
            *OS_METADATA_NAMES,
        ),
        copy_function=copy_file_cow,
    )
    violations = check_tree(payload)
    if violations:
        shutil.rmtree(destination)
        raise PackageError("; ".join(violations))

    frameworks = []
    for target_name, rel_path in pkg.binary_targets:
        framework_dir = target / rel_path
        slices = framework_slices(framework_dir)
        if not slices:
            shutil.rmtree(destination)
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

    payload_files = sorted(path for path in payload.rglob("*") if path.is_file())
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
    manifest_path = destination / "manifest.json"
    manifest_path.write_text(
        json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    return Packed(
        name=name,
        version=resolved_version,
        kind="swiftpm",
        tarball=None,
        manifest=manifest_path,
    )


def verify_swiftpm(directory: Path, manifest: dict) -> dict:
    """Re-check a local SwiftPM package against its manifest."""
    payload = _safe_child(directory, manifest.get("payload"), "payload")
    if not payload.is_dir():
        raise PackageError(f"manifest names a missing payload: {payload}")

    violations: list[str] = []
    entry = manifest["package"]
    pkg_manifest = _safe_child(payload, entry.get("manifest"), "Package.swift")
    if not pkg_manifest.is_file():
        violations.append(f"{entry['name']}: missing {entry['manifest']}")
    elif sha256(pkg_manifest) != entry["manifest_sha256"]:
        violations.append(f"{entry['name']}: Package.swift changed since it was packed")

    for framework in entry["binary_targets"]:
        path = _safe_child(payload, framework.get("path"), "binary target")
        if not path.is_dir():
            violations.append(f"{entry['name']}: missing {framework['path']}")
            continue
        present = {one.identifier for one in framework_slices(path)}
        declared_slices = {one["identifier"] for one in framework["slices"]}
        if present != declared_slices:
            violations.append(
                f"{entry['name']}: {framework['path']} slices {sorted(present)} != "
                f"{sorted(declared_slices)}"
            )
        for one in framework["slices"]:
            library = _safe_child(payload, one.get("library"), "slice library")
            if not library.is_file() or sha256(library) != one["sha256"]:
                violations.append(
                    f"{entry['name']}: {one['library']} missing or changed"
                )

    declared_files = entry.get("files")
    if not isinstance(declared_files, dict):
        violations.append(f"{entry['name']}: manifest missing files map")
    else:
        actual_files: dict[str, Path] = {}
        for path in sorted(payload.rglob("*")):
            if path.is_symlink() or not path.is_file():
                continue
            actual_files[path.relative_to(payload).as_posix()] = path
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


# --------------------------------------------------------------------------------------------------
# release (GitHub Release assets)
# --------------------------------------------------------------------------------------------------


def _deterministic_tarball(source: Path, destination: Path) -> None:
    """A byte-stable tar.gz of `source`'s contents.

    Fixed mtime/uid/gid/mode, sorted entries, and **no gzip filename**: `GzipFile` otherwise embeds
    the destination file name in its header, so two archives of the same content under different
    asset names would hash differently (integrity must describe content, not the file name).
    """
    import gzip
    import tarfile

    destination.parent.mkdir(parents=True, exist_ok=True)
    with (
        destination.open("wb") as raw,
        gzip.GzipFile(
            fileobj=raw, mode="wb", mtime=0, compresslevel=6, filename=""
        ) as compressed,
        tarfile.open(fileobj=compressed, mode="w") as archive,
    ):
        for path in sorted(source.rglob("*")):
            if path.is_symlink():
                raise PackageError(
                    f"refusing to archive symlink: {path.relative_to(source).as_posix()}"
                )
            info = archive.gettarinfo(
                str(path),
                arcname=f"{source.name}/{path.relative_to(source).as_posix()}",
            )
            info.mtime = 0
            info.uid = info.gid = 0
            info.uname = info.gname = ""
            info.mode = 0o755 if path.is_dir() else 0o644
            if path.is_file():
                with path.open("rb") as handle:
                    archive.addfile(info, handle)
            else:
                archive.addfile(info)


def _deterministic_zip(source: Path, destination: Path) -> None:
    """A byte-stable .zip rooted at `source.name/` for SwiftPM `.binaryTarget(url:, checksum:)`."""
    destination.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(
        destination, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6
    ) as archive:
        for path in sorted(source.rglob("*")):
            if path.is_symlink():
                raise PackageError(
                    f"refusing to archive symlink: {path.relative_to(source).as_posix()}"
                )
            if not path.is_file():
                continue
            arcname = f"{source.name}/{path.relative_to(source).as_posix()}"
            info = zipfile.ZipInfo(arcname, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            archive.writestr(info, path.read_bytes())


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
        return ", ".join(
            f"{coordinate['group']}:{coordinate['artifact']}"
            for coordinate in manifest["coordinates"]
        )
    if kind == "xcframework":
        return f"{manifest['framework']} (SwiftPM binaryTarget)"
    # Rewriting Package.swift can change both the compressed size and the directory entries.
    with tarfile.open(asset) as archive:
        entries = len(archive.getmembers())
    suffix = " (Flutter FFI plugin)" if kind == "pub" else ""
    return f"{asset.stat().st_size} B, {entries} entries{suffix}"


def _single_version(directories: list[Path]) -> str:
    """The one version a release may hold."""
    versions = {
        json.loads((directory / "manifest.json").read_text("utf-8"))["version"]
        for directory in directories
    }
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
            entry["extract_to"] = manifest["payload"]
            entry["coordinates"] = [
                f"{coordinate['group']}:{coordinate['artifact']}:"
                f"{coordinate.get('version', version)}"
                for coordinate in manifest["coordinates"]
            ]
        elif kind == "xcframework":
            entry["framework"] = manifest["framework"]
            entry["binary_target"] = manifest["binary_target"]
        entries.append(entry)
    return {"assets": entries, "schema": 1, "version": version}


def _release_url(version: str, asset: str) -> str:
    return f"https://github.com/VIDLG/blengine/releases/download/v{version}/{asset}"


def _verify_apple_zip(path: Path) -> None:
    """Check SwiftPM's slice inventory against the static libraries in the final ZIP."""
    root = f"{APPLE_TARGET}.xcframework"
    expected = {
        (spec.platform, spec.variant): sorted(spec.targets) for spec in SLICES.values()
    }
    identifiers: set[str] = set()
    try:
        with zipfile.ZipFile(path) as archive:
            info = plistlib.loads(archive.read(f"{root}/Info.plist"))
            libraries = info["AvailableLibraries"]
            if not isinstance(libraries, list):
                raise PackageError(f"{path.name}: invalid XCFramework slice list")
            for library in libraries:
                identifier = library["LibraryIdentifier"]
                platform = library["SupportedPlatform"]
                variant = library.get("SupportedPlatformVariant")
                if (
                    not identifier.startswith(f"{platform}-")
                    or Path(identifier).name != identifier
                    or identifier in identifiers
                    or expected.pop((platform, variant), None)
                    != sorted(library["SupportedArchitectures"])
                ):
                    raise PackageError(
                        f"{path.name}: invalid XCFramework slice {identifier}"
                    )
                identifiers.add(identifier)
                filename = library["LibraryPath"]
                if not filename.endswith(".a") or Path(filename).name != filename:
                    raise PackageError(f"{path.name}: invalid library for {identifier}")
                member = f"{root}/{identifier}/{filename}"
                with archive.open(member) as payload:
                    if not payload.read(1):
                        raise PackageError(f"{path.name}: empty library {member}")
            if expected:
                raise PackageError(
                    f"{path.name}: missing XCFramework slices {list(expected)}"
                )
    except (
        zipfile.BadZipFile,
        plistlib.InvalidFileException,
        ExpatError,
        KeyError,
        TypeError,
        ValueError,
        AttributeError,
    ) as error:
        raise PackageError(f"{path.name}: invalid XCFramework ZIP: {error}") from error


def _verify_mobile_archive(
    asset: Path, package: str, members: tuple[Path, ...], url: str, checksum: str
) -> None:
    expected = (url, checksum)
    try:
        with tarfile.open(asset) as archive:
            if package == "flutter_bleng":
                for info in archive:
                    if PUB_EXCLUDED_DIRS.intersection(Path(info.name).parts):
                        raise PackageError(
                            f"{asset.name}: local staging path: {info.name}"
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
    except (KeyError, UnicodeError, tarfile.TarError) as error:
        raise PackageError(
            f"{asset.name}: cannot read mobile package: {error}"
        ) from error


def _verify_mobile_assets(release: Path, assets: dict[str, dict], version: str) -> None:
    """Use the artifact version even when rebuilding in a randomly named scratch directory."""
    name = release_assets.APPLE.filename(version)
    native = assets.get(name, {})
    if name in assets:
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
        with tarfile.open(source) as archive:
            archive.extractall(root, filter="data")
        for member in members:
            manifest = root / member
            if not manifest.is_file() or manifest.is_symlink():
                raise PackageError(f"{source.name}: missing SwiftPM manifest {member}")
            rendered = render_release_swiftpm_manifest(
                manifest.read_text("utf-8"),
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
            else json.loads((directory / "manifest.json").read_text("utf-8"))
        )
        kind = manifest.get("kind", "npm")
        name = manifest["name"]
        public_kind = "xcframework" if kind == "swiftpm" else kind
        asset = release / _public_archive(name, public_kind, version)
        if any(filename == asset.name for filename, _, _ in assets):
            raise PackageError(f"duplicate release archive: {asset.name}")
        if kind in ("npm", "pub"):
            source = _safe_child(directory, manifest.get("tarball"), "tarball")
            if name in MOBILE_SWIFT_MANIFESTS:
                mobile.append((source, asset, MOBILE_SWIFT_MANIFESTS[name]))
            else:
                shutil.copy2(source, asset)
        elif kind == "maven":
            payload = _safe_child(directory, manifest.get("payload"), "payload")
            if complete:
                _audit_android_payload(payload, version=version)
            _deterministic_tarball(payload, asset)
        elif kind == "swiftpm":
            targets = manifest["package"]["binary_targets"]
            if len(targets) != 1 or targets[0]["name"] != APPLE_TARGET:
                raise PackageError(f"expected one {APPLE_TARGET} SwiftPM binary target")
            payload_dir = _safe_child(directory, manifest.get("payload"), "payload")
            framework = _safe_child(
                payload_dir, targets[0].get("path"), "binary target"
            )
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
    notes = (
        find_release_notes(version, root=changelog_root)
        if changelog_root is not None
        else None
    )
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
    pattern = re.compile(
        rf'(\.binaryTarget\(\s*\n(\s*)name:\s*"{re.escape(binary_target)}",\s*\n\2)path:\s*"[^"]+"(\s*\n\s*\))'
    )
    replacement = rf'\1url: "{url}",\n\2checksum: "{checksum}"\3'
    rendered, count = pattern.subn(replacement, manifest_text)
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
    dist = Path(dist)
    root = dist / RELEASE_DIRECTORY
    releases = (
        [path for path in sorted(root.iterdir()) if path.is_dir()]
        if root.is_dir()
        else []
    )
    if len(releases) != 1:
        raise PackageError(
            f"expected one release directory under {root}; run `just package::release` first"
        )
    index = json.loads((releases[0] / RELEASE_INDEX).read_text(encoding="utf-8"))
    xcframeworks = [
        entry for entry in index.get("assets", []) if entry.get("kind") == "xcframework"
    ]
    if len(xcframeworks) != 1:
        raise PackageError(
            f"expected one xcframework release asset in {releases[0] / RELEASE_INDEX}, "
            f"found {len(xcframeworks)}"
        )
    entry = xcframeworks[0]
    url = f"{base_url.rstrip('/')}/{entry['asset']}"
    return render_release_swiftpm_manifest(
        Path(manifest).read_text(encoding="utf-8"),
        binary_target=entry["binary_target"],
        url=url,
        checksum=entry["sha256"],
    )


def build_release(dist: Path = DEFAULT_DIST, *, complete: bool = False) -> Path:
    """Export public archives atomically. The complete publication requires all five inputs."""
    dist = Path(dist)
    directories = dist_packages(dist)
    if not directories:
        raise PackageError(f"nothing packed under {dist} (run `just package all`)")
    version = _single_version(directories)

    release = dist / RELEASE_DIRECTORY / version
    # An export is a snapshot of one version: a leftover `release/0.0.0` after a version bump is
    # never a second answer, and leaving it behind would make `verify` refuse two directories.
    with tempfile.TemporaryDirectory(dir=dist) as scratch:
        candidate = _write_release(
            directories, Path(scratch) / version, version, complete=complete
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
    return release


def stale_release(dist: Path = DEFAULT_DIST) -> tuple[str, list[str]]:
    """Whether `dist/release/<version>/` still matches what the packages would produce.

    `absent` means nothing was exported yet — there is no wrong file set to fix, so it is not
    "stale". An export of an *older* version than the packages is leftover state and is reported
    `stale` (`stale-export:<version>`). `fresh`/`stale` otherwise compare every exported file
    (assets, `release.json`, `SHA256SUMS`, `RELEASE.md`) against a rebuild into a scratch directory.
    """
    dist = Path(dist)
    directories = dist_packages(dist)
    if not directories:
        return "absent", []
    try:
        version = _single_version(directories)
    except PackageError as error:
        return "stale", [f"cannot-export:{error}"]

    root = dist / RELEASE_DIRECTORY
    exports = (
        [path.name for path in sorted(root.iterdir()) if path.is_dir()]
        if root.is_dir()
        else []
    )
    # An older export after a version bump is leftover state: it is not this release's answer and
    # `verify` would refuse the two directories, so name it here instead of reporting `absent`.
    leftovers = [name for name in exports if name != version]
    if leftovers:
        return "stale", [f"stale-export:{name}" for name in leftovers]
    release = root / version
    if not release.is_dir():
        return "absent", []

    with tempfile.TemporaryDirectory() as scratch:
        try:
            rebuilt = _write_release(directories, Path(scratch), version)
        except PackageError as error:
            return "stale", [f"cannot-export:{error}"]
        changes = _fingerprint_changes(
            _payload_fingerprint(release), _payload_fingerprint(rebuilt)
        )
    return ("fresh", []) if not changes else ("stale", changes)


def verify_release(dist: Path = DEFAULT_DIST, *, complete: bool = False) -> dict:
    """Re-check the release export: its index, its checksums, and every asset's bytes.

    Integrity only — it never re-packs (that is `verify_package` + `stale`). A release that lists
    an asset it does not carry, carries an asset its index does not list, or disagrees with
    `SHA256SUMS` is refused, and an export whose version is not the packed version is an orphan.
    """
    dist = Path(dist)
    root = dist / RELEASE_DIRECTORY
    releases = (
        [path for path in sorted(root.iterdir()) if path.is_dir()]
        if root.is_dir()
        else []
    )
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
    if not index_path.is_file():
        raise PackageError(f"release is missing {RELEASE_INDEX}: {release}")
    index = json.loads(index_path.read_text(encoding="utf-8"))
    if index.get("schema") != 1:
        raise PackageError(f"release index schema {index.get('schema')!r} is not 1")
    if index.get("version") != version:
        raise PackageError("release index names another version")

    expected: dict[str, dict] = {}
    for entry in index.get("assets", []):
        asset = entry.get("asset")
        if (
            not isinstance(asset, str)
            or Path(asset).name != asset
            or asset == RELEASE_INDEX
            or asset in expected
        ):
            raise PackageError(f"release index has a malformed asset: {asset!r}")
        if (
            entry.get("version") != version
            or not isinstance(entry.get("package"), str)
            or asset != _public_archive(entry["package"], entry.get("kind"), version)
        ):
            raise PackageError(f"unexpected release index entry: {asset}")
        path = release / asset
        if path.is_symlink() or not path.is_file():
            raise PackageError(f"release index names a missing asset: {asset}")
        if path.stat().st_size != entry.get("bytes"):
            raise PackageError(f"asset size does not match the index: {asset}")
        if sha256(path) != entry.get("sha256"):
            raise PackageError(f"asset sha256 does not match the index: {asset}")
        expected[asset] = entry
    if not expected:
        raise PackageError("release index lists no assets")
    _check_inventory(set(expected), version, complete=complete)
    extra = (
        {path.name for path in release.iterdir()}
        - set(expected)
        - {RELEASE_INDEX, "SHA256SUMS", "RELEASE.md"}
    )
    if extra:
        raise PackageError(f"unlisted release files: {sorted(extra)}")
    _verify_mobile_assets(release, expected, version)
    if not (release / "RELEASE.md").is_file():
        raise PackageError(f"release is missing RELEASE.md: {release}")

    sums_path = release / "SHA256SUMS"
    if not sums_path.is_file():
        raise PackageError(f"release is missing SHA256SUMS: {release}")
    listed: dict[str, str] = {}
    for line in sums_path.read_text(encoding="utf-8").splitlines():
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
    manifest_path = directory / "manifest.json"
    if not manifest_path.is_file():
        raise PackageError(f"no manifest.json in {directory}")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    kind = manifest.get("kind", "npm")
    if kind == "npm":
        return verify_npm(directory, manifest)
    if kind == "pub":
        return verify_pub(directory, manifest)
    if kind == "maven":
        return verify_maven(directory, manifest)
    if kind == "swiftpm":
        return verify_swiftpm(directory, manifest)
    raise PackageError(f"unknown manifest kind {kind!r} in {manifest_path}")


def dist_packages(dist: Path) -> list[Path]:
    """Every `<name>/<version>/` directory that carries a manifest.

    The depth is part of the definition: a package is `<dist>/<name>/<version>/` (an unscoped name)
    or `<dist>/@scope/<name>/<version>/` (an npm scope). A `manifest.json` that happens to sit
    *inside* a payload (a pod source tree can carry one) is not a package, and neither is the
    `release/` export.
    """
    root = Path(dist)
    if not root.is_dir():
        return []
    found: list[Path] = []
    for path in root.rglob("manifest.json"):
        directory = path.parent
        parts = directory.relative_to(root).parts
        if parts and parts[0] == RELEASE_DIRECTORY:
            continue
        # A checkout upgraded from 0.3.0 can still have this retired package in its cache.
        if parts[:2] == ("@blengine", "bleng-core"):
            continue
        if len(parts) == 2 or (len(parts) == 3 and parts[0].startswith("@")):
            found.append(directory)
    return sorted(found)


# --------------------------------------------------------------------------------------------------
# staleness
# --------------------------------------------------------------------------------------------------

# One report line stays readable; the count of what was not shown is printed after these.
_STALE_REASON_LIMIT = 8


def _input_path(recorded: str) -> Path:
    """A path as the manifest recorded it: checkout-relative, or absolute from another root."""
    path = Path(recorded)
    return path if path.is_absolute() else PROJECT_ROOT / path


def _payload_fingerprint(directory: Path) -> dict[str, tuple[int, str]]:
    """Every payload file of one package, keyed by its path inside the package."""
    fingerprint: dict[str, tuple[int, str]] = {}
    for path in sorted(directory.rglob("*")):
        if not path.is_file():
            continue
        relative = path.relative_to(directory).as_posix()
        if relative == "manifest.json":
            continue
        fingerprint[relative] = (path.stat().st_size, sha256(path))
    return fingerprint


def _npm_payload(directory: Path) -> dict[str, tuple[int, str]]:
    """An npm package's **content**: each tarball entry, not the tarball's bytes.

    Two machines can build a byte-different `.tgz` from identical sources (compression, tar headers),
    so staleness compares what is inside: a changed file is a changed package, a different container
    header is not. Delivery rules are still verified on the container by `verify_npm`.
    """
    manifest = json.loads((directory / "manifest.json").read_text(encoding="utf-8"))
    payload: dict[str, tuple[int, str]] = {}
    with tarfile.open(directory / manifest["tarball"]) as archive:
        for member in archive.getmembers():
            if not member.isfile():
                continue
            extracted = archive.extractfile(member)
            assert extracted is not None
            payload[member.name] = (
                member.size,
                hashlib.sha256(extracted.read()).hexdigest(),
            )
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
    manifest_path = directory / "manifest.json"
    if not manifest_path.is_file():
        raise PackageError(f"no manifest.json in {directory}")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    kind = manifest.get("kind", "npm")
    if kind in ("npm", "pub"):
        sources = [_input_path(manifest["source"])]
    elif kind == "maven":
        sources = [_input_path(recorded) for recorded in manifest["sources"]]
    elif kind == "swiftpm":
        sources = [_input_path(manifest["source"])]
    else:
        raise PackageError(f"unknown manifest kind {kind!r} in {manifest_path}")

    missing = [str(source) for source in sources if not source.is_dir()]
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
    directories = dist_packages(dist)
    counts = {"fresh": 0, "stale": 0, "unverifiable": 0}
    for directory in directories:
        manifest = json.loads((directory / "manifest.json").read_text(encoding="utf-8"))
        try:
            verdict, reasons = stale_package(directory)
        except PackageError as error:
            verdict, reasons = "stale", [str(error)]
        counts[verdict] += 1
        detail = _stale_detail(reasons)
        print(
            f"dist_package={verdict} name={manifest['name']} "
            f"version={manifest['version']} dir={directory}{detail}"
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
        manifest = json.loads((directory / "manifest.json").read_text(encoding="utf-8"))
        kind = manifest.get("kind", "npm")
        if kind == "maven":
            detail = ", ".join(
                f"{coordinate['group']}:{coordinate['artifact']}"
                for coordinate in manifest["coordinates"]
            )
        elif kind == "swiftpm":
            detail = manifest["package"]["name"]
        else:
            detail = manifest.get("tarball", "")
        print(
            f"{kind:8} {manifest['name']}@{manifest['version']}  {detail}  "
            f"{manifest.get('bytes', 0)} bytes"
        )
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

    verify = subcommands.add_parser("verify", help="re-check every package under dist/")
    verify.add_argument("dist", type=Path, nargs="?", default=DEFAULT_DIST)
    verify.add_argument(
        "--complete", action="store_true", help="require all five public archives"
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
                    if audit_version is None and repo.is_dir():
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
        return _print_listing(arguments.dist)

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
            arguments.out.parent.mkdir(parents=True, exist_ok=True)
            arguments.out.write_text(rendered, encoding="utf-8", newline="\n")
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
    directories = dist_packages(dist)
    has_release = (dist / RELEASE_DIRECTORY).is_dir()
    if not directories and not has_release:
        if arguments.allow_empty and not arguments.complete:
            print(f"dist_packages=0 (nothing packed under {dist}; gate passes)")
            return 0
        print(
            f"dist_packages=0 (nothing to verify under {dist})",
            file=sys.stderr,
        )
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
    detail = f" release_assets={release['assets']}" if release["releases"] else ""
    print(f"dist_packages={len(directories)} verified={len(directories)}{detail}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
