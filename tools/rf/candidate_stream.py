"""Run or verify bounded Apple RF batches on an installed Rust candidate."""

from __future__ import annotations

import argparse
import json
import time
import uuid
from functools import partial
from pathlib import Path

from tools.fixture_runtime import pinned_wheel, rf_runtime, runtime_identity
from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.io.evidence_io import canonical, read_small, require, strict_json
from tools.rf.candidate_apple import TESTS, _admit, run_central
from tools.rf.candidate_compare import _checked
from tools.rf.candidate_replay import _PROFILES, _hex

MODES = ("notification", "indication", "read-first", "publish-first")
SCOPE = "nrfix-apple-stream-v1"


def _plan(mode, slot, size, batches):
    require(mode in MODES and slot in ("a", "b"), "invalid stream selection")
    require(type(size) is int and 1 <= size <= 100, "expected 1..100 values per batch")
    require(type(batches) is int and 1 <= batches <= 10, "expected 1..10 batches")
    return {
        "scope": SCOPE,
        "mode": mode,
        "slot": slot,
        "size": size,
        "batches": batches,
    }


def _values(session, offset, size):
    # A session UUID and a run-wide counter fit the minimum ATT payload and trace prefix.
    prefix = uuid.UUID(session).bytes
    return [prefix + i.to_bytes(4, "big") for i in range(offset, offset + size)]


class _FrozenPublisher:
    def __init__(self, peer, role, deadline):
        self.peer = peer
        self.role = role
        self.deadline = deadline
        self.generation = peer.connected().generation
        self.before = peer.begin_observation() if role == "updates" else None

    def publish(self, index, value, submitted):
        status = self.peer.publish(
            self.role, self.deadline, value=value, submitted=submitted
        )
        confirmed = time.monotonic_ns()
        trace = None
        if self.before is not None:
            trace = self.peer.notification_proof(
                self.before.newest_sequence + index + 1, value, status[2] - 1
            )
        return {"status": status, "trace": trace, "confirmed": confirmed}

    def finish(self, count):
        if self.before is not None:
            self.peer.finish_observation(self.before, count)

    def store(self, value):
        return self.peer.publish(self.role, self.deadline, value=value, store_only=True)


def _drive(peer, root, child, deadline, *, mode, values, publisher):
    from tools.rf.apple_watchdog import _remaining, _signal, _wait_marker

    def wait(name):
        _wait_marker(root, name, peer.session_id, child, deadline)

    def signal(name):
        _remaining(deadline)
        _signal(root, name, peer.session_id)

    wait("enabled")
    role = "indications" if mode == "indication" else "updates"
    stream = publisher(peer, role, deadline)
    with (root / "board.jsonl").open("xb") as log:
        for index, value in enumerate(values):
            if mode == "read-first":
                wait(f"reading-{index}")
            submitted = (
                partial(signal, f"published-{index}")
                if mode == "publish-first"
                else None
            )
            _remaining(deadline)
            started = time.monotonic_ns()
            row = {"value": value.hex(), "started": started} | stream.publish(
                index, value, submitted
            )
            log.write(canonical(row) + b"\n")
            log.flush()

            wait(f"received-{index}")
    stream.finish(len(values))
    signal("published-all")
    wait("disabled")
    stored = stream.store(uuid.UUID(peer.session_id).bytes + b"\xff" * 4)
    signal("stored")
    wait("quiet")
    wait("disposed")
    return {"generation": stream.generation, "stored": stored}


def _batch(root, peer, binary, mode, values, publisher=_FrozenPublisher):
    with (root / "expected.bin").open("xb") as stream:
        stream.write(b"".join(values))
    facts = run_central(
        peer,
        binary,
        root,
        TESTS["gatt"][1],
        partial(_drive, mode=mode, values=values, publisher=publisher),
        extra_env={"BLENG_RF_STREAM": mode},
    )
    return facts


_FILES = (
    "binding.json",
    "close.json",
    "host.log",
    "received.bin",
    "board.jsonl",
    "expected-read",
)


def _validate_batch(root, batch, mode, offset, size, previous):
    require(
        not (root / "failed-publication.json").exists(), "failed publication in batch"
    )
    session = batch["session_id"]
    require(
        str(uuid.UUID(session)) == session and uuid.UUID(session).int, "invalid session"
    )
    files = {name: _checked(root / name, batch["files"][name]) for name in _FILES}
    binding = strict_json(files["binding.json"])
    require(binding["session_id"] == session, "foreign binding")
    _hex(binding["boot"], "boot", 32)
    resource = binding["resource_identity"]
    require(
        isinstance(resource, str)
        and resource.startswith("jlink:")
        and resource[6:].isascii()
        and resource[6:].isdecimal()
        and not resource[6:].startswith("0"),
        "invalid resource",
    )
    generation = batch["generation"]
    require(
        type(generation) is int and 1 <= generation <= 0xFFFFFFFF - 2,
        "invalid generation",
    )
    require(
        canonical(strict_json(files["close.json"]))
        == canonical(
            {
                "generation": generation + 2,
                "session_id": session,
                "idle": True,
                "restarts": 1,
            }
        ),
        "missing clean shutdown",
    )
    if previous:
        require(
            (resource, binding["boot"], generation) == previous[:3],
            "device, boot or generation changed",
        )
    _central(root, files, session)
    prior, reads, notifications = _validate_packets(
        root, files, batch, mode, offset, size, previous[3] if previous else None
    )
    require(
        canonical(batch["stored"]) == canonical([0, 1, generation + size + 1]),
        "post-disable publication was not store-only",
    )
    return (resource, binding["boot"], generation + 2, prior), reads, notifications


