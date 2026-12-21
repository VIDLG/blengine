"""Run and verify the shared Apple stream scenes with a pinned native DK owner."""

from __future__ import annotations

import argparse
import json
import sys
import tempfile
import time
import uuid
from functools import partial
from pathlib import Path

from tools.fixture_runtime import rf_runtime
from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.io.evidence_io import require, strict_json
from tools.rf import candidate_stream as stream
from tools.rf import native_apple as native
from tools.rf import native_compare
from tools.rf.candidate_compare import _check_facts, _checked, _receipt
from tools.rf.candidate_replay import _hex, _match

SCOPE = "nrfix-native-apple-stream-v1"
_FILES = tuple(name for name in stream._FILES if name != "binding.json")


class _Publisher:
    def __init__(self, peer, role, deadline):
        self.peer = peer
        self.role = role
        self.deadline = min(deadline, time.monotonic() + native._SECONDS)
        native.expect_connected(peer._receive(self.deadline))

    @property
    def generation(self):
        return self.peer.generation

    def publish(self, index, value, submitted):
        progress = {}

        def signal():
            progress["submitted"] = time.monotonic_ns()
            submitted()

        receipt = self.peer.publish_value(
            self.role,
            self.deadline,
            value,
            submitted=signal if submitted is not None else None,
        )
        return {"receipt": receipt, "confirmed": time.monotonic_ns()} | progress

    def finish(self, count):
        require(len(self.peer.publications) == count, "missing native publications")

    def store(self, value):
        return self.peer.publish_value(self.role, self.deadline, value, store_only=True)


def _validate_batch(
    root, batch, mode, offset, size, previous, *, inputs, seen, binding=None
):
    require(not (root / "failed.json").exists(), "failed native batch")
    files = {name: _checked(root / name, batch["files"][name]) for name in _FILES}
    session = batch["session_id"]
    require(
        str(uuid.UUID(session)) == session and uuid.UUID(session).int, "invalid session"
    )
    generation = native._uint(batch["generation"], 1, 0xFFFFFFFF - size - 1)
    stream._central(root, files, session)
    role = "indications" if mode == "indication" else "updates"
    publications = []

    def packet(row, mode, generation, index):
        receipt = row["receipt"]
        native._publication(receipt, generation, index + 1, role, row["value"])
        if mode == "publish-first":
            native._uint(row["submitted"], row["started"], row["confirmed"])
        else:
            require("submitted" not in row, "unexpected submission handoff")
        publications.append(receipt)
        if mode == "indication":
            return None
        tx = receipt["transmission"]
        return [
            tx[k] for k in ("observation", "pdu_sequence", "pdu_ms", "completed_ms")
        ]

    prior, reads, notifications = stream._validate_packets(
        root,
        files,
        batch,
        mode,
        offset,
        size,
        previous[1] if previous else None,
        packet,
    )
    native._publication(
        batch["stored"],
        generation,
        size + 1,
        role,
        (uuid.UUID(session).bytes + b"\xff" * 4).hex(),
        store_only=True,
    )
    publications.append(batch["stored"])
    for item in publications:
        pin = item["status_sha256"]
        require(pin not in seen, "reused publication receipt")
        seen.add(pin)
    close = strict_json(files["close.json"])
    opening = inputs["opening_snapshot_sha256"]
    if previous:
        last = previous[0]
        opening = last["snapshot_sha256"]
        require(
            generation == last["generation"]
            and close["disconnects"] == last["disconnects"] + 1
            and close["records"]
            == last["records"] + (0 if mode == "indication" else size),
            "native stream continuity lost",
        )
    expected = inputs | {"opening_snapshot_sha256": opening}
    _match(close, native._inspection(close, expected, generation, publications))
    if binding is not None:
        require(session != binding["session_id"], "reused reference session")
        native_compare.check_binding(binding, close["advertising"]["connection"])
    require(close["snapshot_sha256"] != opening, "reused idle snapshot")
    return (close, prior), reads, notifications


def validate(root, report, host, manifest, *, binding=None):
    require(not (root / "failed.json").exists(), "failed native stream")
    _hex(report["opening_snapshot_sha256"], "opening snapshot")
    require(
        report["candidate_manifest_sha256"] == host["artifact_sha256"]
        and report["profile_bin_sha256"]
        == host["files"]["profile.bin"]
        == manifest["profile_bin_sha256"],
        "foreign projection",
    )
    check = partial(_validate_batch, inputs=report, seen=set(), binding=binding)
    summary = stream.validate(root, report, host, scope=SCOPE, validate_batch=check)
    return summary | {"binding_verified": binding is not None}


def verify(args):
    report = strict_json(_checked(args.directory / "passed.json", args.pin))
    profile = native_compare._inputs(
        report, args.source, args.binary, args.manifest, args.central
    )
    binding = None
    if args.binding:
        reference, pin = args.binding
        python, binding = _receipt(Path(reference), pin, "candidate")
        for key in (
            "slot",
            "image_sha256",
            "profile_sha256",
            "host_manifest_sha256",
            "sdk",
        ):
            _match(report[key], python[key])
        _check_facts(python, profile)
    host = strict_json(
        _checked(args.source / "manifest.json", report["host_manifest_sha256"])
    )
    manifest = strict_json(_checked(args.manifest, report["candidate_manifest_sha256"]))
    return validate(args.directory, report, host, manifest, binding=binding)


