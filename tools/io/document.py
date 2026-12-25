"""Bounded, atomic JSON document I/O with zero dependencies on `tests/` or surface tools."""

from __future__ import annotations

import json
import os
import stat
import uuid
from pathlib import Path
from typing import Any

MAX_DOCUMENT_BYTES = 1024 * 1024


def _reject_symlink_ancestors(path: Path) -> None:
    """Reject symlinks at the target itself or any parent component below an existing root."""
    abs_path = path.absolute()
    if abs_path.is_symlink():
        raise ValueError(f"{path} must not be a symlink")
    # Walk absolute path without resolving symlinks so relative paths inside a symlinked CWD
    # also fail closed, while allowing standard macOS mount symlinks (`/var`, `/tmp`, `/etc`).
    cur = abs_path.parent
    checked: set[Path] = set()
    while cur not in checked and cur != cur.parent:
        checked.add(cur)
        if cur.is_symlink() and cur not in {Path("/var"), Path("/tmp"), Path("/etc")}:
            raise ValueError(f"{path} traverses symlink ancestor {cur}")
        cur = cur.parent


def _stat_snapshot(info: os.stat_result) -> tuple[int, ...]:
    return (
        info.st_dev,
        info.st_ino,
        info.st_mode,
        info.st_size,
        info.st_mtime_ns,
        info.st_ctime_ns,
        info.st_nlink,
    )


def _read_regular_bytes(path: Path, *, limit: int = MAX_DOCUMENT_BYTES) -> bytes:
    _reject_symlink_ancestors(path)
    before = path.lstat()
    if not stat.S_ISREG(before.st_mode):
        raise ValueError(f"{path} is not a regular file")
    if before.st_size > limit:
        raise ValueError(f"{path} exceeds {limit} bytes")
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    fd = os.open(str(path), flags)
    try:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode):
            raise ValueError(f"{path} is not a regular file")
        if info.st_size > limit:
            raise ValueError(f"{path} exceeds {limit} bytes")
        chunks: list[bytes] = []
        total = 0
        while True:
            chunk = os.read(fd, min(65536, limit - total + 1))
            if not chunk:
                break
            total += len(chunk)
            if total > limit:
                raise ValueError(f"{path} exceeds {limit} bytes")
            chunks.append(chunk)
        after = os.fstat(fd)
    finally:
        os.close(fd)
    final = path.lstat()
    snapshots = {
        _stat_snapshot(before),
        _stat_snapshot(info),
        _stat_snapshot(after),
        _stat_snapshot(final),
    }
    if len(snapshots) != 1 or total != info.st_size:
        raise ValueError(f"{path} changed identity or size during read")
    return b"".join(chunks)


def read_document(path: Path, *, limit: int = MAX_DOCUMENT_BYTES) -> dict[str, Any]:
    """Read a bounded regular JSON object file without following symlinks."""
    raw = _read_regular_bytes(path, limit=limit)
    parsed = json.loads(raw.decode("utf-8"))
    if type(parsed) is not dict:
        raise ValueError(f"{path} does not contain a JSON object")
    return parsed


def write_document(path: Path, value: dict[str, Any]) -> None:
    """Publish a complete JSON object atomically inside an owned directory."""
    temporary = path.with_name(f".{path.name}.{uuid.uuid4().hex}.tmp")
    try:
        with temporary.open("x", encoding="utf-8") as stream:
            json.dump(value, stream, sort_keys=True)
            stream.write("\n")
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)
