"""Verify native and frozen Python Apple runs on one installed candidate and boot."""

from __future__ import annotations

import argparse
import hashlib
import json
import tempfile
from pathlib import Path

from tools.io.digest import sha256_file
from tools.io.evidence_io import read_small, require, strict_json
from tools.rf import candidate_compare as pair
from tools.rf import candidate_replay as replay
from tools.rf import native_apple as native
from tools.rf.candidate_apple import REJECT_WRITE
from tools.rf.candidate_replay import _hex, _match


def check_binding(binding, connection):
    # Verify the physical association without emitting the selector or boot.
    digest = hashlib.sha256(
        b"nrfix:gatt:v1\0"
        + binding["resource_identity"].encode("ascii")
        + b"\0"
        + bytes.fromhex(binding["boot"])
        + connection["generation"].to_bytes(4, "little")
    ).hexdigest()
    require(
        digest == connection["binding_sha256"],
        "different physical device, boot or opening generation",
    )


def opening(before, inputs):
    generation = native._uint(before["generation"], 1, 0xFFFFFFFF - 2)
    records = native._uint(before["records"], 0, 0xFFFFFFFF)
    expected = {
        "manifest_sha256": inputs["candidate_manifest_sha256"],
        "image_sha256": inputs["image_sha256"],
        "profile_sha256": inputs["profile_sha256"],
        "snapshot_sha256": inputs["opening_snapshot_sha256"],
        "generation": generation,
        "disconnects": native._uint(before["disconnects"], 0, 0xFFFFFFFF - 1),
        "records": records,
        "evictions": max(0, records - 8),
        "idle": True,
        "observation_enabled": False,
    }
    expected["profile_bin_sha256"] = inputs["profile_bin_sha256"]
    _match(before, expected)
    return generation


def verify_reference(report, profile, reference):
    """Verify the pinned Python evidence even before a phone session exists."""
    directory, pin = reference
    directory = Path(directory)
    require(not (directory / "failed.json").exists(), "failed reference")
    previous, binding = pair._receipt(directory, pin, "candidate")
    require(
        set(binding) == {"session_id", "resource_identity", "boot"},
        "foreign Python reference binding",
    )
    for key in (
        "slot",
        "image_sha256",
        "profile_sha256",
        "host_manifest_sha256",
        "sdk",
    ):
        _match(previous[key], report[key])
    pair._check_facts(previous, profile)
    return previous, binding


def reference_generation(reference, previous):
    closed = strict_json(
        pair._checked(Path(reference[0]) / "close.json", previous["close_sha256"])
    )
    return closed["generation"]


def reference_binding(
    report, profile, reference, *, completed=None, managed_opening=None
):
    previous, binding = verify_reference(report, profile, reference)
    require(binding["session_id"] != report["session_id"], "reused session")
    if completed is not None:
        generation, operations = completed
        closed = reference_generation(reference, previous)
        if managed_opening is None:
            require(
                abs(closed - generation) >= 2,
                "overlapping generations",
            )
        else:
            # A managed run starts after its frozen reference. Advertising alone
            # advances one generation, so compare the actual window boundaries.
            require(
                closed <= managed_opening < generation,
                "reference must precede the managed window",
            )
        history = list(operations)
        history.extend(f for f in previous["facts"].values() if isinstance(f, dict))
        native._distinct(history)
    return binding


def verified_flash(image, manifest):
    image_pin = _hex(manifest["bin_sha256"], "image bytes")
    return image_pin, len(pair._checked(image / "image.bin", image_pin))


def verify_boundary(record, snapshot, binding, worker_pin, flash):
    image_pin, length = flash
    device = _hex(record["before_binding_sha256"], "SWD binding")
    _match(
        record,
        {
            "scope": "nrfix-native-dk-v1",
            "action": "verify",
            "worker_sha256": _hex(worker_pin, "SWD worker"),
            "original_bin_sha256": image_pin,
            "readback_sha256": image_pin,
            "checked_flash_bytes": length,
            "checkpoints": 1,
            "before_binding_sha256": device,
            "after_binding_sha256": device,
            "before": snapshot,
            "after": snapshot,
        },
    )
    check_binding(
        binding, {"generation": snapshot["generation"], "binding_sha256": device}
    )


def verify_boundaries(receipt, binding, swd, image, manifest_pin):
    first, first_pin, last, last_pin, worker_pin = swd
    manifest = strict_json(pair._checked(image / "manifest.json", manifest_pin))
    flash = verified_flash(image, manifest)
    for side, path, pin in (("before", first, first_pin), ("after", last, last_pin)):
        record = strict_json(pair._checked(Path(path), _hex(pin, "SWD verification")))
        verify_boundary(record, receipt[side], binding, worker_pin, flash)


def _operations(report, binding, python, *, seconds=native._SECONDS):
    terminals = report["terminals"]
    publications = report["publications"]
    cancel = report["scene"] == "cancellation"
    steps = (
        [("discovered", "read", 0)]
        if cancel
        else [
            ("reject-write", "write", 0),
            ("reject-read", "read", 0),
            ("reject-enable", "ccc", 0),
            ("reject-disable", "ccc", 1),
        ]
    )
    require(
        isinstance(terminals, list)
        and isinstance(publications, list)
        and len(terminals) == len(steps)
        and len(publications) == (0 if cancel else 2),
        "incomplete native operation history",
    )
    generation = native._uint(terminals[0]["generation"], 1, 0xFFFFFFFF - 2)
    close = report["close"]
    _match(
        close,
        native._inspection(close, report, generation, publications, seconds=seconds),
    )
    if binding is not None:
        check_binding(binding, close["advertising"]["connection"])
    key = "ticket_sha256" if cancel else "status_sha256"
    history = [*terminals, *publications]
    for i, (step, op, offset) in enumerate(steps, 1):
        fact = report["facts"][step]
        if python is not None:
            history.append({key: python["facts"][step][key]})
        ticket = {
            "sequence": i,
            "operation": op,
            "role": fact["role"],
            "after": fact["before"],
            key: fact[key],
        }
        native._terminal(
            terminals[i - 1], ticket, generation, generation + offset, not cancel
        )
    native._distinct(history)
    if cancel:
        return
    for i, (role, fact) in enumerate(
        (("updates", "notification"), ("indications", "indication")), 1
    ):
        native._publication(
            publications[i - 1], generation, i, role, report["facts"][fact]
        )


