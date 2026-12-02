"""One declared peer-side read hold for the desktop lane.

The backend's GATT watchdog exists for a callback that never arrives — not for a peer that is
merely slow. This fixture mode creates that condition on the air: it binds one ARM to the live
peer, parks the Central's next read inside the firmware's single non-blocking ATT slot, and never
resolves it. The Central's own watchdog then retires the link, the peer observes the detach, and
this process publishes what the peer itself saw.

The firmware caps a held operation (20 s), so a lane that wants to watch the *backend* expire must
construct the backend with a shorter watchdog (`AppleBackend::with_io_timeout`). Production keeps
its 30 s and therefore always sees the peer's own answer first.

Like the write-refusal executor, the scene declares the target in a control document before the
fixture starts: the role is a fact the host states, not one this process guesses.
"""

from __future__ import annotations

import json
import os
import time
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING, Any

from .cancellation_control import require_multifunction, write_document
from .fault_control import FaultController, FaultWireError, status_document

if TYPE_CHECKING:  # pragma: no cover - typing only, avoids a runtime import cycle
    from .direct_fixture import ArmedHold, DirectFixture

SCENARIO = "desktop-read-hold"
MODE = SCENARIO
SCHEMA_VERSION = 1
CONTROL_NAME = "desktop-read-hold-control.json"
RECEIPT_NAME = "desktop-read-hold-receipt.json"

# The markers a host waits on. They are files rather than a poll of this receipt so a Central in
# another language (the Rust test binary) can state the same fact without parsing JSON.
ARMED_MARKER = "read-hold-armed"
HELD_MARKER = "read-hold-held"
DROPPED_MARKER = "read-hold-dropped"

ROLES = ("read-write",)
OPERATIONS = ("read",)
# The operation the engine must be able to park, and the cap this lane's argument depends on: the
# firmware's 20 s hold is shorter than the production 30 s watchdog, which is why a lane that wants
# to watch the backend expire must construct it with a shorter budget. A future image that moved
# either fact fails here instead of silently changing what the test proves.
REQUIRED_CAPABILITIES = frozenset(
    {"att-read-fault-v2", "att-fault-hold-timeout-20000"}
)

POLL_SECONDS = 0.05
CONNECT_SECONDS = 90.0
# The firmware captures a dispatched read immediately; a capture that takes longer is a scene
# failure, not a slow peer.
HELD_SECONDS = 20.0
# A retired link is reported by the controller as a detach. Both bounds are generous because the
# backend watchdog is the thing under test, not this wait.
DROP_SECONDS = 60.0


@dataclass(frozen=True)
class Control:
    """What the fixture must hold, declared by the host before the fixture starts."""

    role: str


def _require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def load_control(coordination_path: Path) -> Control:
    """Read and strictly validate the declared hold; a typo fails before anything is ARM'd."""
    path = coordination_path / CONTROL_NAME
    try:
        document = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError as error:
        raise ValueError(f"{MODE} requires the control document {path}") from error
    except json.JSONDecodeError as error:
        raise ValueError(f"malformed {MODE} control document: {error}") from error
    _require(type(document) is dict, f"{MODE} control must be a JSON object")
    _require(
        set(document) == {"schema_version", "scenario", "operation", "role"},
        f"{MODE} control has unexpected fields",
    )
    _require(
        type(document["schema_version"]) is int
        and document["schema_version"] == SCHEMA_VERSION,
        f"{MODE} control schema_version must be {SCHEMA_VERSION}",
    )
    _require(document["scenario"] == SCENARIO, f"{MODE} control scenario mismatch")
    _require(
        document["operation"] in OPERATIONS,
        f"{MODE} control operation must be one of {OPERATIONS}",
    )
    _require(
        document["role"] in ROLES,
        f"{MODE} control role must be one of {ROLES}",
    )
    return Control(role=document["role"])


def write_control(coordination_path: Path, *, role: str = "read-write") -> Path:
    """Publish the declared hold, then re-read it so a typo cannot reach the fixture."""
    coordination_path.mkdir(parents=True, exist_ok=True)
    path = coordination_path / CONTROL_NAME
    write_document(
        path,
        {
            "schema_version": SCHEMA_VERSION,
            "scenario": SCENARIO,
            "operation": "read",
            "role": role,
        },
    )
    _ = load_control(coordination_path)
    return path


def _marker(coordination_path: Path, name: str) -> None:
    """Publish one host-readable fact, atomically, so a poll never reads a half-written file."""
    path = coordination_path / name
    temporary = path.with_suffix(".tmp")
    temporary.write_text(f"{time.monotonic()}\n", encoding="utf-8")
    temporary.replace(path)


def _limits(fixture: DirectFixture) -> Any:
    from .fault_control import FaultController

    plan = fixture._fixture_session
    return FaultController(fixture._session, plan.session_id)


def wait_for_peer_drop(fixture: DirectFixture, *, deadline: float | None = None) -> None:
    """Block until the controller reports no live peer.

    A retired link is the Central's own action — its watchdog gave up on an ATT callback that
    never came and dropped the connection. The firmware's hold expiring normally does *not* drop
    the link, so this wait distinguishes the two instead of assuming the timeout.
    """
    fault = _limits(fixture)
    limit = time.monotonic() + DROP_SECONDS if deadline is None else deadline
    while True:
        if fixture._stop_requested:
            raise RuntimeError(f"{MODE}: fixture stop requested while the peer was held")
        if time.monotonic() >= limit:
            raise TimeoutError(f"{MODE}: the peer never dropped the held link")
        try:
            if not fault.get_limits(timeout=POLL_SECONDS).peer_present:
                return
        except FaultWireError:
            # A retiring engine can refuse a read-only query for a moment; the fact under test is
            # the peer's absence, so keep asking instead of turning a transient into the verdict.
            pass
        time.sleep(POLL_SECONDS)