def _central(root, files, session):
    log = files["host.log"]
    require(
        b"test result: ok. 1 passed" in log
        and f"test {TESTS['gatt'][1]} ... ok".encode() in log.splitlines(),
        "missing Central success",
    )
    for marker in (
        "enabled",
        "published-all",
        "disabled",
        "stored",
        "quiet",
        "disposed",
    ):
        require(
            read_small(root / marker, limit=64) == session.encode(),
            "foreign stream handoff",
        )


def _frozen_packet(row, mode, generation, index):
    kind, stage = (2, 4) if mode == "indication" else (1, 2)
    require(
        canonical(row["status"]) == canonical([kind, stage, generation + index + 1]),
        "unconfirmed publication",
    )
    return row["trace"]


def _validate_packets(
    root, files, batch, mode, offset, size, prior, packet=_frozen_packet
):
    session = batch["session_id"]
    generation = batch["generation"]
    values = _values(session, offset, size)
    require(
        read_small(root / "expected.bin", limit=2000) == b"".join(values),
        "changed input",
    )
    app = files["received.bin"]
    rows = files["board.jsonl"].splitlines()
    require(
        len(app) == size * 21 and len(rows) == size, "incomplete or extra stream values"
    )
    orders = []
    last = 0
    for index, (value, line) in enumerate(zip(values, rows, strict=True)):
        row = strict_json(line)
        start = index * 21
        require(
            row["value"] == value.hex() and app[start : start + 20] == value,
            "wrong stream value or order",
        )
        order = app[start + 20 : start + 21]
        require(
            order
            in ((b"R", b"N") if mode in ("read-first", "publish-first") else (b"-",)),
            "unexpected callback order",
        )
        orders.append(order)
        markers = [f"received-{index}"]
        if mode == "read-first":
            markers.append(f"reading-{index}")
        if mode == "publish-first":
            markers.append(f"published-{index}")
        for marker in markers:
            require(
                read_small(root / marker, limit=64) == session.encode(),
                "foreign packet handoff",
            )
        require(
            type(row["started"]) is type(row["confirmed"]) is int
            and last <= row["started"] <= row["confirmed"],
            "invalid host times",
        )
        last = row["confirmed"]
        trace = packet(row, mode, generation, index)
        if mode == "indication":
            require(trace is None, "unexpected notification trace")
        else:
            require(
                isinstance(trace, list)
                and len(trace) == 4
                and all(type(t) is int for t in trace),
                "missing notification proof",
            )
            sequence, pdu, submitted, completed = trace
            require(
                0 < pdu <= sequence <= 0xFFFFFFFF and 0 <= submitted <= completed,
                "invalid notification proof",
            )
            if prior:
                require(
                    sequence == prior[0] + 1
                    and pdu == prior[1] + 1
                    and submitted >= prior[3],
                    "notification history drift",
                )
            prior = trace
    return prior, orders.count(b"R"), orders.count(b"N")


