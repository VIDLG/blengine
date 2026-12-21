"""Verify a DK A decision after the test-only Rust transport discards its ACK."""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import tempfile
import time
import uuid
from builtins import BaseExceptionGroup
from pathlib import Path
from types import SimpleNamespace

from tools.fixture_runtime import rf_runtime
from tools.io import host_command
from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.io.evidence_io import canonical, read_small, require, strict_json
from tools.rf import candidate_apple, native_compare, pyo3_apple, pyo3_held
from tools.rf import native_apple as native
from tools.rf.candidate_compare import _checked
from tools.rf.candidate_replay import _hex, _match

SCOPE = "nrfix-apple-missing-resolve-ack-v1"
TEST = "session::live_ack::observe_missing_resolve_reply"


def validate(row, inputs, profile):
    plan = pyo3_held.target(inputs, profile)
    require(plan.name in ("write", "read"), "unknown ACK experiment")
    before = row["before"]
    generation = native_compare.opening(before, inputs)
    snapshot = _hex(row["after"]["snapshot_sha256"], "final snapshot")
    require(snapshot != before["snapshot_sha256"], "unchanged snapshot")
    after = before | {
        "snapshot_sha256": snapshot,
        "generation": generation + 2,
        "disconnects": before["disconnects"] + 1,
    }
    ticket = _hex(row["ticket_sha256"], "held ticket")
    proof = row["proof"]
    _match(
        row,
        {
            "scope": "nrfix-live-ack-v1",
            "target": plan.name,
            "session_id": inputs["session_id"],
            "before": before,
            "after": after,
            "reacquired": after,
            "arm_count": 1,
            "resolve_count": 1,
            "close_count": 0,
            "discarded_ack": True,
            "consumed": True,
            "exception": "Unconfirmed",
            "cause": "Timeout",
            "pending": "NotIdle",
            "ticket_sha256": ticket,
            "proof": pyo3_held.committed_proof(
                proof, before, ticket, plan, hold_ms=15000
            ),
        },
    )
    native._distinct([proof])
    return {
        "scope": SCOPE,
        "target": plan.name,
        "generation": generation,
        "closed": after["generation"],
        "snapshot_sha256": snapshot,
        "outcome": proof["outcome"],
    }


def _drive(peer, apple, central, end, owner, directory, write):
    from tools.rf.apple_watchdog import _signal, _wait_marker

    session = peer.session_id
    trigger = "release-ready" if write else "cancelled"

    def forward(source, marker, signal, *, pending_apple=(), pending_sdk=()):
        sender, destination = (
            (central, directory) if source == apple else (owner, apple)
        )
        _wait_marker(source, marker, session, sender, end)
        require(
            central.poll() is None and owner.poll() is None, "participant exited early"
        )
        for root, pending in (
            (apple, (*pending_apple, "state-verified", "disposed")),
            (directory, (*pending_sdk, "unconfirmed", "disposed", "observed")),
        ):
            require(
                not any(os.path.lexists(root / name) for name in pending),
                "premature ACK handoff",
            )
        require(not os.path.lexists(destination / signal), "duplicate ACK handoff")
        _signal(destination, signal, session)

    triggers = ("cancelled", "release-ready")
    forward(
        apple,
        "discovered",
        "arm",
        pending_apple=("armed", "held", *triggers),
        pending_sdk=("armed", "held", "release"),
    )
    forward(
        directory,
        "armed",
        "armed",
        pending_apple=("held", *triggers),
        pending_sdk=("held", "release"),
    )
    forward(directory, "held", "held", pending_apple=triggers, pending_sdk=("release",))
    forward(
        apple,
        trigger,
        "release",
        pending_apple=("cancelled" if write else "release-ready",),
    )
    # Once released, the independent Apple and UART observations can race.
    _wait_marker(directory, "unconfirmed", session, owner, end)
    if write:
        _wait_marker(apple, "state-verified", session, central, end)
    _wait_marker(apple, "disposed", session, central, end)