def _inputs(report, source, binary, manifest, central):
    slot = report["slot"]
    require(slot in ("a", "b"), "invalid slot")
    for key, path in (("native_sha256", binary), ("central_sha256", central)):
        require(sha256_file(path) == _hex(report[key], key), "executable changed")
    candidate = strict_json(
        pair._checked(manifest, report["candidate_manifest_sha256"])
    )
    with tempfile.TemporaryDirectory() as tmp:
        copied = Path(tmp).resolve()
        host, sdk, version = replay._stage(
            source, copied, report["host_manifest_sha256"]
        )
        _, _, profile_pin = replay._profile_values(copied, slot, sdk, version)
    require(
        host["schema_version"] == 8
        and host["artifact_sha256"] == report["candidate_manifest_sha256"]
        and host["image_sha256"] == candidate["image_sha256"] == report["image_sha256"]
        and profile_pin == candidate["profile_sha256"] == report["profile_sha256"],
        "different candidate inputs",
    )
    native._check_projection(candidate, host["files"]["profile.bin"], report)
    _match(
        report["sdk"],
        {
            "version": version,
            "sha256": host["files"][f"{sdk}-{version}-py3-none-any.whl"],
        },
    )
    return strict_json(
        pair._checked(
            replay._PROFILES / f"multifunction-rf-v2-{slot}.json", profile_pin
        )
    )


def handoffs(profile):
    return {
        "expected-read": bytes.fromhex(pair._initial_read(profile)),
        "requested-write": REJECT_WRITE,
        "expected-notification": bytes.fromhex(profile["notification_value_hex"]),
    }


def _check_inputs(directory, profile):
    require(not (directory / "failed.json").exists(), "contradictory run result")
    for name, expected in handoffs(profile).items():
        require(read_small(directory / name) == expected, "changed Central input")


def check_gatt(report, profile, reference, *, seconds=native._SECONDS):
    """Validate one complete history, optionally against an independent Python run."""
    pair._check_facts(report, profile)
    if reference is None:
        _operations(report, None, None, seconds=seconds)
        return
    directory, pin = reference
    directory = Path(directory)
    python, binding = pair._receipt(directory, pin, "candidate")
    require(report["session_id"] != python["session_id"], "reused scene session")
    for key in (
        "slot",
        "scene",
        "sdk",
        "central_sha256",
        "image_sha256",
        "profile_sha256",
        "host_manifest_sha256",
    ):
        _match(report[key], python[key])
    _check_inputs(directory, profile)
    pair._check_facts(python, profile)
    _operations(report, binding, python, seconds=seconds)
    closed = strict_json(
        pair._checked(directory / "close.json", python["close_sha256"])
    )
    require(
        abs(closed["generation"] - report["close"]["generation"]) >= 2,
        "overlapping generations",
    )
    if report["scene"] == "gatt":
        require(
            python["facts"]["indication"][2] == closed["generation"],
            "wrong Python database generation",
        )


def compare(root, pin, reference, reference_pin, *, source, binary, manifest, central):
    report = strict_json(pair._checked(root / "passed.json", pin))
    require(
        report["scope"] == native._SCOPE and report["protocol"] == "native",
        "wrong native run",
    )
    attempt = strict_json(
        pair._checked(root / "attempt.json", report["attempt_sha256"])
    )
    _match(
        attempt,
        {
            k: report[k]
            for k in (
                "scope",
                "scene",
                "protocol",
                "session_id",
                "slot",
                "host_manifest_sha256",
                "candidate_manifest_sha256",
                "native_sha256",
                "central_sha256",
                "sdk",
                "image_sha256",
                "profile_sha256",
            )
        },
    )
    _match(
        strict_json(pair._checked(root / "close.json", report["close_sha256"])),
        report["close"],
    )
    pair._check_central(root, report)
    profile = _inputs(report, source, binary, manifest, central)
    _check_inputs(root, profile)
    check_gatt(report, profile, (reference, reference_pin))
    return {
        "scope": "nrfix-apple-host-pair-v1",
        "scene": report["scene"],
        "slot": report["slot"],
        "native": pin,
        "python": reference_pin,
        "native_sha256": report["native_sha256"],
        "central_sha256": report["central_sha256"],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("native", "python"):
        parser.add_argument(
            "--" + name, nargs=2, required=True, metavar=("DIRECTORY", "PASS_PIN")
        )
    for name in ("source", "binary", "manifest", "central"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    try:
        result = compare(
            Path(args.native[0]),
            args.native[1],
            Path(args.python[0]),
            args.python[1],
            source=args.source,
            binary=args.binary,
            manifest=args.manifest,
            central=args.central,
        )
    except (OSError, ValueError, KeyError, TypeError, RuntimeError) as error:
        raise SystemExit(
            f"Apple host comparison failed ({type(error).__name__})"
        ) from None
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
