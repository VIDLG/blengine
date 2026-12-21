"""Replay one reviewed local archive offline. Grants no RF, installation or App approval."""

from __future__ import annotations

import argparse
import hashlib
import re
import struct
import subprocess
import sys
import tempfile
import time
import zipfile
from collections.abc import Sequence
from pathlib import Path
from typing import Any

from tools.fixture_runtime import ROOT, pinned_wheel
from tools.io.digest import sha256_file
from tools.io.evidence_io import (
    MAX_FILE_BYTES,
    canonical,
    read_bytes,
    read_small,
    require,
    strict_json,
)

_PROFILES = ROOT / "tests/peripherals/nrf52840/firmware/profiles"
_SLOTS = ("a", "b")
_PEER = "010102030405c0"
_GENERATION_OWNER_PROBES = ([1, 0, 127, 15, 31, 1], [1, 0, 127, 31, 31, 1])
# Terminal injected reject, retired, no callback, ATT 0x0e, TX complete, no debt.
_REJECT_TERMINAL = bytes.fromhex("04 02 03 07 00 0000 0e00 03 00 00 0000")
# Formats 1–4 embed the original reviewed SDK. It never enters the active RF environment.
_LEGACY_DIGEST = "cb12e9e18889ded56c8de058e6d886c210c91321734f7d938d7f9852b0d5a6b4"
# These two v5 manifests predate the Windows fixes in the current 0.2.0 wheel.
_HOST_09 = {
    "b4fa876e3be14c9fbd115c2d6f31bc84c1d99b68fe96cb874efbe8fcada1b85e",
    "3c237471ff9d47181716f8fa412f6b493ed70388f4263ed3cf536366a89bd4fc",
}
_PAYLOAD = {
    "host.py",
    "frozen.py",
    "check.py",
    "simulator",
    "profile.bin",
    "pyserial-3.5-py2.py3-none-any.whl",
}
_CHECKS = {
    "candidate": ["exercise", "interruptions"],
    "zephyr-v2": [
        "v2 limits",
        "write rejected",
        "candidate refused v2 GET_LIMITS",
        "advertising off",
    ],
}
# First schema carrying each additional run, in candidate check order.
_RUNS = (
    (2, "parity"),
    (3, "persistence"),
    (4, "service_changed"),
    (6, "notification_tx"),
    (7, "gatt_reset"),
)
_HANDLES = {
    "read_write",
    "updates",
    "indications",
    "read_only",
    "write_only",
    "updates_ccc",
    "indications_ccc",
    "description",
}


def _hex(value: object, field: str, length: int = 64) -> str:
    if (
        not isinstance(value, str)
        or len(value) != length
        or not re.fullmatch("[0-9a-f]+", value)
        or value == "0" * length
    ):
        raise ValueError(f"invalid {field}")
    return value


def _document(raw: bytes, name: str) -> dict[str, Any]:
    try:
        return strict_json(raw)
    except ValueError:
        # The decoder's duplicate-key error can contain arbitrary input text.
        raise ValueError(f"invalid {name} JSON") from None


def _match(actual: Any, expected: Any, path: str = "$") -> None:
    """Compare exact JSON types and values. Only expected keys may enter diagnostics."""
    mismatch = f"offline replay result mismatch at {path}"
    require(type(actual) is type(expected), mismatch)
    if isinstance(expected, dict):
        for key, item in expected.items():
            field = f"{path}.{key}"
            require(key in actual, f"missing offline replay field {field}")
            _match(actual[key], item, field)
        require(len(actual) == len(expected), mismatch)
    elif isinstance(expected, list):
        require(len(actual) == len(expected), mismatch)
        for index, item in enumerate(expected):
            _match(actual[index], item, f"{path}[{index}]")
    else:
        require(actual == expected, mismatch)


def _reviewed_sdk(schema: int, pin: str) -> tuple[str, str, str]:
    if schema <= 4:
        return "nrftest", "0.2.0", _LEGACY_DIGEST
    if schema == 5 and pin in _HOST_09:
        return (
            "nrfix",
            "0.2.0",
            "489810bdc8cd5ac76ebd3482559f5334ba96e4a899afa47059c60f6e3214b0c0",
        )
    _, version, reviewed = pinned_wheel()
    if schema >= 6:
        require(version == "0.2.0", f"schema {schema} requires nrfix 0.2.0")
    return "nrfix", version, reviewed