def validate(root, report, manifest, *, scope=SCOPE, validate_batch=_validate_batch):
    mode, slot, size, count = (
        report[key] for key in ("mode", "slot", "size", "batches")
    )
    plan = _plan(mode, slot, size, count)
    require(
        report["scope"] == scope
        and type(manifest["schema_version"]) is int
        and manifest["schema_version"] == 8,
        "wrong evidence scope or schema",
    )
    plan["scope"] = scope
    _hex(report["central_sha256"], "Apple test")
    _hex(report["host_manifest_sha256"], "host")
    require(
        _hex(report["image_sha256"], "image") == manifest["image_sha256"], "wrong build"
    )
    _, version, wheel = pinned_wheel()
    require(report["sdk"] == {"version": version, "sha256": wheel}, "unreviewed SDK")
    require(
        manifest["files"][f"nrfix-{version}-py3-none-any.whl"] == wheel,
        "host SDK drift",
    )
    profile = strict_json(
        _checked(
            _PROFILES / f"multifunction-rf-v2-{slot}.json", report["profile_sha256"]
        )
    )
    (expected_read,) = (
        bytes.fromhex(item["initial_value_hex"])
        for item in profile["services"][0]["characteristics"]
        if item["role"] == "read-only"
    )
    require(str(uuid.UUID(report["run_id"])) == report["run_id"], "invalid run ID")
    inputs = {k: v for k, v in report.items() if k != "receipts"}
    attempt = _checked(root / "attempt.json", report["attempt_sha256"])
    require(
        canonical(strict_json(attempt))
        == canonical({k: v for k, v in inputs.items() if k != "attempt_sha256"}),
        "attempt drift",
    )
    pins = report["receipts"]
    require(type(pins) is list and len(pins) == count, "missing batch")
    previous = None
    sessions = set()
    reads = notifications = 0
    for index, pin in enumerate(pins):
        directory = root / str(index)
        batch = strict_json(_checked(directory / "batch.json", pin))
        require(batch["attempt_sha256"] == report["attempt_sha256"], "foreign batch")
        require(
            _checked(directory / "expected-read", batch["files"]["expected-read"])
            == expected_read,
            "wrong read-only value",
        )
        require(batch["session_id"] not in sessions, "reused session")
        sessions.add(batch["session_id"])
        previous, a, b = validate_batch(
            directory, batch, mode, index * size, size, previous
        )
        reads += a
        notifications += b
    return plan | {
        "values": size * count,
        "read_arrived_first": reads,
        "notification_arrived_first": notifications,
    }


def run(args):
    from tests.peripherals.nrf52840.candidate_peer import opened
    from tools.rf.apple_watchdog import _test_binary

    plan = _plan(args.mode, args.slot, args.size, args.batches)
    root = args.output.absolute()
    root.mkdir(mode=0o700, parents=True, exist_ok=False)

    with _admit(args.source, args.pin, args.slot, "candidate") as (
        api,
        access,
        manifest,
        profile,
    ):
        binary = _test_binary(TESTS["gatt"][0])
        program = sha256_file(binary)
        attempt = plan | {
            "run_id": str(uuid.uuid4()),
            "host_manifest_sha256": args.pin,
            "central_sha256": program,
            "profile_sha256": profile,
            "image_sha256": manifest["image_sha256"],
            "sdk": runtime_identity(),
        }
        attempt_pin = publish_new_json(root / "attempt.json", attempt)
        pins = []
        previous = None
        for index in range(args.batches):
            directory = root / str(index)
            directory.mkdir(mode=0o700)
            require(sha256_file(binary) == program, "Apple binary changed")
            with opened(
                directory,
                args.slot,
                profile,
                manifest["image_sha256"],
                api,
                access,
                previous=previous[:3] if previous else None,
            ) as (peer, image):
                require(image == manifest["image_sha256"], "candidate image drift")
                offset = index * args.size
                facts = _batch(
                    directory,
                    peer,
                    binary,
                    args.mode,
                    _values(peer.session_id, offset, args.size),
                )
                require(peer.resumed() == {"before": 0, "after": 1}, "missing restart")
            require(sha256_file(binary) == program, "Apple binary changed")
            batch = facts | {
                "attempt_sha256": attempt_pin,
                "session_id": peer.session_id,
                "files": {name: sha256_file(directory / name) for name in _FILES},
            }
            previous, _, _ = _validate_batch(
                directory, batch, args.mode, offset, args.size, previous
            )
            pins.append(publish_new_json(directory / "batch.json", batch))
            print(f"Verified batch {index + 1}/{args.batches}", flush=True)
        report = attempt | {"attempt_sha256": attempt_pin, "receipts": pins}
        summary = validate(root, report, manifest)
        pin = publish_new_json(root / "passed.json", report)
        return summary | {"sha256": pin}


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    actions = parser.add_subparsers(dest="action", required=True)
    live = actions.add_parser("run", allow_abbrev=False)
    live.add_argument("source", type=Path)
    live.add_argument("--pin", required=True)
    live.add_argument("--slot", choices=("a", "b"), required=True)
    live.add_argument("--mode", choices=MODES, required=True)
    live.add_argument("--size", type=int, required=True)
    live.add_argument("--batches", type=int, default=1)
    live.add_argument("--output", type=Path, required=True)
    offline = actions.add_parser("verify", allow_abbrev=False)
    offline.add_argument("directory", type=Path)
    offline.add_argument("--pin", required=True)
    offline.add_argument("--host-manifest", type=Path, required=True)
    args = parser.parse_args()
    if args.action == "verify":
        report = strict_json(_checked(args.directory / "passed.json", args.pin))
        manifest = strict_json(
            _checked(args.host_manifest, report["host_manifest_sha256"])
        )
        summary = validate(args.directory, report, manifest)
    else:
        with rf_runtime():
            summary = run(args)
    print(json.dumps(summary, sort_keys=True))


if __name__ == "__main__":
    main()
