"""Bounded, atomic JSON document I/O with zero dependencies on `tests/` or surface tools."""

from __future__ import annotations

import json
import os
import stat
import uuid
from pathlib import Path
from typing import Any

MAX_DOCUMENT_BYTES = 1024 * 1024


def _read_regular_bytes(path: Path, *, limit: int = MAX_DOCUMENT_BYTES) -> bytes:
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(str(path), flags)
    try:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode):
            raise ValueError(f"{path} is not a regular file")
        if info.st_size > limit:
            raise ValueError(f"{path} exceeds {limit} bytes")
        data = os.read(fd, limit + 1)
    finally:
        os.close(fd)
    if len(data) > limit:
        raise ValueError(f"{path} exceeds {limit} bytes")
    return data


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