def _stage(source: Path, copied: Path, pin: str) -> tuple[dict[str, Any], str, str]:
    deadline = time.monotonic() + 60
    digest, _, raw = read_bytes(
        source / "manifest.json", limit=65536, deadline=deadline
    )
    require(digest == pin, "manifest differs from external pin")
    manifest = _document(raw, "manifest")
    fields = {"artifact_sha256", "image_sha256", "files"}
    # Historical 04 manifests predate the version field and only attest v1.
    schema = manifest.get("schema_version", 1)
    if "schema_version" in manifest:
        require(
            type(schema) is int and schema in (2, 3, 4, 5, 6, 7, 8),
            "invalid manifest.schema_version",
        )
        fields.add("schema_version")
    require(manifest.keys() == fields, "invalid manifest fields")
    _hex(manifest["artifact_sha256"], "manifest.artifact_sha256")
    _hex(manifest["image_sha256"], "manifest.image_sha256")
    sdk, version, reviewed = _reviewed_sdk(schema, pin)
    wheel = f"{sdk}-{version}-py3-none-any.whl"
    inputs = _PAYLOAD | {wheel}
    if schema >= 6:
        inputs.add("candidate_wire.py")
    if schema >= 8:
        inputs.add("dk_access.py")
    files = manifest["files"]
    require(
        isinstance(files, dict) and files.keys() == inputs,
        "invalid manifest inventory",
    )
    require(
        {p.name for p in source.iterdir()} == inputs | {"manifest.json"},
        "unexpected archive layout",
    )
    require(files[wheel] == reviewed, f"unreviewed {sdk} wheel")

    (copied / "manifest.json").write_bytes(raw)
    for name in inputs:
        target = copied / name
        with target.open("xb") as output:
            digest, size, _ = read_bytes(
                source / name, limit=MAX_FILE_BYTES, deadline=deadline, output=output
            )
        require(
            size > 0 and digest == files[name] == sha256_file(target),
            f"invalid frozen input {name}",
        )
    (copied / "simulator").chmod(0o700)
    return manifest, sdk, version


def _profile_values(
    copied: Path, slot: str, sdk: str, version: str
) -> tuple[dict[str, str], str, str]:
    # Read resources as data without importing an installed or archived SDK.
    profiles = {}
    with zipfile.ZipFile(copied / f"{sdk}-{version}-py3-none-any.whl") as wheel:
        for key in _SLOTS:
            name = f"multifunction-rf-v2-{key}.json"
            profiles[key] = read_small(_PROFILES / name)
            require(
                profiles[key] == wheel.read(f"{sdk}/_bundled/profiles/{name}"),
                f"profile {key} differs from reviewed wheel",
            )
    raw = profiles[slot]
    digest = hashlib.sha256(raw).digest()
    with (copied / "profile.bin").open("rb") as stream:
        require(stream.read(32) == digest, "profile slot mismatch")
    profile = _document(raw, "profile")
    by_role = {item["role"]: item for item in profile["services"][0]["characteristics"]}
    initial = {role: item["initial_value_hex"] for role, item in by_role.items()}
    initial["description"] = by_role["updates"]["descriptors"][0]["initial_value_hex"]
    return initial, profile["notification_value_hex"], digest.hex()


def _advertisement_hex(copied: Path) -> str:
    """Rebuild simulator command 6 from the two length-prefixed profile fields."""
    response = bytearray(b"\x01")
    with (copied / "profile.bin").open("rb") as stream:
        stream.seek(36)
        for field in ("adv", "scan"):
            length = stream.read(1)
            require(len(length) == 1, f"missing profile.bin {field} length")
            data = stream.read(length[0])
            require(len(data) == length[0], f"truncated profile.bin {field}")
            response.extend(length + data)
    return response.hex()


