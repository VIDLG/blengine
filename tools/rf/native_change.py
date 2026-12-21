"""Exercise Service Changed with an Apple Central and a single native nrfix owner."""

from __future__ import annotations

import argparse
import json
import sys
import tempfile
import time
import uuid
from pathlib import Path

from tools.fixture_runtime import rf_runtime
from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.io.evidence_io import read_small, require, strict_json
from tools.rf import candidate_apple, candidate_replay, native_compare
from tools.rf import native_apple as native
from tools.rf.candidate_compare import _checked, _initial_read, _receipt
from tools.rf.candidate_replay import _hex, _match

SCOPE = "nrfix-native-apple-service-changed-v1"
STEPS = ("change-add", "change-remove")
TEST = candidate_apple.TESTS["gatt"][1]


def _layout(handles, att_uuid):
    _match(handles, list(candidate_replay.SERVICE_CHANGED_HANDLES))
    _match(att_uuid, candidate_replay.EXTRA_SERVICE_UUID_ATT)
    return {
        "handles": handles,
        "service_uuid": str(uuid.UUID(bytes=bytes.fromhex(att_uuid)[::-1])),
    }


def _discover(source, inputs):
    # CoreBluetooth hides the numeric ATT handles. Discover them on the
    # authenticated matching simulator before opening the physical owner.
    replay = candidate_replay.replay(
        source,
        pin=inputs["host_manifest_sha256"],
        slot=inputs["slot"],
        protocol="candidate",
    )
    change = replay["service_changed"]
    for key in ("image_sha256", "profile_sha256"):
        _match(change[key], inputs[key])
    return _layout(change["sc"], change["changes"][0][5][12:])


def _change(receipt, handle, generation, sequence):
    _match(
        receipt,
        {
            "sequence": sequence,
            "generation": generation,
            "database_before": generation + sequence - 1,
            "database_after": generation + sequence,
            "handle": handle,
            "present": sequence == 1,
            "status_sha256": _hex(receipt["status_sha256"], "service change status"),
        },
    )


def _drive(peer, root, child, deadline, handle):
    from tools.rf.apple_watchdog import _signal, _wait_marker

    def wait(name):
        _wait_marker(root, name, peer.session_id, child, deadline)

    native.expect_connected(peer._receive(deadline))
    for sequence, step in enumerate(STEPS, 1):
        wait(step)
        end = min(deadline, time.monotonic() + 7)
        peer._send(
            {"op": "change-service", "handle": handle, "present": sequence == 1}, end
        )
        receipt = peer._receipt("service-changed", end)
        if sequence == 1:
            peer.generation = native._uint(receipt["generation"], 1, 0xFFFFFFFF - 2)
        _change(receipt, handle, peer.generation, sequence)
        peer.publications.append(receipt)
        publish_new_json(root / f"{step}.json", receipt)
        _signal(root, step + "-confirmed", peer.session_id)
        wait(step + "-verified")
    wait("disposed")
    return peer.publications


def validate(root, report, profile, binding=None):
    require(
        report["scope"] == SCOPE and not (root / "failed.json").exists(),
        "invalid Service Changed run",
    )
    session = report["session_id"]
    require(
        str(uuid.UUID(session)) == session and uuid.UUID(session).int, "invalid session"
    )
    inputs = strict_json(_checked(root / "attempt.json", report["attempt_sha256"]))
    _match(
        inputs,
        {
            k: v
            for k, v in report.items()
            if k not in ("attempt_sha256", "changes", "log_sha256", "close_sha256")
        },
    )
    _hex(inputs["opening_snapshot_sha256"], "opening snapshot")
    _match(
        inputs["layout"],
        _layout(
            list(candidate_replay.SERVICE_CHANGED_HANDLES),
            candidate_replay.EXTRA_SERVICE_UUID_ATT,
        ),
    )
    require(
        read_small(root / "expected-read") == bytes.fromhex(_initial_read(profile)),
        "unexpected read input",
    )
    log = _checked(root / "host.log", report["log_sha256"])
    require(
        log.splitlines().count(f"test {TEST} ... ok".encode()) == 1
        and b"test result: ok. 1 passed" in log,
        "Apple test failed",
    )
    changes = report["changes"]
    require(isinstance(changes, list) and len(changes) == 2, "missing service changes")
    generation = native._uint(changes[0]["generation"], 1, 0xFFFFFFFF - 2)
    for i, step in enumerate(STEPS, 1):
        _change(changes[i - 1], inputs["layout"]["handles"][0], generation, i)
        _match(strict_json(read_small(root / f"{step}.json")), changes[i - 1])
        for suffix in ("", "-confirmed", "-verified"):
            require(
                read_small(root / (step + suffix), limit=64) == session.encode(),
                "foreign handoff",
            )
    require(
        read_small(root / "disposed", limit=64) == session.encode(), "missing disposal"
    )
    native._distinct(changes)
    close = strict_json(_checked(root / "close.json", report["close_sha256"]))
    _match(close, native._inspection(close, inputs, generation, changes))
    require(
        close["snapshot_sha256"] != inputs["opening_snapshot_sha256"],
        "unchanged snapshot",
    )
    if binding is not None:
        require(binding["session_id"] != session, "reused reference session")
        native_compare.check_binding(binding, close["advertising"]["connection"])
    return {
        "scope": SCOPE,
        "generation": generation,
        "closed": close["generation"],
        "snapshot_sha256": close["snapshot_sha256"],
        "binding_verified": binding is not None,
    }


