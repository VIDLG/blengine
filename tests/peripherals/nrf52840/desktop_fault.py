"""One declared peer-side write refusal for the desktop scene lane.

The desktop daemon is the Central and this fixture process owns the BTP session, so no other
process can ARM between the link coming up and the App's first write. The scene therefore
declares the exact request in a control document and the fixture executes it: wait for the
peer, bind the firmware ticket to that exact request, wait for the firmware to report that it
captured it, and refuse it.

The published receipt is the *peer's* statement (before/after, winner, outcome). It never says
what the App received; the App's own evidence is the scene receipt.
"""

from __future__ import annotations

import json
import os
import time
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING, Any

from .cancellation_control import require_multifunction, write_document
from .fault_control import (
    Decision,
    FaultController,
    FaultWireError,
    Operation,
    Status,
    cleanup_ready,
    injected_reject,
    mutation_committed,
    read_completed,
    status_document,
    ticket_document,
)

if TYPE_CHECKING:  # pragma: no cover - typing only, avoids a runtime import cycle
    from .direct_fixture import ArmedHold, DirectFixture

SCENARIO = "desktop-write-reject"
MODE = SCENARIO
SCHEMA_VERSION = 1
CONTROL_NAME = "desktop-write-reject-control.json"
RECEIPT_NAME = "desktop-write-reject-receipt.json"

ROLES = ("read-write",)
OPERATIONS = ("write",)
DECISIONS = {"reject": Decision.REJECT, "commit": Decision.COMMIT}
REQUIRED_CAPABILITIES = frozenset({"att-write-fault-v2"})

POLL_SECONDS = 0.05
CONNECT_SECONDS = 90.0
# The firmware holds a captured request for 20 s; waiting longer than that can only
# observe the engine's own expiry, which is a failure of the scene, not of this wait.
HOLD_SECONDS = 20.0


@dataclass(frozen=True)
class Control:
    """What the fixture must do, declared by the host before the fixture starts.

    `request` is the exact payload the App will write. ARM binds it, and the firmware only
    captures that exact request, so a scene cannot claim to hold whatever the App happened
    to send.
    """

    role: str
    request: bytes
    decision: str


