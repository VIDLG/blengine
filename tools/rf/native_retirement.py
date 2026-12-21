"""Retire one native owner during a verified Apple read, then observe lease expiry.

Only OUTPUT is shareable. Keep its 0700 sibling OUTPUT.private on the host. It
contains the witness (including the challenge), raw Apple log and CLI streams.
Offline verification needs only the redacted bundle and independently pinned inputs.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import signal
import subprocess
import sys
import tempfile
import time
import uuid
from builtins import BaseExceptionGroup
from contextlib import contextmanager
from pathlib import Path
from types import SimpleNamespace

from tools.fixture_runtime import rf_runtime
from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.io.evidence_io import read_small, require, strict_json
from tools.rf import candidate_apple, native_compare, pyo3_apple
from tools.rf import native_apple as native
from tools.rf.candidate_compare import _checked
from tools.rf.candidate_replay import _hex, _match

SCOPE = "nrfix-native-apple-retirement-v1"
EXPIRY_SCOPE = "nrfix-native-apple-expiry-v1"
EXPIRY_DISCONNECT = ["owner-exited", "expiry-disconnected", "disconnected", "disposed"]
SERVE = 45
WAIT = 132
DISCONNECT = [
    "owner-exited",
    "disconnecting",
    "disconnect accepted",
    "disconnected",
    "disposed",
]


def _opening(before, inputs):
    generation = native._uint(before["generation"], 1, 0xFFFFFFFF - 2)
    records = native._uint(before["records"], 0, 0xFFFFFFFF)
    _match(
        before,
        {
            "manifest_sha256": inputs["candidate_manifest_sha256"],
            "image_sha256": inputs["image_sha256"],
            "profile_sha256": inputs["profile_sha256"],
            "snapshot_sha256": inputs["opening_snapshot_sha256"],
            "generation": generation,
            "records": records,
            "evictions": max(0, records - 8),
            "disconnects": native._uint(before["disconnects"], 0, 0xFFFFFFFF - 1),
            "idle": True,
            "observation_enabled": False,
        },
    )
    return generation


def _witness(raw, before, *, connected=True):
    record = strict_json(raw)
    for key, size in (("continuity", 32), ("challenge", 16)):
        data = record[key]
        require(
            isinstance(data, list)
            and len(data) == size
            and all(type(byte) is int and 0 <= byte <= 255 for byte in data)
            and any(data),
            "invalid private witness bytes",
        )
    binding = _hex(record["binding"], "device binding")
    _match(
        record,
        {
            "version": 1,
            **({"connected": True} if connected else {}),
            "generation": before["generation"],
            "opening": before["snapshot_sha256"],
            "manifest": before["manifest_sha256"],
            "binding": binding,
            "continuity": record["continuity"],
            "challenge": record["challenge"],
        },
    )
    return {
        "witness_sha256": hashlib.sha256(raw).hexdigest(),
        "binding_sha256": binding,
        "generation": record["generation"],
        "connected": connected,
    }


def _expiry_timing(disconnected_ms, elapsed_ms, log):
    # OPEN follows CLI startup. Check the callback separately so slow disposal
    # or a late process exit cannot conceal an early link loss.
    native._uint(disconnected_ms, 120_000, 135_000)
    native._uint(elapsed_ms, disconnected_ms, 135_000)
    # libtest starts after the CLI and prints seconds rounded to hundredths.
    seconds = re.findall(rb"(?m)^test result: .* finished in (\d+\.\d+)s$", log)
    require(
        len(seconds) == 1 and -10 <= elapsed_ms - float(seconds[0]) * 1000 <= 5000,
        "Apple runtime disagrees with lease timing",
    )
    return {"disconnected_ms": disconnected_ms, "elapsed_ms": elapsed_ms}


def _validate(receipt, inputs, profile, reference=None, *, log):
    scope = inputs["scope"]
    require(scope in (SCOPE, EXPIRY_SCOPE), "unknown Apple retirement scope")
    expiry = scope == EXPIRY_SCOPE
    restarts = 0 if expiry else 1
    extra = {}
    if expiry:
        extra = _expiry_timing(
            receipt.get("disconnected_ms"), receipt.get("elapsed_ms"), log
        )
        extra["expiry-disconnected"] = inputs["session_id"]
        result = receipt.get("expiry_result")
        require(
            result in ("disconnected", "CBErrorDomain/7"),
            "unexpected remote disconnect result",
        )
        extra["expiry_result"] = result
    before, after, owner = receipt["before"], receipt["after"], receipt["owner"]
    generation = _opening(before, inputs)
    snapshot = _hex(after["snapshot_sha256"], "final snapshot")
    require(snapshot != before["snapshot_sha256"], "unchanged snapshot")
    final = before | {
        "snapshot_sha256": snapshot,
        "generation": generation + 1 + restarts,
        "disconnects": before["disconnects"] + 1,
    }
    pin = _hex(owner["witness_sha256"], "witness")
    _match(
        receipt,
        {
            "session_id": inputs["session_id"],
            "before": before,
            "owner": {
                "generation": generation,
                "connected": True,
                "binding_sha256": _hex(owner["binding_sha256"], "connection binding"),
                "witness_sha256": pin,
                "returncode": -15,
                "stdout_bytes": 0,
            },
            "owner-exited": inputs["session_id"],
            "disconnect": EXPIRY_DISCONNECT if expiry else DISCONNECT,
            **extra,
            "retirement": {
                # Only the expiry proof attests Idle on the first retained-owner query.
                "scope": "nrfix-connected-expiry-v1"
                if expiry
                else "nrfix-connected-retirement-v1",
                "witness_sha256": pin,
                "opening_generation": generation,
                "opening_snapshot_sha256": before["snapshot_sha256"],
                "lease_expired": True,
                "restarts": restarts,
                "final_inspection": final,
            },
            "after": final,
        },
    )
    if reference is not None:
        pyo3_apple._read_binding(inputs, profile, reference, owner)
    return {
        "scope": scope,
        "generation": generation,
        "closed": final["generation"],
        "snapshot_sha256": snapshot,
        "binding_verified": reference is not None,
    }


@contextmanager
def _process(private, command, name, *, grace=None):
    with (
        (private / f"{name}.stdout").open("xb") as stdout,
        (private / f"{name}.stderr").open("xb") as stderr,
    ):
        child = subprocess.Popen(
            command,
            stdin=subprocess.DEVNULL,
            stdout=stdout,
            stderr=stderr,
            start_new_session=True,
        )
        try:
            yield child
            require(child.returncode is not None, "native process was not reaped")
        except BaseException as primary:
            try:
                # A failed handshake never authorizes the experimental SIGTERM.
                # Allow serve-once to close normally within its own bounded window.
                if child.poll() is None:
                    try:
                        default_grace = SERVE + 10 if name == "serve-once" else 2
                        child.wait(timeout=default_grace if grace is None else grace)
                    except subprocess.TimeoutExpired:
                        child.kill()
                        child.wait(timeout=3)
                        raise TimeoutError("native cleanup deadline") from None
            except BaseException as cleanup:  # noqa: BLE001 - keep both failures
                raise BaseExceptionGroup(
                    "native cleanup failed", [primary, cleanup]
                ) from None
            raise


def _drive(peer, root, central, deadline, owner, witness, before, expiry_start):
    from tools.rf.apple_watchdog import _remaining, _signal, _wait_marker

    session = peer.session_id

    def waiting():
        require(
            central.poll() is None
            and not os.path.lexists(root / "owner-exited")
            and not os.path.lexists(root / "expiry-disconnected")
            and not os.path.lexists(root / "disposed"),
            "Central did not wait for owner exit",
        )

    end = min(deadline, time.monotonic() + SERVE)
    _wait_marker(root, "read-verified", session, central, end)
    # The CLI creates an empty file before OPEN and fills it on Connected.
    end = min(end, time.monotonic() + 8)
    while True:
        waiting()
        require(owner.poll() is None, "early native exit")
        try:
            raw = read_small(witness, limit=1024)
            observed = _witness(raw, before)
            break
        except (FileNotFoundError, json.JSONDecodeError):
            time.sleep(min(0.05, _remaining(end)))
    _wait_marker(root, "read-verified", session, central, end)
    waiting()
    require(owner.poll() is None, "early native exit")
    owner.send_signal(signal.SIGTERM)
    code = owner.wait(timeout=min(3, _remaining(end)))
    size = (witness.parent / "serve-once.stdout").stat().st_size
    require(code == -signal.SIGTERM and size == 0, "unexpected owner exit")
    _checked(witness, observed["witness_sha256"])
    waiting()
    _remaining(end)
    _signal(root, "owner-exited", session)
    disconnected_ms = None
    if expiry_start is not None:
        _wait_marker(root, "expiry-disconnected", session, central, deadline)
        disconnected_ms = int((time.monotonic() - expiry_start) * 1000)
    _wait_marker(root, "disposed", session, central, deadline)
    return observed | {"returncode": code, "stdout_bytes": size}, disconnected_ms


def _central(private, inputs):
    apple = private / "apple"
    expiry = inputs["scope"] == EXPIRY_SCOPE
    markers = ["owner-exited"]
    if expiry:
        markers.append("expiry-disconnected")
    handoffs = {}
    for name in markers:
        marker = (apple / name).rename(private / name)
        token = read_small(marker, limit=64).decode("ascii")
        require(token == inputs["session_id"], "foreign disconnect handoff")
        handoffs[name] = token
    log = read_small(apple / "host.log")
    if expiry:
        # libtest can report long-running tests while the link is still up.
        notice = (
            f"test {pyo3_apple.TEST} has been running for over 60 seconds\n".encode()
        )
        log = log.replace(notice, b"", 1)
        outcomes = [
            line.removeprefix(b"expiry-result=")
            for line in log.splitlines()
            if line.startswith(b"expiry-result=")
        ]
        require(
            len(outcomes) == 1 and outcomes[0] in (b"disconnected", b"CBErrorDomain/7"),
            "missing or foreign remote disconnect result",
        )
        handoffs["expiry_result"] = outcomes[0].decode("ascii")
    # The shared read-only projection strips the extra disconnect diagnostics.
    events = [
        "read-only" if line.startswith(b"read-only=") else line.decode("ascii")
        for line in log.splitlines()
        if line.startswith(
            (
                b"read-only=",
                b"owner-exited",
                b"expiry-disconnected",
                b"disconnect",
                b"disposed",
            )
        )
    ]
    expected = EXPIRY_DISCONNECT if expiry else DISCONNECT
    _match(events, ["read-only", *expected])
    return handoffs | {"disconnect": events[1:]}, log


def observation_command(program, board, manifest, inputs, action, *options):
    require(
        sha256_file(program) == inputs["native_sha256"]
        and sha256_file(manifest) == inputs["candidate_manifest_sha256"],
        "changed native inputs",
    )
    return [
        str(program),
        action,
        "--port",
        str(board.port),
        "--probe-serial",
        str(board.probe_serial),
        "--manifest",
        str(manifest),
        "--pin",
        inputs["candidate_manifest_sha256"],
        *options,
    ]


def _run(args, root, private, copied):
    program, manifest, inputs = native._stage_inputs(args, copied)
    binary = Path(args.central[0]).resolve(strict=True)
    expiry = getattr(args, "wait_expiry", False)
    inputs |= {
        "scope": EXPIRY_SCOPE if expiry else SCOPE,
        "session_id": str(uuid.uuid4()),
        "central_sha256": _hex(args.central[1], "Central"),
        "opening_snapshot_sha256": _hex(args.snapshot, "opening snapshot"),
    }
    attempt = publish_new_json(root / "attempt.json", inputs)
    require(
        os.access(binary, os.X_OK) and sha256_file(binary) == args.central[1],
        "wrong Central",
    )
    board, _, plan = native._device(inputs)
    witness = private / "witness.json"
    apple = private / "apple"
    apple.mkdir(mode=0o700)

    def command(action, *options):
        return observation_command(program, board, manifest, inputs, action, *options)

    def observe(name, *options):
        action = "retirement" if name == "retirement" else "inspect"
        with _process(private, command(action, *options), name) as child:
            require(
                child.wait(timeout=WAIT + 10 if options else 15) == 0,
                "observation failed",
            )
        return strict_json(read_small(private / f"{name}.stdout"))

    before = observe("before")
    _opening(before, inputs)
    serve = command(
        "serve-once",
        "--expect-snapshot",
        args.snapshot,
        "--witness",
        str(witness),
        "--seconds",
        str(SERVE),
    )
    require(not os.path.lexists(witness), "old witness")
    env = {"BLENG_RF_READ_ONCE": "1", "BLENG_RF_WAIT_OWNER_EXIT": "1"}
    if expiry:
        env["BLENG_RF_WAIT_EXPIRY"] = "1"
    expiry_start = time.monotonic() if expiry else None
    with _process(private, serve, "serve-once") as owner:
        require(sha256_file(binary) == inputs["central_sha256"], "changed Central")
        require(
            owner.poll() is None
            and not any(apple.iterdir())
            and (not os.path.lexists(witness) or not read_small(witness, limit=1024)),
            "unexpected activity before Central",
        )
        peer = SimpleNamespace(profile=plan, session_id=inputs["session_id"])
        observed, disconnected_ms = candidate_apple.run_central(
            peer,
            binary,
            apple,
            pyo3_apple.TEST,
            lambda peer, root, child, end: _drive(
                peer, root, child, end, owner, witness, before, expiry_start
            ),
            extra_env=env,
        )
        finished = time.monotonic()
    central, log = _central(private, inputs)
    if expiry_start is not None:
        elapsed_ms = int((finished - expiry_start) * 1000)
        central.update(_expiry_timing(disconnected_ms, elapsed_ms, log))
    pin = observed["witness_sha256"]
    _checked(witness, pin)
    proof = observe(
        "retirement",
        "--witness",
        str(witness),
        "--witness-pin",
        pin,
        "--wait-seconds",
        str(WAIT),
    )
    receipt = central | {
        "session_id": inputs["session_id"],
        "before": before,
        "owner": observed,
        "retirement": proof,
        "after": observe("after"),
    }
    _checked(witness, pin)
    _checked(root / "attempt.json", attempt)
    profile = native_compare._inputs(
        inputs,
        args.source,
        Path(args.native[0]),
        Path(args.candidate_manifest[0]),
        binary,
    )
    result = _validate(receipt, inputs, profile, log=log)
    pyo3_apple._handoffs(apple, inputs, profile, log, root)
    report = inputs | {
        "attempt_sha256": attempt,
        "close_sha256": publish_new_json(root / "close.json", receipt),
        "log_sha256": sha256_file(root / "host.log"),
        "witness_sha256": pin,
    }
    return result | {"sha256": publish_new_json(root / "passed.json", report)}


def run(args):
    root = args.output.absolute()
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    try:
        private = root.with_name(root.name + ".private")
        private.mkdir(mode=0o700)
        with tempfile.TemporaryDirectory() as tmp:
            return _run(args, root, private, Path(tmp).resolve())
    except BaseException as error:
        publish_new_json(root / "failed.json", {"errors": native._errors(error)})
        raise


def verify(args):
    root = args.directory
    report = strict_json(_checked(root / "passed.json", _hex(args.pin, "pass")))
    profile = native_compare._inputs(
        report, args.source, args.binary, args.manifest, args.central
    )
    session = report["session_id"]
    require(str(uuid.UUID(session, version=4)) == session, "invalid session")
    inputs = {
        key: report[key]
        for key in (
            "slot",
            "host_manifest_sha256",
            "candidate_manifest_sha256",
            "image_sha256",
            "profile_sha256",
            "sdk",
            "central_sha256",
            "native_sha256",
        )
    } | {
        "scope": report["scope"],
        "session_id": session,
        "opening_snapshot_sha256": _hex(
            report["opening_snapshot_sha256"], "opening snapshot"
        ),
    }
    _match(
        strict_json(_checked(root / "attempt.json", report["attempt_sha256"])), inputs
    )
    receipt = strict_json(_checked(root / "close.json", report["close_sha256"]))
    _match(
        report,
        inputs
        | {
            "attempt_sha256": report["attempt_sha256"],
            "close_sha256": report["close_sha256"],
            "log_sha256": report["log_sha256"],
            "witness_sha256": receipt["owner"]["witness_sha256"],
        },
    )
    log = _checked(root / "host.log", report["log_sha256"])
    pyo3_apple._handoffs(root, inputs, profile, log)
    return _validate(receipt, inputs, profile, args.binding, log=log)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    actions = parser.add_subparsers(dest="action", required=True)
    live = actions.add_parser("run", allow_abbrev=False)
    live.add_argument("source", type=Path)
    live.add_argument("--pin", required=True)
    live.add_argument("--slot", choices=("a", "b"), required=True)
    for key in ("native", "candidate-manifest", "central"):
        live.add_argument(
            "--" + key, nargs=2, required=True, metavar=("PATH", "SHA256")
        )
    live.add_argument("--snapshot", required=True)
    live.add_argument(
        "--wait-expiry",
        action="store_true",
        help="keep the Apple link open until the original 120-second lease expires",
    )
    live.add_argument("--output", type=Path, required=True)
    offline = actions.add_parser("verify", allow_abbrev=False)
    offline.add_argument("directory", type=Path)
    offline.add_argument("--pin", required=True)
    for key in ("source", "binary", "manifest", "central"):
        offline.add_argument("--" + key, type=Path, required=True)
    offline.add_argument("--binding", nargs=2, metavar=("PYTHON_DIR", "PIN"))
    args = parser.parse_args()
    try:
        if args.action == "verify":
            result = verify(args)
        else:
            require(sys.platform == "darwin", "macOS required")
            with rf_runtime():
                result = run(args)
    except BaseException as error:  # noqa: BLE001 - never print USB or child arguments
        raise SystemExit(
            f"Apple retirement {args.action} failed ({native._errors(error)})"
        ) from None
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