def run(
    fixture: DirectFixture, coordination_path: Path, handles: dict[str, int]
) -> dict[str, Any]:
    """Hold the declared read until the Central gives up, then publish the peer's receipt."""
    from .desktop_fault import wait_for_peer

    control = load_control(coordination_path)
    plan = require_multifunction(
        fixture._fixture_session, required_capabilities=REQUIRED_CAPABILITIES
    )
    if control.role not in handles:
        raise ValueError(f"installed profile has no {control.role!r} handle")
    receipt_path = coordination_path / RECEIPT_NAME
    evidence: dict[str, Any] = {
        "schema_version": SCHEMA_VERSION,
        "scenario": SCENARIO,
        "coordination_mode": MODE,
        "session_id": plan.session_id,
        "contract_sha256": plan.contract_sha256,
        "profile_sha256": plan.profile_sha256,
        "fixture_pid": os.getpid(),
        "fixture_pgid": os.getpgid(0),
        "role": control.role,
        "target_handle": handles[control.role],
        "operation": "read",
        "status": "waiting-for-peer",
    }
    write_document(receipt_path, evidence)
    try:
        wait_for_peer(
            fixture,
            required_capabilities=REQUIRED_CAPABILITIES,
            label=MODE,
        )
        hold = fixture.arm_read_hold(control.role)
        evidence.update(
            status="armed",
            before_hex=hold.before.hex(),
            peer=hold.peer.hex(),
            ticket=str(hold.ticket),
        )
        write_document(receipt_path, evidence)
        _marker(coordination_path, ARMED_MARKER)
        fixture.require_hold_held(hold, deadline=time.monotonic() + HELD_SECONDS)
        evidence.update(status="held", captured=True)
        write_document(receipt_path, evidence)
        _marker(coordination_path, HELD_MARKER)
        wait_for_peer_drop(fixture)
        evidence.update(
            status="held-and-dropped",
            held=True,
            peer_dropped=True,
        )
        try:
            fault = _limits(fixture)
            evidence["firmware"] = status_document(
                fault.status(hold.ticket, timeout=1.0)
            )
        except (FaultWireError, AttributeError, TypeError) as error:
            # The ticket's own final status is evidence, never the verdict on the peer's drop.
            evidence["status_query_error"] = str(error)
        write_document(receipt_path, evidence)
        _marker(coordination_path, DROPPED_MARKER)
        return evidence
    except BaseException as error:
        evidence.update(status="failed", error=str(error))
        try:
            write_document(receipt_path, evidence)
        except BaseException as publication_error:  # noqa: BLE001 - keep the scenario failure
            error.add_note(f"{MODE} failure publication: {publication_error}")
        raise


def verify_receipt(coordination_path: Path) -> dict[str, Any]:
    """Check the peer's receipt against what the declared hold promised.

    The three facts are the peer's own: it captured the exact read, it really held it, and the
    Central's link went away while it was held. What the Central saw is the backend test's
    assertion, not something this receipt may claim.
    """
    control = load_control(coordination_path)
    path = coordination_path / RECEIPT_NAME
    try:
        receipt = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError as error:
        raise ValueError(f"{MODE} wrote no receipt at {path}") from error
    _require(
        receipt.get("status") == "held-and-dropped",
        f"{MODE} receipt status is {receipt.get('status')!r}, expected 'held-and-dropped'",
    )
    _require(receipt.get("role") == control.role, f"{MODE} receipt bound another role")
    _require(
        receipt.get("operation") == "read", f"{MODE} receipt is not a read hold"
    )
    _require(receipt.get("captured") is True, f"{MODE} receipt has no captured request")
    _require(receipt.get("held") is True, f"{MODE} receipt does not report a held read")
    _require(
        receipt.get("peer_dropped") is True,
        f"{MODE} receipt does not report the peer's link going away",
    )
    _require(
        isinstance(receipt.get("before_hex"), str),
        f"{MODE} receipt does not state the value the hold was bound to",
    )
    for marker in (ARMED_MARKER, HELD_MARKER, DROPPED_MARKER):
        _require(
            (coordination_path / marker).is_file(),
            f"{MODE} receipt is missing the {marker} marker",
        )
    return receipt


def main(argv: list[str] | None = None) -> int:
    import argparse

    parser = argparse.ArgumentParser(
        description="Declare and verify one peer-side read hold for the desktop lane"
    )
    subparsers = parser.add_subparsers(dest="command", required=True)
    control_parser = subparsers.add_parser("control")
    _ = control_parser.add_argument("--directory", type=Path, required=True)
    _ = control_parser.add_argument("--role", choices=ROLES, default="read-write")
    verify_parser = subparsers.add_parser("verify")
    _ = verify_parser.add_argument("--directory", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        if args.command == "control":
            path = write_control(args.directory, role=args.role)
            print(f"{MODE}_control={path}")
            return 0
        receipt = verify_receipt(args.directory)
    except (OSError, ValueError) as error:
        print(f"{MODE}=failed: {error}")
        return 1
    print(
        f"{MODE}={receipt['status']} "
        f"role={receipt['role']} handle=0x{receipt['target_handle']:04x} "
        f"before={receipt['before_hex']} peer_dropped={receipt['peer_dropped']}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
