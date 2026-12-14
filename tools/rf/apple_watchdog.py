"""Drive the real Apple backend watchdog against one live, attested DK-A read."""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import time
import uuid
from builtins import BaseExceptionGroup
from contextlib import ExitStack
from pathlib import Path

from tests.peripherals.nrftest_fixture import fault_control as fault
from tests.peripherals.nrftest_fixture import fixture_session, resource_lease

from tests.peripherals.nrf52840 import multi_fixture
from tools.io import host_command
from tools.io.capture import publish_new_json
from tools.local_config import PROJECT_ROOT
from tools.rf.probe_fixture import Peer, prepare_peers, start_peer

TEST = "retires_a_link_whose_read_never_completes"


def _test_binary() -> Path:
    result = host_command.run(
        [
            "cargo",
            "test",
            "-p",
            "bleng-backend-apple",
            "--test",
            "rf_timeout",
            "--no-run",
            "--message-format=json",
        ],
        timeout=180,
        check=True,
    )
    binaries = []
    for line in result.stdout.splitlines():
        if line.startswith("{"):
            record = json.loads(line)
            if (
                record.get("reason") == "compiler-artifact"
                and record["target"]["name"] == "rf_timeout"
                and record.get("executable")
            ):
                binaries.append(Path(record["executable"]))
    if len(binaries) != 1 or not binaries[0].is_file():
        raise RuntimeError("expected the built rf_timeout test executable")
    return binaries[0]


def _remaining(deadline: float) -> float:
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError("Apple watchdog scene deadline exceeded")
    return remaining


def _wait_marker(
    root: Path, name: str, session_id: str, child: subprocess.Popen, deadline: float
) -> None:
    path = root / name
    while not path.is_file():
        if child.poll() is not None:
            raise RuntimeError(
                f"Apple test exited before {name}, see {root / 'host.log'}"
            )
        time.sleep(min(0.05, _remaining(deadline)))
    _remaining(deadline)
    if path.is_symlink() or path.read_text(encoding="ascii") != session_id:
        raise RuntimeError(f"foreign {name} handoff")
    _remaining(deadline)


def _signal(root: Path, name: str, session_id: str) -> None:
    temporary = root / (name + ".tmp")
    with temporary.open("x", encoding="ascii") as stream:
        stream.write(session_id)
    temporary.rename(root / name)


def _verify_ticket(
    hold: fault.ArmedHold, held: fault.Status, final: fault.Status
) -> None:
    for status in (held, final):
        if (
            status.ticket != hold.ticket
            or status.peer != hold.peer
            or status.ticket.operation is not fault.Operation.READ
            or status.request_opcode != 0x0A
            or status.before != hold.before
            or not status.flags & fault.StatusFlags.REQUEST_CAPTURED
            or status.flags
            & (
                fault.StatusFlags.COMMIT_OBSERVED
                | fault.StatusFlags.CALLBACK_INVOKED
                | fault.StatusFlags.INFRASTRUCTURE_FAILED
            )
        ):
            raise RuntimeError("watchdog read no longer matches its captured ticket")
    if held.phase is not fault.Phase.HELD or held.remaining.hold_ms <= 30_000:
        raise RuntimeError("read was not held with enough time for the native watchdog")
    if (
        not fault.cleanup_ready(final)
        or final.winner is not fault.Winner.DISCONNECT
        or final.outcome is not fault.Outcome.DISCONNECTED_UNCOMMITTED
    ):
        raise RuntimeError(
            "watchdog requires a clean disconnect, without commit or firmware expiry"
        )