def _run(args, copied):
    program, manifest, inputs = native._stage_inputs(args, copied)
    central = Path(args.central[0]).resolve(strict=True)
    pin = _hex(args.central[1], "Central")
    projection = sha256_file(copied / "profile.bin")
    require(
        projection
        == strict_json(_checked(manifest, inputs["candidate_manifest_sha256"]))[
            "profile_bin_sha256"
        ],
        "wrong projection",
    )
    layout = _discover(args.source, inputs)
    inputs |= {
        "scope": SCOPE,
        "session_id": str(uuid.uuid4()),
        "layout": layout,
        "opening_snapshot_sha256": _hex(args.snapshot, "opening snapshot"),
        "central_sha256": pin,
        "profile_bin_sha256": projection,
    }
    root = args.output
    attempt = publish_new_json(root / "attempt.json", inputs)
    board, raw, profile = native._device(inputs)
    require(sha256_file(central) == pin, "wrong Apple executable")
    with native._native(
        program,
        board,
        manifest,
        inputs["candidate_manifest_sha256"],
        snapshot=args.snapshot,
    ) as child:
        peer = native.NativePeer(
            child, profile, inputs["session_id"], scene="service-changed"
        )
        deadline = time.monotonic() + native._SECONDS
        changes = candidate_apple.run_central(
            peer,
            central,
            root,
            TEST,
            lambda peer, root, child, end: _drive(
                peer, root, child, min(deadline, end), layout["handles"][0]
            ),
            extra_env={"BLENG_RF_CHANGE_UUID": layout["service_uuid"]},
        )
        close = peer.finish_session(inputs)
    require(
        sha256_file(central) == pin
        and sha256_file(program) == inputs["native_sha256"]
        and sha256_file(manifest) == inputs["candidate_manifest_sha256"]
        and sha256_file(copied / "profile.bin") == projection,
        "changed input",
    )
    report = inputs | {
        "changes": changes,
        "attempt_sha256": attempt,
        "close_sha256": publish_new_json(root / "close.json", close),
        "log_sha256": sha256_file(root / "host.log"),
    }
    result = validate(root, report, strict_json(raw))
    return result | {"sha256": publish_new_json(root / "passed.json", report)}


def run(args):
    args.output = args.output.absolute()
    args.output.mkdir(mode=0o700, parents=True, exist_ok=False)
    try:
        with tempfile.TemporaryDirectory() as tmp:
            return _run(args, Path(tmp).resolve())
    except BaseException as error:
        publish_new_json(args.output / "failed.json", {"errors": native._errors(error)})
        raise


def verify(args):
    report = strict_json(_checked(args.directory / "passed.json", args.pin))
    profile = native_compare._inputs(
        report, args.source, args.binary, args.manifest, args.central
    )
    manifest = strict_json(_checked(args.manifest, report["candidate_manifest_sha256"]))
    require(
        report["profile_bin_sha256"]
        == manifest["profile_bin_sha256"]
        == sha256_file(args.source / "profile.bin"),
        "wrong projection",
    )
    binding = None
    if args.binding:
        previous, binding = _receipt(
            Path(args.binding[0]), args.binding[1], "candidate"
        )
        for key in (
            "image_sha256",
            "profile_sha256",
            "host_manifest_sha256",
            "slot",
            "sdk",
        ):
            _match(previous[key], report[key])
    return validate(args.directory, report, profile, binding)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    actions = parser.add_subparsers(dest="action", required=True)
    live = actions.add_parser("run", allow_abbrev=False)
    live.add_argument("source", type=Path)
    live.add_argument("--pin", required=True)
    live.add_argument("--slot", choices=("a", "b"), required=True)
    for key in ("native", "candidate-manifest", "central"):
        live.add_argument(
            "--" + key, nargs=2, required=True, metavar=("FILE", "SHA256")
        )
    live.add_argument("--snapshot", required=True)
    live.add_argument("--output", type=Path, required=True)
    offline = actions.add_parser("verify", allow_abbrev=False)
    offline.add_argument("directory", type=Path)
    offline.add_argument("--pin", required=True)
    offline.add_argument("--binding", nargs=2, metavar=("PYTHON_RUN", "PASS_PIN"))
    for key in ("source", "binary", "manifest", "central"):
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
        except BaseException as error:  # noqa: BLE001 - protect USB and process arguments
            raise SystemExit(
                f"Native Service Changed failed ({native._errors(error)})"
            ) from None
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