def _execute(binary, central, work, board, plan, inputs, build):
    from tools.rf.apple_watchdog import _signal, _wait_marker

    directory, apple = work / "sdk", work / "apple"
    for folder in (directory, apple):
        folder.mkdir(mode=0o700)
    write = inputs["target"] == "write"
    if write:
        (apple / "expected-before").write_bytes(
            plan.characteristic_for_role("read-write").initial_value
        )
        (apple / "requested-write").write_bytes(candidate_apple.REJECT_WRITE)
    session = inputs["session_id"]
    request = {
        "authorize": "nrfix-dk-a-ack-observation-v1",
        "slot": "a",
        "session_id": session,
        "serial": str(board.probe_serial),
        "port": str(board.port),
        "target": inputs["target"],
        "build": str(build),
        "pin": inputs["candidate_manifest_sha256"],
        "snapshot": inputs["opening_snapshot_sha256"],
    }
    data = canonical(request)
    require(len(data) < 4096, "oversized lab request")
    peer = SimpleNamespace(profile=plan, session_id=session)
    with (work / "sdk.log").open("xb") as log:
        owner = subprocess.Popen(
            [binary, "--ignored", "--exact", TEST, "--nocapture"],
            cwd=directory,
            stdin=subprocess.PIPE,
            stdout=log,
            stderr=subprocess.STDOUT,
            env={k: os.environ[k] for k in ("HOME", "TMPDIR") if k in os.environ},
            start_new_session=True,
        )
        try:
            with owner.stdin:
                require(owner.stdin.write(data) == len(data), "short lab request")
            _wait_marker(directory, "ready", session, owner, time.monotonic() + 20)
            require(
                sha256_file(central) == inputs["central_sha256"],
                "changed Apple executable",
            )
            _signal(directory, "start", session)
            candidate_apple.run_central(
                peer,
                central,
                apple,
                candidate_apple.TESTS["gatt" if write else "cancellation"][1],
                lambda peer, root, child, end: _drive(
                    peer, root, child, end, owner, directory, write
                ),
                extra_env={"BLENG_RF_HELD_TARGET": "commit-write"} if write else None,
            )
            require(
                not any(
                    os.path.lexists(directory / name)
                    for name in ("disposed", "observed")
                ),
                "premature owner observation",
            )
            _signal(directory, "disposed", session)
            _wait_marker(directory, "observed", session, owner, time.monotonic() + 30)
            require(owner.wait(timeout=160) == 0, "incomplete owner observation")
        except BaseException as error:
            try:
                host_command.stop(owner)
            except BaseException as cleanup:  # noqa: BLE001 - retain both failures
                raise BaseExceptionGroup("ACK test cleanup", [error, cleanup]) from None
            raise
    lines = read_small(work / "sdk.log").splitlines()
    require(
        lines.count(f"test {TEST} ... ok".encode()) == 1
        and any(
            line.startswith(b"test result: ok. 1 passed; 0 failed;") for line in lines
        ),
        "wrong Rust test",
    )
    return strict_json(read_small(directory / "receipt.json")), apple


def _check(inputs, source, binary, build, central):
    profile = native_compare._inputs(
        inputs, source, binary, build / "manifest.json", central
    )
    manifest = strict_json(
        _checked(build / "manifest.json", inputs["candidate_manifest_sha256"])
    )
    for name, key in (
        ("profile.bin", "profile_bin"),
        ("image.bin", "bin"),
        ("image.elf", "elf"),
    ):
        _checked(build / name, _hex(manifest[f"{key}_sha256"], key))
    return profile


def run(args):
    root = args.output.absolute()
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    try:
        work = root.with_name(root.name + ".private")
        work.mkdir(mode=0o700)
        build = Path(args.image[0]).resolve(strict=True)
        candidate = SimpleNamespace(
            slot="a",
            source=args.source,
            pin=args.pin,
            native=args.native,
            candidate_manifest=(build / "manifest.json", args.image[1]),
        )
        with tempfile.TemporaryDirectory() as tmp:
            copied = Path(tmp).resolve()
            executable, _, inputs = native._stage_inputs(candidate, copied)
            central = Path(args.central[0]).resolve(strict=True)
            inputs.update(
                scope=SCOPE,
                target=args.target,
                scene="commit-write" if args.target == "write" else "cancellation",
                session_id=str(uuid.uuid4()),
                opening_snapshot_sha256=_hex(args.snapshot, "snapshot"),
                central_sha256=_hex(args.central[1], "Central"),
                profile_bin_sha256=sha256_file(copied / "profile.bin"),
            )
            profile = _check(inputs, args.source, executable, build, central)
            attempt = publish_new_json(root / "attempt.json", inputs)
            board, _, plan = native._device(inputs)
            receipt, apple = _execute(
                executable, central, work, board, plan, inputs, build
            )
            result = validate(receipt, inputs, profile)
            _check(inputs, args.source, Path(args.native[0]), build, central)
            _checked(root / "attempt.json", attempt)
            pyo3_apple._handoffs(
                apple, inputs, profile, read_small(apple / "host.log"), root
            )
            report = inputs | {
                "attempt_sha256": attempt,
                "log_sha256": sha256_file(root / "host.log"),
                "close_sha256": publish_new_json(root / "close.json", receipt),
            }
            return result | {"sha256": publish_new_json(root / "passed.json", report)}
    except BaseException as error:
        publish_new_json(root / "failed.json", {"errors": native._errors(error)})
        raise