def _drive(peer: Peer, root: Path, child: subprocess.Popen, deadline: float) -> dict:
    fixture = peer.fixture
    session_id = peer.target.session_id
    _wait_marker(root, "discovered", session_id, child, deadline)
    peer.check()
    hold = fixture.arm_read_hold(
        "read-write", deadline=min(deadline, time.monotonic() + 5)
    )
    publish_new_json(root / "ticket.json", fault.ticket_document(hold.ticket))
    _signal(root, "armed", session_id)
    fixture.require_hold_held(hold, deadline=min(deadline, time.monotonic() + 8))
    held = fixture.hold_status(hold, deadline=deadline)
    publish_new_json(root / "held.json", fault.status_document(held))
    _signal(root, "held", session_id)
    # A disconnected ticket is retained on the same boot. Never issue RESOLVE
    # during the watchdog interval or count firmware expiry as a native timeout.
    _wait_marker(
        root, "disconnected", session_id, child, min(deadline, time.monotonic() + 42)
    )
    finish = min(deadline, time.monotonic() + 7)
    while True:
        final = fixture.hold_status(hold, deadline=finish)
        if fault.cleanup_ready(final) or final.phase is fault.Phase.QUARANTINED:
            break
        if time.monotonic() >= finish:
            raise TimeoutError("read did not retire after native timeout")
        time.sleep(0.05)
    publish_new_json(root / "retired.json", fault.status_document(final))
    _verify_ticket(hold, held, final)
    peer.check()
    _remaining(deadline)
    _signal(root, "retired", session_id)
    _wait_marker(
        root, "disposed", session_id, child, min(deadline, time.monotonic() + 6)
    )
    return {
        "session_id": session_id,
        "winner": final.winner.name,
        "outcome": final.outcome.name,
    }


def _run_test(
    peer: Peer, root: Path, binary: Path, deadline: float, policy: str
) -> dict:
    profile = fixture_session.load_session_profile(
        peer.target.contract, peer.target.profile_path
    )
    env = {
        **os.environ,
        "BLENG_RF_COORDINATION": str(root),
        "BLENG_RF_WATCHDOG": policy,
        "BLENG_RF_SESSION": peer.target.session_id,
        "BLENG_RF_SERVICE": profile.service_uuid,
        "BLENG_RF_CHARACTERISTIC": profile.characteristic_for_role("read-write").uuid,
    }
    child = host_command.start(
        [str(binary), "--ignored", "--exact", TEST, "--nocapture"], env=env
    )
    try:
        result = _drive(peer, root, child, deadline)
        output, _ = child.communicate(timeout=min(5, _remaining(deadline)))
        _remaining(deadline)
    except BaseException as primary:
        try:
            host_command.stop(child)
            output, _ = child.communicate(timeout=5)
            (root / "host.log").write_bytes(output)
        except BaseException as cleanup:  # noqa: BLE001 - preserve both failures
            raise BaseExceptionGroup(
                "watchdog and host cleanup failed", [primary, cleanup]
            ) from None
        raise
    (root / "host.log").write_bytes(output)
    elapsed = re.findall(rb"watchdog_elapsed_ms=(\d+)", output)
    budget = re.findall(rb"watchdog_budget_ms=(\d+)", output)
    if child.returncode or len(elapsed) != 1 or len(budget) != 1:
        raise RuntimeError(f"Apple watchdog test failed, see {root / 'host.log'}")
    result.update(
        policy=policy,
        watchdog_budget_ms=int(budget[0]),
        watchdog_elapsed_ms=int(elapsed[0]),
    )
    return result


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("policy", choices=("production", "control"))
    policy = parser.parse_args().policy
    binary = _test_binary()
    (board,) = multi_fixture.load_devices(names=("dk_a",))
    multi_fixture.validate_device_mappings((board,))
    identity = resource_lease.canonical_identity("jlink", board.probe_serial)
    root = PROJECT_ROOT / ".work/desktop-radio" / f"watchdog-{uuid.uuid4()}"
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    print(f"watchdog policy={policy} evidence={root}", flush=True)
    publish_new_json(root / "attempt.json", {"policy": policy})
    with ExitStack() as stack:
        target, lease = prepare_peers(stack, root, {"a": identity})["a"]
        deadline = time.monotonic() + 155
        peer = start_peer(
            target,
            lease,
            min(deadline, time.monotonic() + 40),
            lambda: lease.require("jlink", board.probe_serial),
        )
        try:
            result = _run_test(peer, root, binary, deadline, policy)
        except BaseException as primary:
            try:
                peer.close(root / "close.json")
            except BaseException as cleanup:  # noqa: BLE001 - preserve both failures
                raise BaseExceptionGroup(
                    "watchdog and fixture cleanup failed", [primary, cleanup]
                ) from None
            raise
        peer.close(root / "close.json")
    publish_new_json(root / "passed.json", result)
    print(
        f"Apple {policy} watchdog passed in {result['watchdog_elapsed_ms']} ms, ticket retired and DK-A released"
    )


if __name__ == "__main__":
    main()