def _run(args, directory):
    from tools.rf.apple_watchdog import _test_binary

    plan = stream._plan(args.mode, args.slot, args.size, args.batches)
    snapshot = _hex(args.snapshot, "opening snapshot")
    program, manifest, inputs = native._stage_inputs(args, directory)
    host = strict_json(_checked(directory / "manifest.json", args.pin))
    build = strict_json(_checked(manifest, inputs["candidate_manifest_sha256"]))
    projection = host["files"]["profile.bin"]
    require(build["profile_bin_sha256"] == projection, "foreign projection")
    binary = _test_binary(stream.TESTS["gatt"][0])
    attempt = (
        plan
        | inputs
        | {
            "scope": SCOPE,
            "run_id": str(uuid.uuid4()),
            "central_sha256": sha256_file(binary),
            "opening_snapshot_sha256": snapshot,
            "profile_bin_sha256": projection,
        }
    )
    root = args.output
    attempt_pin = publish_new_json(root / "attempt.json", attempt)
    board, _, profile = native._device(inputs)

    def check_inputs():
        require(
            sha256_file(binary) == attempt["central_sha256"]
            and sha256_file(program) == attempt["native_sha256"]
            and sha256_file(manifest) == attempt["candidate_manifest_sha256"]
            and sha256_file(directory / "profile.bin") == projection,
            "stream artifact changed",
        )

    pins = []
    seen = set()
    previous = None
    for index in range(args.batches):
        batch_dir = root / str(index)
        batch_dir.mkdir(mode=0o700)
        check_inputs()
        session = str(uuid.uuid4())
        offset = index * args.size
        values = stream._values(session, offset, args.size)
        with native._native(
            program,
            board,
            manifest,
            inputs["candidate_manifest_sha256"],
            snapshot=snapshot,
        ) as child:
            peer = native.NativePeer(child, profile, session, scene="stream")
            facts = stream._batch(
                batch_dir, peer, binary, args.mode, values, publisher=_Publisher
            )
            close = peer.finish_session(attempt | {"opening_snapshot_sha256": snapshot})
        check_inputs()
        publish_new_json(batch_dir / "close.json", close)
        batch = facts | {
            "session_id": session,
            "attempt_sha256": attempt_pin,
            "files": {name: sha256_file(batch_dir / name) for name in _FILES},
        }
        previous, _, _ = _validate_batch(
            batch_dir,
            batch,
            args.mode,
            offset,
            args.size,
            previous,
            inputs=attempt,
            seen=seen,
        )
        snapshot = close["snapshot_sha256"]
        pins.append(publish_new_json(batch_dir / "batch.json", batch))
        print(f"Verified native batch {index + 1}/{args.batches}", flush=True)
    report = attempt | {"attempt_sha256": attempt_pin, "receipts": pins}
    summary = validate(root, report, host, build)
    return summary | {
        "sha256": publish_new_json(root / "passed.json", report),
        "snapshot_sha256": snapshot,
    }


def run(args):
    args.output = args.output.absolute()
    args.output.mkdir(mode=0o700, parents=True, exist_ok=False)
    try:
        with tempfile.TemporaryDirectory() as tmp:
            return _run(args, Path(tmp).resolve())
    except BaseException as error:
        publish_new_json(args.output / "failed.json", {"errors": native._errors(error)})
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    actions = parser.add_subparsers(dest="action", required=True)
    live = actions.add_parser("run", allow_abbrev=False)
    live.add_argument("source", type=Path)
    live.add_argument("--pin", required=True)
    live.add_argument("--native", nargs=2, required=True, metavar=("FILE", "SHA256"))
    live.add_argument(
        "--candidate-manifest", nargs=2, required=True, metavar=("FILE", "SHA256")
    )
    live.add_argument("--snapshot", required=True)
    live.add_argument("--slot", required=True, choices=("a", "b"))
    live.add_argument("--mode", required=True, choices=stream.MODES)
    live.add_argument("--size", type=int, required=True)
    live.add_argument("--batches", type=int, default=1)
    live.add_argument("--output", type=Path, required=True)
    offline = actions.add_parser("verify", allow_abbrev=False)
    offline.add_argument("directory", type=Path)
    offline.add_argument("--pin", required=True)
    offline.add_argument(
        "--binding",
        nargs=2,
        metavar=("PYTHON_RUN", "PASS_PIN"),
        help="verify every connection against a same-boot Python candidate receipt",
    )
    for key in ("source", "manifest", "binary", "central"):
        offline.add_argument("--" + key, type=Path, required=True)
    args = parser.parse_args()
    if args.action == "verify":
        result = verify(args)
    else:
        if sys.platform != "darwin":
            parser.error("macOS required")
        try:
            with rf_runtime():
                result = run(args)
        except BaseException as error:  # noqa: BLE001 - keep USB and child arguments private
            raise SystemExit(
                f"Native Apple stream failed ({native._errors(error)})"
            ) from None
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