def _require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def load_control(coordination_path: Path) -> Control:
    """Read and strictly validate the declared fault; a typo fails before anything is arm'd."""
    path = coordination_path / CONTROL_NAME
    try:
        document = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError as error:
        raise ValueError(f"{MODE} requires the control document {path}") from error
    except json.JSONDecodeError as error:
        raise ValueError(f"malformed {MODE} control document: {error}") from error
    _require(type(document) is dict, f"{MODE} control must be a JSON object")
    _require(
        set(document)
        == {
            "schema_version",
            "scenario",
            "operation",
            "role",
            "request_hex",
            "decision",
        },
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
    _require(
        document["decision"] in DECISIONS,
        f"{MODE} control decision must be one of {tuple(DECISIONS)}",
    )
    request_hex = document["request_hex"]
    _require(
        type(request_hex) is str and request_hex != "",
        f"{MODE} control request_hex must be a non-empty string",
    )
    _require(
        request_hex == request_hex.lower(),
        f"{MODE} control request_hex must be lowercase hex",
    )
    try:
        request = bytes.fromhex(request_hex)
    except ValueError as error:
        raise ValueError(f"{MODE} control request_hex is not hex") from error
    _require(request != b"", f"{MODE} control request must not be empty")
    return Control(
        role=document["role"], request=request, decision=document["decision"]
    )


def wait_for_peer(
    fixture: DirectFixture,
    *,
    required_capabilities: frozenset[str] = REQUIRED_CAPABILITIES,
    label: str = MODE,
    deadline: float | None = None,
) -> None:
    """Block until the fault engine reports a live peer channel.

    A live channel *is* the connection fact for this engine; it is also exactly the condition
    `arm_hold` requires, so the wait states the same fact the ARM will be bound to. The
    capability set and the label belong to the caller so every desktop fault mode states its own
    requirement through one implementation.
    """
    plan = require_multifunction(
        fixture._fixture_session, required_capabilities=required_capabilities
    )
    fault = FaultController(fixture._session, plan.session_id)
    limit = time.monotonic() + CONNECT_SECONDS if deadline is None else deadline
    while True:
        if fixture._stop_requested:
            raise RuntimeError(
                f"{label}: fixture stop requested before a peer connected"
            )
        if time.monotonic() >= limit:
            raise TimeoutError(f"{label}: timed out waiting for a connected peer")
        # `get_limits` is the read-only view. The engine's busy/quarantine flags belong to
        # fault resources, and the GATT server may report busy while the Central is still
        # discovering, so the wait states only the fact it needs: a live peer channel.
        if fault.get_limits(timeout=POLL_SECONDS).peer_present:
            return
        time.sleep(POLL_SECONDS)


def arm(fixture: DirectFixture, control: Control, handles: dict[str, int]) -> ArmedHold:
    """ARM the declared response write on the declared role's live value handle.

    The fault engine's ARM contract caps the captured write at the current value's length
    (`expected_len <= before_len`), so the declared request must not be longer than the
    pre-state the fixture reads. A longer request is a scene error, not a hold.
    """
    if control.role not in handles:
        raise ValueError(f"installed profile has no {control.role!r} handle")
    try:
        return fixture.arm_hold(Operation.RESPONSE_WRITE, control.role, control.request)
    except FaultWireError as error:
        raise ValueError(
            f"{MODE}: the declared write must not be longer than the current value "
            f"(the engine caps a captured write at the pre-state length): {error}"
        ) from error


def resolve_when_held(
    fixture: DirectFixture,
    hold: ArmedHold,
    decision: Decision,
    *,
    deadline: float | None = None,
) -> Status:
    """Wait for the firmware's HELD statement, then resolve exactly once."""
    limit = time.monotonic() + HOLD_SECONDS if deadline is None else deadline
    fixture.require_hold_held(hold, deadline=limit)
    return fixture.release_hold(hold, decision, deadline=time.monotonic() + 5.0)


def write_control(
    coordination_path: Path,
    *,
    role: str = "read-write",
    request: bytes,
    decision: str = "reject",
) -> Path:
    """Publish the declared fault, then re-read it so a typo cannot reach the fixture."""
    if not isinstance(request, bytes) or request == b"":
        raise ValueError("the declared request must be non-empty bytes")
    coordination_path.mkdir(parents=True, exist_ok=True)
    path = coordination_path / CONTROL_NAME
    document = {
        "schema_version": SCHEMA_VERSION,
        "scenario": SCENARIO,
        "operation": "write",
        "role": role,
        "request_hex": request.hex(),
        "decision": decision,
    }
    write_document(path, document)
    _ = load_control(coordination_path)
    return path


def verify_receipt(coordination_path: Path) -> dict[str, Any]:
    """Check the peer's receipt against what the declared fault promised.

    The three facts are the peer's own: the exact request was captured, the decision ran, and
    nothing was stored when the decision was a refusal. What the App saw is the scene receipt.
    """
    control = load_control(coordination_path)
    path = coordination_path / RECEIPT_NAME
    try:
        receipt = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError as error:
        raise ValueError(f"{MODE} wrote no receipt at {path}") from error
    expected = "rejected" if control.decision == "reject" else "committed"
    _require(
        receipt.get("status") == expected,
        f"{MODE} receipt status is {receipt.get('status')!r}, expected {expected!r}",
    )
    _require(
        receipt.get("requested_hex") == control.request.hex(),
        f"{MODE} receipt bound a different request",
    )
    _require(
        receipt.get("observed_hex") == control.request.hex(),
        f"{MODE} captured another write",
    )
    if control.decision == "reject":
        _require(receipt.get("refused") is True, f"{MODE} receipt is not a refusal")
        _require(
            receipt.get("after_hex") == receipt.get("before_hex"),
            f"{MODE} refused write changed the stored value",
        )
        _require(
            receipt.get("committed") is False,
            f"{MODE} refused write reported a commit",
        )
    else:
        _require(receipt.get("committed") is True, f"{MODE} receipt is not a commit")
        _require(
            receipt.get("after_hex") == control.request.hex(),
            f"{MODE} committed write did not store the request",
        )
    return receipt


def _record_reluctant_status(
    fixture: DirectFixture, hold: ArmedHold, evidence: dict[str, Any]
) -> None:
    """Preserve the peer's receipt when the strict resolver refuses the outcome."""
    from .fault_control import FaultController

    plan = fixture._fixture_session
    fault = FaultController(fixture._session, plan.session_id)
    try:
        status = fault.status(hold.ticket, timeout=1.0)
    except BaseException as error:  # noqa: BLE001 - diagnostics must not mask the failure
        evidence["status_query_error"] = str(error)
        return
    evidence.update(
        status="unverified",
        refused=injected_reject(status),
        committed=mutation_committed(status, hold.requested),
        read_completed=read_completed(status),
        cleanup_ready=cleanup_ready(status),
        phase=status.phase.name,
        winner=status.winner.name,
        outcome=status.outcome.name,
        flags=f"0x{int(status.flags):03x}",
        before_hex=status.before.hex(),
        after_hex=status.after.hex(),
        observed_hex=status.observed.hex(),
        normal_att_result=status.normal_att_result,
        callback_result=status.callback_result,
        firmware=status_document(status),
    )


def run(
    fixture: DirectFixture, coordination_path: Path, handles: dict[str, int]
) -> dict[str, Any]:
    """Execute the declared fault and publish the peer's receipt.

    Returns the receipt so a test can assert it without re-reading the file; the file is what
    the recipe verifies.
    """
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
        "requested_hex": control.request.hex(),
        "decision": control.decision,
        "status": "waiting-for-peer",
    }
    write_document(receipt_path, evidence)
    try:
        wait_for_peer(fixture)
        hold = arm(fixture, control, handles)
        evidence.update(
            status="armed",
            requested_hex=hold.requested.hex(),
            before_hex=hold.before.hex(),
            peer=hold.peer.hex(),
            ticket=ticket_document(hold.ticket),
        )
        write_document(receipt_path, evidence)
        try:
            status = resolve_when_held(fixture, hold, DECISIONS[control.decision])
        except BaseException:
            # The shared resolver is strict about what a "normal completion" is. Keep the
            # peer's own receipt even when it refuses the result, so the failure on disk
            # names the field instead of only the verdict.
            _record_reluctant_status(fixture, hold, evidence)
            raise
        refused = injected_reject(status)
        committed = mutation_committed(status, control.request)
        if control.decision == "reject" and not refused:
            raise RuntimeError(f"{MODE}: the peer did not produce a refused receipt")
        if control.decision == "commit" and not committed:
            raise RuntimeError(f"{MODE}: the peer did not commit the exact request")
        evidence.update(
            status="rejected" if refused else "committed",
            refused=refused,
            committed=committed,
            winner=status.winner.name,
            outcome=status.outcome.name,
            phase=status.phase.name,
            after_hex=status.after.hex(),
            observed_hex=status.observed.hex(),
            firmware=status_document(status),
        )
        write_document(receipt_path, evidence)
        return evidence
    except BaseException as error:
        evidence.update(status="failed", error=str(error))
        try:
            write_document(receipt_path, evidence)
        except BaseException as publication_error:  # noqa: BLE001 - keep the scenario failure
            error.add_note(f"{MODE} failure publication: {publication_error}")
        raise


