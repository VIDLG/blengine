"""Pure digest, JSON document, and exact-match helpers shared by native RF runners."""

from __future__ import annotations

import hashlib
import re
from pathlib import Path
from typing import Any

from tools.fixture_runtime import ROOT
from tools.io.evidence_io import read_small, require, strict_json

PROFILES_DIR = ROOT / "tests/peripherals/nrf52840/firmware/profiles"


def hex_digest(value: object, field: str, length: int = 64) -> str:
    if (
        not isinstance(value, str)
        or len(value) != length
        or not re.fullmatch("[0-9a-f]+", value)
        or value == "0" * length
    ):
        raise ValueError(f"invalid {field}")
    return value


def strict_document(raw: bytes, name: str) -> dict[str, Any]:
    try:
        return strict_json(raw)
    except ValueError:
        raise ValueError(f"invalid {name} JSON") from None


def exact_match(actual: Any, expected: Any, path: str = "$") -> None:
    """Compare exact JSON types and values. Only expected keys may enter diagnostics."""
    mismatch = f"offline replay result mismatch at {path}"
    require(type(actual) is type(expected), mismatch)
    if isinstance(expected, dict):
        for key, item in expected.items():
            field = f"{path}.{key}"
            require(key in actual, f"missing offline replay field {field}")
            exact_match(actual[key], item, field)
        require(len(actual) == len(expected), mismatch)
    elif isinstance(expected, list):
        require(len(actual) == len(expected), mismatch)
        for index, item in enumerate(expected):
            exact_match(actual[index], item, f"{path}[{index}]")
    else:
        require(actual == expected, mismatch)


def checked_bytes(path: Path, pin: str, *, limit: int | None = None) -> bytes:
    raw = read_small(path) if limit is None else read_small(path, limit)
    require(hashlib.sha256(raw).hexdigest() == pin, f"changed {path.name}")
    return raw