def _candidate(value: object, initial: dict[str, str]) -> dict[str, Any]:
    """Reconstruct the four fixed exercise vectors and their terminal receipts."""
    if not isinstance(value, dict):
        raise TypeError("candidate evidence required")
    boot = _hex(value.get("boot"), "evidence.boot", 32)
    owner = _hex(value.get("owner"), "evidence.owner", 32)
    nonces = bytes.fromhex(boot + owner)
    handles = value.get("handles")
    if not isinstance(handles, dict) or handles.keys() != _HANDLES:
        raise ValueError("invalid evidence.handles roles")
    require(
        all(type(h) is int and 0 < h <= 65535 for h in handles.values())
        and len(set(handles.values())) == len(_HANDLES),
        "expected distinct nonzero u16 values in evidence.handles",
    )
    plan = (
        (1, "write", "read_write", initial["read-write"], "616263"),
        (2, "ccc", "updates_ccc", "0000", "0100"),
        (2, "ccc", "updates_ccc", "0100", "0000"),
        (3, "read", "read_only", initial["read-only"], ""),
    )
    expected = []
    for sequence, (op, operation, role, before, request) in enumerate(plan, 1):
        # All three epochs are 1. STATUS echoes the full ARM (1000/2000 ms)
        # followed by the retired rejection and the unchanged length-prefixed value.
        ticket = nonces + struct.pack("<QIIIBH", sequence, 1, 1, 1, op, handles[role])
        old, requested = bytes.fromhex(before), bytes.fromhex(request)
        status = (
            ticket
            + bytes.fromhex(_PEER)
            + struct.pack("<IIHH", 1000, 2000, len(old), len(requested))
            + old
            + requested
            + _REJECT_TERMINAL
            + struct.pack("<H", len(old))
            + old
        )
        expected.append(
            {
                "sequence": sequence,
                "operation": operation,
                "handle": handles[role],
                "before_hex": before,
                "requested_hex": request,
                "after_hex": before,
                "att_error": 14,
                "winner": "reject",
                "outcome": "injected_reject",
                "callback": False,
                "committed": False,
                "tx_completed": True,
                "ready": True,
                "ticket_sha256": hashlib.sha256(ticket).hexdigest(),
                "status_sha256": hashlib.sha256(status).hexdigest(),
            }
        )
    return {
        "boot": boot,
        "owner": owner,
        "generation": 1,
        "peer": _PEER,
        "handles": handles,
        "closed_generation": 2,
        "advertising": False,
        "cases": expected,
    }


def _run_identity(
    value: object,
    name: str,
    exercise: dict[str, Any],
    previous: dict[str, dict[str, object]],
) -> dict[str, object]:
    if not isinstance(value, dict):
        raise TypeError(f"candidate {name} required")
    identity = {
        key: exercise[key]
        for key in ("image_sha256", "profile_sha256", "peer", "generation", "handles")
    }
    for key in ("boot", "owner"):
        nonce = _hex(value.get(key), f"{name}.{key}", 32)
        require(nonce != exercise[key], f"{name}.{key} reused evidence.{key}")
        for label, run in previous.items():
            require(nonce != run[key], f"{name}.{key} reused {label}.{key}")
        identity[key] = nonce
    return identity


def _parity(
    handles: dict[str, int], read_write: str, notification: str
) -> dict[str, object]:
    updates = handles["updates"]
    indications = handles["indications"]
    quiet = b"quiet".hex()
    plan = (
        (updates, 1, 1, notification),
        (updates, 2, 2, notification),
        (updates, 2, 2, notification),
        (updates, 2, 2, "0003" + notification),
        (updates, 1, 1, quiet),
        (indications, 3, 4, notification),
        (indications, 3, 4, "0007" + notification),
        (indications, 1, 1, quiet),
        (updates, 3, 4, "09" + notification),
    )
    publications = []
    for epoch, (handle, first, last, actual) in enumerate(plan, 2):
        pdu = ""
        if first != 1:
            opcode = "1b" if first == 2 else "1d"
            pdu = opcode + handle.to_bytes(2, "little").hex() + actual
        publications.append([handle, epoch, first, last, pdu, actual])
    return {
        "reads": [
            [1, 1, read_write, "0b" + read_write],
            [2, 10, read_write, "0b" + read_write],
        ],
        "publications": publications,
    }