def main(argv: list[str] | None = None) -> int:
    import argparse

    parser = argparse.ArgumentParser(
        description="Declare and verify one peer-side write refusal for the desktop lane"
    )
    subparsers = parser.add_subparsers(dest="command", required=True)
    control_parser = subparsers.add_parser("control")
    _ = control_parser.add_argument("--directory", type=Path, required=True)
    _ = control_parser.add_argument("--payload", required=True)
    _ = control_parser.add_argument("--role", choices=ROLES, default="read-write")
    _ = control_parser.add_argument(
        "--decision", choices=tuple(DECISIONS), default="reject"
    )
    verify_parser = subparsers.add_parser("verify")
    _ = verify_parser.add_argument("--directory", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        if args.command == "control":
            path = write_control(
                args.directory,
                role=args.role,
                request=args.payload.encode("utf-8"),
                decision=args.decision,
            )
            print(f"{MODE}_control={path}")
            return 0
        receipt = verify_receipt(args.directory)
    except (OSError, ValueError) as error:
        print(f"{MODE}=failed: {error}")
        return 1
    print(
        f"{MODE}={receipt['status']} "
        f"role={receipt['role']} handle=0x{receipt['target_handle']:04x} "
        f"winner={receipt.get('winner')} outcome={receipt.get('outcome')} "
        f"before={receipt['before_hex']} after={receipt['after_hex']}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
