"""Explicit DK A identity proof for managed sessions, not an Apple RF reference."""

from __future__ import annotations

import hashlib
import os
import re
import stat
import uuid
from pathlib import Path

from tools.io import evidence_io
from tools.io.evidence_io import EvidenceError, require
from tools.rf.candidate_replay import _hex, _match

RUST_IDLE = "rust-idle-v1"
_LIMIT = 4096
_FIELDS = {
    "scope",
    "session_id",
    "resource_identity",
    "boot",
    "inspection",
    "opening_binding_sha256",
}


def add_option(parser):
    parser.add_argument(
        "--binding-kind",
        choices=(RUST_IDLE,),
        help="use a private Rust idle proof instead of the default Python Apple reference",
    )


def options(args):
    # Absence is the original Python API, including callers without binding_kind.
    kind = getattr(args, "binding_kind", None)
    require(kind in (None, RUST_IDLE), "unknown binding kind")
    return {} if kind is None else {"binding_kind": kind}


def tags(args):
    if not options(args):
        return {}
    return {
        "binding_kind": RUST_IDLE,
        "binding_sha256": _hex(args.binding[1], "binding"),
    }


def result(args):
    fields = tags(args)
    return fields | {"apple_rf_reference_verified": False} if fields else {}


def _private(path, pin):
    with evidence_io.open_stream(path, _LIMIT) as stream:
        info = os.fstat(stream.fileno())
        require(
            info.st_uid == os.getuid() and stat.S_IMODE(info.st_mode) in (0o400, 0o600),
            "private binding required",
        )
        raw = stream.read(_LIMIT + 1)
        require(
            0 < len(raw) == info.st_size <= _LIMIT
            and evidence_io.identity(info)
            == evidence_io.identity(os.fstat(stream.fileno()))
            == evidence_io.identity(path.lstat())
            and hashlib.sha256(raw).hexdigest() == _hex(pin, "binding"),
            "changed binding",
        )
    # Preserve JSON -0 as a non-integer so it cannot stand in for a u32 counter.
    return evidence_io.recovery_json(raw.decode("utf-8"))


def idle(inputs, reference):
    from tools.rf import native_compare

    try:
        path, pin = reference
        proof = _private(Path(path), pin)
        session = proof["session_id"]
        require(
            inputs["slot"] == "a"
            and set(proof) == _FIELDS
            and proof["scope"] == "nrfix-native-idle-binding-v1"
            and type(session) is str
            and str(uuid.UUID(session, version=4)) == session
            and session not in (inputs.get("session_id"), inputs.get("run_id"))
            and re.fullmatch(r"jlink:[1-9][0-9]*", proof["resource_identity"]),
            "foreign idle binding",
        )
        _hex(proof["boot"], "boot", 32)
        binding = _hex(proof["opening_binding_sha256"], "opening binding")
        inspection = proof["inspection"]
        snapshot = _hex(inspection["snapshot_sha256"], "snapshot")
        generation = native_compare.opening(
            inspection, inputs | {"opening_snapshot_sha256": snapshot}
        )
        native_compare.check_binding(
            proof, {"generation": generation, "binding_sha256": binding}
        )
        return proof
    except (OSError, ValueError, TypeError, KeyError, RecursionError):
        raise EvidenceError("invalid private Rust idle binding") from None


def check_opening(inspection, before):
    require(
        all(
            inspection[k] <= before[k]
            for k in ("generation", "disconnects", "records", "evictions")
        ),
        "idle proof follows the managed opening",
    )
    if inspection["generation"] == before["generation"]:
        _match(inspection, before)
    else:
        require(
            inspection["snapshot_sha256"] != before["snapshot_sha256"],
            "reused idle snapshot",
        )