def verify(args):
    root = args.directory
    report = strict_json(_checked(root / "passed.json", _hex(args.pin, "pass")))
    fields = ("close_sha256", "attempt_sha256", "log_sha256")
    inputs = {
        key: report[key]
        for key in (
            "scope",
            "slot",
            "session_id",
            "target",
            "scene",
            "opening_snapshot_sha256",
            "central_sha256",
            "native_sha256",
            "host_manifest_sha256",
            "candidate_manifest_sha256",
            "image_sha256",
            "profile_sha256",
            "profile_bin_sha256",
            "sdk",
        )
    }
    require(
        inputs["scope"] == SCOPE
        and inputs["slot"] == "a"
        and str(uuid.UUID(inputs["session_id"], version=4)) == inputs["session_id"],
        "unknown ACK scope",
    )
    _match(
        inputs["scene"],
        "commit-write" if inputs["target"] == "write" else "cancellation",
    )
    _hex(inputs["opening_snapshot_sha256"], "snapshot")
    _match(report, inputs | {key: _hex(report[key], key) for key in fields})
    _match(
        strict_json(_checked(root / "attempt.json", report["attempt_sha256"])), inputs
    )
    profile = _check(inputs, args.source, args.native, args.image, args.central)
    pyo3_apple._handoffs(
        root, inputs, profile, _checked(root / "host.log", report["log_sha256"])
    )
    receipt = strict_json(_checked(root / "close.json", report["close_sha256"]))
    result = validate(receipt, inputs, profile)
    binding = native_compare.reference_binding(
        inputs,
        profile,
        args.binding,
        completed=(result["closed"], [receipt["proof"]]),
    )
    native_compare.check_binding(binding, receipt["proof"])
    native_compare.verify_boundaries(
        receipt, binding, args.swd, args.image, inputs["candidate_manifest_sha256"]
    )
    return result | {
        "binding_verified": True,
        "binding_scope": "operation+idle-boundaries",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    actions = parser.add_subparsers(dest="action", required=True)
    live = actions.add_parser("run", allow_abbrev=False)
    live.add_argument("source", type=Path)
    live.add_argument("--target", required=True, choices=("read", "write"))
    live.add_argument("--snapshot", required=True)
    live.add_argument("--output", type=Path, required=True)
    check = actions.add_parser("verify", allow_abbrev=False)
    check.add_argument("directory", type=Path)
    check.add_argument("--source", type=Path, required=True)
    check.add_argument(
        "--binding", nargs=2, metavar=("PYTHON_DIR", "PIN"), required=True
    )
    check.add_argument(
        "--swd",
        nargs=5,
        required=True,
        metavar=("BEFORE", "PIN", "AFTER", "PIN", "WORKER_PIN"),
    )
    for key in ("image", "native", "central"):
        live.add_argument(
            "--" + key, nargs=2, required=True, metavar=("PATH", "SHA256")
        )
        check.add_argument("--" + key, type=Path, required=True)
    for action in (live, check):
        action.add_argument("--pin", required=True)
    args = parser.parse_args()
    try:
        if args.action == "verify":
            result = verify(args)
        else:
            require(sys.platform == "darwin", "macOS required")
            with rf_runtime():
                result = run(args)
    except BaseException as error:  # noqa: BLE001 - redact USB identifiers and subprocess arguments
        raise SystemExit(
            f"Apple ACK {args.action} failed ({native._errors(error)})"
        ) from None
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