def _persistence(advertisement_hex: str) -> dict[str, object]:
    cycles = []
    for i in range(1, 11):
        written = bytes((0x50, i)).hex()
        cycles.append([i, i + 1, i, 0, 0, written, "0000", "0b" + written])
    return {
        "advertisement_hex": advertisement_hex,
        "cycles": cycles,
        # The eleventh disconnect resumes advertising at 12. CLOSE advances to idle 13.
        "closed": [13, False, False, 11, 0, 0],
    }


# Independent ATT expectations for the reviewed candidate layout.
SERVICE_CHANGED_HANDLES = (8, 9, 24)
EXTRA_SERVICE_UUID_ATT = "9499b6a9cd1c4295b2072f7fecc0c75b"


def _service_changed(owner: str) -> dict[str, object]:
    indication = "1d08001800ffff"
    service_uuid = EXTRA_SERVICE_UUID_ATT
    discovery = "11141800ffff" + service_uuid
    service_read = "0b" + service_uuid
    retained = ("0200", "0100", "0200", f"0b{owner}")
    return {
        "sc": list(SERVICE_CHANGED_HANDLES),
        "challenge_hex": owner,
        "changes": [
            [True, 3, 3, 4, indication, discovery, service_read, *retained],
            [False, 4, 3, 4, indication, "011018000a", "010a180001", *retained],
        ],
    }


def _notification_tx(handle: int, notification: str) -> dict[str, object]:
    header = b"\x1b" + handle.to_bytes(2, "little")
    suffix = bytes.fromhex(notification)
    # HCI completions are independent of Zephyr's private submit and TX callbacks.
    controller_elapsed_ms = (None, 0, 0, 0, 99, 0, 0, 0, 0, 0, 0, None)
    records = []
    for sequence, elapsed_ms in enumerate(controller_elapsed_ms, 1):
        payload = bytes((0x4E, sequence)) + suffix
        subscribed = 2 <= sequence <= 11
        records.append(
            [
                sequence,
                sequence,
                handle,
                int(subscribed),
                payload.hex(),
                (header + payload).hex() if subscribed else "",
                sequence - 1 if subscribed else 0,
                0,
                elapsed_ms,
            ]
        )
    return {
        # Eviction preserves the original publication and PDU sequence numbers.
        "records": records[-8:],
        "summary": {
            "records": 12,
            "updates": 12,
            "update_only": 2,
            "calls": 10,
            "api_ok": 10,
            "pdus": 10,
            "submit_ok": 0,
            "tx_ok": 0,
            "evictions": 4,
            "oldest_sequence": 5,
            "newest_sequence": 12,
            "count": 8,
            "state_flags": 5,
            "controller_completed": sum(ms is not None for ms in controller_elapsed_ms),
        },
    }


def _gatt_reset(initial: dict[str, str], write_only: int) -> dict[str, object]:
    cycles = []
    for i in range(1, 11):
        adv, db = 2 * i, 6 * i
        dirty = bytes((0x52, i)).hex()
        cycles.append([adv, adv + 1, db - 1, db, db + 1, 9, 23, i, False, True, dirty])
    return {
        "cycles": cycles,
        # The producer checks the same restored table after every reset.
        "baseline": {
            "read_write": initial["read-write"],
            "updates": initial["updates"],
            "indications": initial["indications"],
            "read_only": initial["read-only"],
            "description": initial["description"],
            "updates_ccc": "0000",
            "indications_ccc": "0000",
            "service_changed_ccc": "0000",
            "write_only_pdu": "010a" + write_only.to_bytes(2, "little").hex() + "02",
            "removed_service_pdu": "010a180001",
        },
        "closed": [23, False, False, 11, 0, 0],
    }


