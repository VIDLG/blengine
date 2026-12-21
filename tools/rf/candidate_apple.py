"""Compare one Apple RF scene on an explicitly selected, already installed DK.

This test entry point never installs an image or switches protocols automatically.
"""

from __future__ import annotations

import argparse
import importlib
import os
import sys
import tempfile
import time
from builtins import BaseExceptionGroup
from contextlib import contextmanager
from pathlib import Path

from tools.fixture_runtime import rf_runtime, runtime_identity
from tools.io import host_command
from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.io.evidence_io import require
from tools.rf import candidate_replay

REJECT_WRITE = bytes.fromhex("530c")
TESTS = {
    "gatt": ("rf_gatt", "drives_the_multifunction_fixture"),
    "cancellation": ("rf_timeout", "cancels_only_the_queued_read"),
}


@contextmanager
def _admit(source: Path, pin: str, slot: str, protocol: str):
    candidate_replay._hex(pin, "pin")
    require(
        slot in ("a", "b") and protocol in ("candidate", "zephyr-v2"),
        "explicit slot and protocol required",
    )
    names = ("dk_access", "host", "candidate_wire")
    require(
        not any(name in sys.modules for name in names), "preloaded candidate modules"
    )
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        manifest, sdk, version = candidate_replay._stage(source, root, pin)
        require(
            manifest.get("schema_version") == 8, "expected schema 8 host with DK access"
        )
        _, _, profile_sha = candidate_replay._profile_values(root, slot, sdk, version)
        require(
            runtime_identity()["sha256"]
            == manifest["files"][f"{sdk}-{version}-py3-none-any.whl"],
            "SDK drift",
        )
        sys.path.insert(0, str(root))
        try:
            access = importlib.import_module("dk_access")
            api = importlib.import_module("host") if protocol == "candidate" else None
            for name in names if api is not None else ("dk_access",):
                require(
                    Path(sys.modules[name].__file__) == root / f"{name}.py",
                    "unexpected host import",
                )
            yield api, access, manifest, profile_sha
        finally:
            sys.path.remove(str(root))
            for name in names:
                sys.modules.pop(name, None)


def _drive(peer, scene, root, child, deadline):
    from nrfix.btp import fault

    from tools.rf.apple_watchdog import _remaining, _signal, _wait_marker

    session = peer.session_id
    facts = {}

    def wait(name):
        _wait_marker(root, name, session, child, deadline)

    def send(name):
        _remaining(deadline)
        _signal(root, name, session)

    def hold(step, op, role, before, request=b""):
        wait(step)
        limit = min(deadline, time.monotonic() + 7)
        ticket = peer.arm(op, role, before, request, limit)
        send(step + "-armed" if step != "discovered" else "armed")
        peer.held(ticket, limit)
        release = step == "discovered"
        if release:
            send("held")
            wait("cancelled")
        receipt = peer.finish(ticket, not release, min(deadline, time.monotonic() + 7))
        if not release:
            wait(step + "-rejected")
        facts[step] = {
            "role": role,
            "before": before.hex(),
            "request": request.hex(),
            ("ticket_sha256" if release else "status_sha256"): receipt,
        }

    expected = peer.profile.characteristic_for_role("read-only").initial_value
    if scene == "cancellation":
        hold("discovered", fault.Operation.READ, "read-only", expected)
    else:
        hold(
            "reject-write",
            fault.Operation.RESPONSE_WRITE,
            "read-write",
            b"\x5a",
            REJECT_WRITE,
        )
        hold("reject-read", fault.Operation.READ, "read-only", expected)
        hold("reject-enable", fault.Operation.CCC_WRITE, "updates", b"\0\0", b"\1\0")
        wait("subscription-enabled")
        facts["notification"] = peer.publish("updates", deadline)
        send("value-applied")
        hold("reject-disable", fault.Operation.CCC_WRITE, "updates", b"\1\0", b"\0\0")
        wait("indication-enabled")
        facts["indication"] = peer.publish("indications", deadline)
        send("indication-applied")
    wait("disposed")
    return facts


