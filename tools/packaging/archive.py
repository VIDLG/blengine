"""Deterministic archive writers, path safety, and payload hygiene rules for `dist/`."""

from __future__ import annotations

import ctypes
import gzip
import os
import shutil
import sys
import tarfile
import zipfile
from pathlib import Path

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


class PackageError(RuntimeError):
    """The package could not be built or does not satisfy the delivery rules."""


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


def _safe_child(root: Path, rel: object, label: str) -> Path:
    """Resolve one manifest-named relative path strictly within `root`, refusing symlinks."""
    if not isinstance(rel, str) or not rel or "\x00" in rel:
        raise PackageError(f"invalid {label} path: {rel!r}")
    candidate_rel = Path(rel)
    if (
        candidate_rel.is_absolute()
        or not candidate_rel.parts
        or ".." in candidate_rel.parts
    ):
        raise PackageError(f"{label} escapes package directory: {rel!r}")
    try:
        cur = root
        for part in candidate_rel.parts:
            cur = cur / part
            if cur.is_symlink():
                raise PackageError(f"{label} must not be a symlink: {rel!r}")
        root_resolved = root.resolve()
        target = root / candidate_rel
        if not target.resolve().is_relative_to(root_resolved):
            raise PackageError(f"{label} escapes package directory: {rel!r}")
    except OSError as error:
        raise PackageError(f"invalid {label} path: {rel!r}") from error
    return target


def _walk_tree(root: Path) -> list[Path]:
    """Recursively list every entry under `root` in sorted path order without following symlinks.

    Unlike `Path.rglob("*")`, which silently swallows `OSError` (`PermissionError`) inside
    `glob._Globber`, this surfaces any unreadable directory immediately as `PackageError`.
    """
    results: list[Path] = []

    def _visit(directory: Path) -> None:
        try:
            children = sorted(directory.iterdir())
        except OSError as error:
            raise PackageError(f"cannot read directory {directory}: {error}") from error
        for child in children:
            results.append(child)
            try:
                is_sym = child.is_symlink()
                is_dir = False if is_sym else child.is_dir()
            except OSError as error:
                raise PackageError(f"cannot inspect {child}: {error}") from error
            if is_dir:
                _visit(child)

    _visit(root)
    return sorted(results)


def check_tree(root: Path) -> list[str]:
    """The delivery rules that can be judged from an unpacked payload alone."""
    violations: list[str] = []

    def _visit(directory: Path) -> None:
        try:
            children = sorted(directory.iterdir())
        except OSError as error:
            rel_dir = (
                directory.relative_to(root).as_posix() if directory != root else "."
            )
            violations.append(f"unreadable directory: {rel_dir} ({error})")
            return
        for path in children:
            relative = path.relative_to(root).as_posix()
            try:
                is_sym = path.is_symlink()
                is_dir = False if is_sym else path.is_dir()
                is_file = False if (is_sym or is_dir) else path.is_file()
            except OSError as error:
                violations.append(f"unreadable entry: {relative} ({error})")
                continue
            if is_sym:
                violations.append(f"symlink shipped: {relative}")
                continue
            if is_dir:
                if path.name in FORBIDDEN_DIRECTORIES:
                    violations.append(f"tool output shipped: {relative}/")
                elif path.name in OS_METADATA_NAMES:
                    violations.append(f"host filesystem metadata shipped: {relative}/")
                _visit(path)
                continue
            if not is_file:
                violations.append(f"special file shipped: {relative}")
                continue
            if path.name in OS_METADATA_NAMES:
                violations.append(f"host filesystem metadata shipped: {relative}")
                continue
            if (
                path.name.endswith(BUILD_FACING_SUFFIXES)
                or path.name in BUILD_FACING_NAMES
            ):
                try:
                    text = path.read_text(encoding="utf-8", errors="ignore")
                except OSError as error:
                    violations.append(
                        f"unreadable build-facing file: {relative} ({error})"
                    )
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

    _visit(root)
    return violations


def _deterministic_tarball(source: Path, destination: Path) -> None:
    """A byte-stable tar.gz of `source`'s contents.

    Fixed mtime/uid/gid/mode, sorted entries, and **no gzip filename**: `GzipFile` otherwise embeds
    the destination file name in its header, so two archives of the same content under different
    asset names would hash differently (integrity must describe content, not the file name).
    """
    entries = _walk_tree(source)
    try:
        destination.parent.mkdir(parents=True, exist_ok=True)
        with (
            destination.open("wb") as raw,
            gzip.GzipFile(
                fileobj=raw, mode="wb", mtime=0, compresslevel=6, filename=""
            ) as compressed,
            tarfile.open(fileobj=compressed, mode="w") as archive,
        ):
            for path in entries:
                if path.is_symlink():
                    raise PackageError(
                        f"refusing to archive symlink: {path.relative_to(source).as_posix()}"
                    )
                if not path.is_dir() and not path.is_file():
                    raise PackageError(
                        f"refusing to archive special file: {path.relative_to(source).as_posix()}"
                    )
                arcname = f"{source.name}/{path.relative_to(source).as_posix()}"
                info = tarfile.TarInfo(arcname)
                info.mtime = 0
                info.uid = info.gid = 0
                info.uname = info.gname = ""
                if path.is_dir():
                    info.type = tarfile.DIRTYPE
                    info.mode = 0o755
                    info.size = 0
                    archive.addfile(info)
                else:
                    stat_result = path.stat()
                    info.type = tarfile.REGTYPE
                    # Preserve executable scripts (+x) deterministically across hosts.
                    info.mode = 0o755 if (stat_result.st_mode & 0o111) else 0o644
                    info.size = stat_result.st_size
                    with path.open("rb") as handle:
                        archive.addfile(info, handle)
    except OSError as error:
        raise PackageError(
            f"cannot write deterministic tarball {destination}: {error}"
        ) from error


def _deterministic_zip(source: Path, destination: Path) -> None:
    """A byte-stable .zip rooted at `source.name/` for SwiftPM `.binaryTarget(url:, checksum:)`."""
    entries = _walk_tree(source)
    try:
        destination.parent.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(
            destination, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6
        ) as archive:
            for path in entries:
                if path.is_symlink():
                    raise PackageError(
                        f"refusing to archive symlink: {path.relative_to(source).as_posix()}"
                    )
                if path.is_dir():
                    continue
                if not path.is_file():
                    raise PackageError(
                        f"refusing to archive special file: {path.relative_to(source).as_posix()}"
                    )
                arcname = f"{source.name}/{path.relative_to(source).as_posix()}"
                info = zipfile.ZipInfo(arcname, date_time=(1980, 1, 1, 0, 0, 0))
                info.compress_type = zipfile.ZIP_DEFLATED
                mode = 0o755 if (path.stat().st_mode & 0o111) else 0o644
                info.external_attr = mode << 16
                with path.open("rb") as src, archive.open(info, "w") as dst:
                    shutil.copyfileobj(src, dst, length=1024 * 1024)
    except OSError as error:
        raise PackageError(
            f"cannot write deterministic zip {destination}: {error}"
        ) from error


__all__ = [
    "ABSOLUTE_PATH_MARKERS",
    "BUILD_FACING_NAMES",
    "BUILD_FACING_SUFFIXES",
    "CHECKOUT_RELATIVE_MARKERS",
    "FORBIDDEN_DIRECTORIES",
    "OS_METADATA_NAMES",
    "PackageError",
    "_deterministic_tarball",
    "_deterministic_zip",
    "_safe_child",
    "_walk_tree",
    "check_tree",
    "copy_file_cow",
]