def replay(source: Path, *, pin: str, slot: str, protocol: str) -> dict[str, Any]:
    _hex(pin, "pin")
    require(
        slot in _SLOTS and protocol in _CHECKS, "explicit slot and protocol required"
    )
    with tempfile.TemporaryDirectory(prefix="bleng-replay-") as directory:
        copied = Path(directory).resolve()
        manifest, sdk, version = _stage(source, copied, pin)
        schema = manifest.get("schema_version", 1)
        initial, notification, profile_sha256 = _profile_values(
            copied, slot, sdk, version
        )
        advertisement_hex = (
            _advertisement_hex(copied)
            if schema >= 3 and protocol == "candidate"
            else None
        )
        child = subprocess.run(
            [sys.executable, "-IBS", "frozen.py", "replay", str(copied), pin, protocol],
            cwd=copied,
            env={},
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            timeout=60,
            check=True,
        )
    result = _document(child.stdout, "offline replay")
    _match(result.get("schema_version"), schema, "$.schema_version")
    exercise = (
        _candidate(result.get("evidence"), initial) if protocol == "candidate" else None
    )
    expected = {
        **manifest,
        "scope": "nrfix-offline-replay",
        "schema_version": schema,
        "manifest_sha256": pin,
        "protocol": protocol,
        "versions": {sdk: version, "pyserial": "3.5"},
        "checks": _CHECKS[protocol],
        "evidence": exercise,
    }
    if schema >= 8:
        expected["idle_probe"] = None
        if protocol == "candidate":
            expected["idle_probe"] = next(
                (
                    probe
                    for probe in _GENERATION_OWNER_PROBES
                    if result.get("idle_probe") == probe
                ),
                [1, 0, 127, 7, 31, 1],
            )
    names = [name for since, name in _RUNS if schema >= since]
    if exercise is None:
        expected.update(dict.fromkeys(names))
    elif names:
        exercise["image_sha256"] = manifest["image_sha256"]
        exercise["profile_sha256"] = profile_sha256
        expected["checks"] = [*_CHECKS[protocol], *names]
        runs: dict[str, dict[str, Any]] = {}
        for name in names:
            runs[name] = _run_identity(result.get(name), name, exercise, runs)

        handles = exercise["handles"]
        runs["parity"].update(_parity(handles, initial["read-write"], notification))
        if advertisement_hex is not None:
            runs["persistence"].update(_persistence(advertisement_hex))
        if "service_changed" in runs:
            changed = runs["service_changed"]
            changed.update(_service_changed(changed["owner"]))
        if "notification_tx" in runs:
            runs["notification_tx"].update(
                _notification_tx(handles["updates"], notification)
            )
        if "gatt_reset" in runs:
            runs["gatt_reset"].update(_gatt_reset(initial, handles["write_only"]))
        expected.update(runs)
    _match(result, expected)
    if expected.get("idle_probe") in _GENERATION_OWNER_PROBES:
        for name in ("evidence", *names):
            run = result[name]
            owner = bytes.fromhex(run["owner"])
            require(
                owner[:4] == run["generation"].to_bytes(4, "little") and any(owner[4:]),
                f"offline replay owner generation mismatch at $.{name}.owner",
            )
    return result


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("frozen_dir", type=Path)
    parser.add_argument(
        "--pin",
        action="append",
        required=True,
        help="external SHA-256 of the independently reviewed manifest.json",
    )
    parser.add_argument("--slot", action="append", required=True, choices=_SLOTS)
    parser.add_argument("--protocol", action="append", required=True, choices=_CHECKS)
    args = parser.parse_args(argv)
    if any(len(values) != 1 for values in (args.pin, args.slot, args.protocol)):
        parser.error("supply --pin, --slot and --protocol exactly once each")
    try:
        result = replay(
            args.frozen_dir,
            pin=args.pin[0],
            slot=args.slot[0],
            protocol=args.protocol[0],
        )
    except subprocess.SubprocessError as error:
        # The exception string includes the command line and its manifest pin.
        print(f"offline replay refused: {type(error).__name__}", file=sys.stderr)
        return 2
    except (OSError, TypeError, ValueError, KeyError, zipfile.BadZipFile) as error:
        print(f"offline replay refused: {error}", file=sys.stderr)
        return 2
    print(canonical(result).decode("ascii"))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