def run_central(peer, binary, root, test, drive, *, extra_env=None):
    """Drive one Rust Apple test with the leased peer and retain its original log."""
    from tools.rf.apple_watchdog import _remaining

    profile = peer.profile
    role = profile.characteristic_for_role
    (root / "expected-read").write_bytes(role("read-only").initial_value)
    (root / "expected-notification").write_bytes(profile.notification_value)
    env = {
        **{
            key: value
            for key, value in os.environ.items()
            if key
            not in (
                "BLENG_RF_STREAM",
                "BLENG_RF_CHANGE_UUID",
                "BLENG_RF_HELD_TARGET",
                "BLENG_RF_READ_ONCE",
                "BLENG_RF_WAIT_OWNER_EXIT",
                "BLENG_RF_WAIT_EXPIRY",
            )
        },
        **(extra_env or {}),
        "BLENG_RF_COORDINATION": str(root),
        "BLENG_RF_SESSION": peer.session_id,
        "BLENG_RF_WATCHDOG": "production",
        "BLENG_RF_PARITY": "1",
        "BLENG_RF_NAME": profile.local_name,
        "BLENG_RF_SERVICE": profile.service_uuid,
        "BLENG_RF_CHARACTERISTIC": role("read-only").uuid,
        **{
            "BLENG_RF_" + item.role.upper().replace("-", "_"): item.uuid
            for item in profile.characteristics
        },
    }
    if env.get("BLENG_RF_HELD_TARGET") == "commit-write":
        require(
            test == TESTS["gatt"][1]
            and not {"BLENG_RF_STREAM", "BLENG_RF_CHANGE_UUID", "BLENG_RF_READ_ONCE"}
            & env.keys(),
            "commit-write requires the dedicated GATT path",
        )
        # The coordinator freezes both sides of the mutation before Central starts.
        for name in ("expected-before", "requested-write"):
            path = root / name
            require(
                path.is_file() and not path.is_symlink(), "missing frozen write input"
            )
    else:
        (root / "requested-write").write_bytes(REJECT_WRITE)
    budget = 145 if env.get("BLENG_RF_WAIT_EXPIRY") == "1" else 90
    deadline = time.monotonic() + budget
    child = host_command.start(
        [str(binary), "--ignored", "--exact", test, "--nocapture"], env=env
    )
    try:
        facts = drive(peer, root, child, deadline)
        output, _ = child.communicate(timeout=min(5, _remaining(deadline)))
    except BaseException as primary:
        try:
            host_command.stop(child)
            output, _ = child.communicate(timeout=5)
            (root / "host.log").write_bytes(output)
        except BaseException as cleanup:  # noqa: BLE001 - retain both failures
            raise BaseExceptionGroup(
                "comparison and Central cleanup failed", [primary, cleanup]
            ) from None
        raise
    (root / "host.log").write_bytes(output)
    require(
        child.returncode == 0 and b"test result: ok. 1 passed" in output,
        "Apple test failed",
    )
    return facts


def run(args):
    from tests.peripherals.nrf52840.candidate_peer import opened
    from tools.rf.apple_watchdog import _test_binary

    root = args.output.absolute()
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    attempt = {
        "scope": "nrfix-apple-comparison",
        "protocol": args.protocol,
        "slot": args.slot,
        "scene": args.scene,
        "host_manifest_sha256": args.pin,
    }
    publish_new_json(root / "attempt.json", attempt)
    with _admit(args.source, args.pin, args.slot, args.protocol) as (
        api,
        access,
        manifest,
        profile_sha,
    ):
        binary = _test_binary(TESTS[args.scene][0])
        digest = sha256_file(binary)
        with opened(
            root, args.slot, profile_sha, manifest["image_sha256"], api, access
        ) as (
            peer,
            image_sha,
        ):
            facts = run_central(
                peer,
                binary,
                root,
                TESTS[args.scene][1],
                lambda peer, root, child, deadline: _drive(
                    peer, args.scene, root, child, deadline
                ),
            )
            resume = peer.resumed()
        require(sha256_file(binary) == digest, "Apple binary changed during run")
        receipt = {
            **attempt,
            "central_sha256": digest,
            "profile_sha256": profile_sha,
            "image_sha256": image_sha,
            "session_id": peer.session_id,
            "facts": facts,
            "resume": resume,
            "binding_sha256": sha256_file(root / "binding.json"),
            "close_sha256": sha256_file(root / "close.json"),
            "log_sha256": sha256_file(root / "host.log"),
            "sdk": runtime_identity(),
        }
    publish_new_json(root / "passed.json", receipt)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("source", type=Path)
    parser.add_argument("--pin", required=True)
    parser.add_argument("--slot", choices=("a", "b"), required=True)
    parser.add_argument("--protocol", choices=("candidate", "zephyr-v2"), required=True)
    parser.add_argument("--scene", choices=TESTS, required=True)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    with rf_runtime():
        run(args)
    print(f"PASS {args.slot} {args.protocol} {args.scene} {args.output}")


if __name__ == "__main__":
    main()
