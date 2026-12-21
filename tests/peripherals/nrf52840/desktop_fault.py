"""One declared peer-side write refusal for the desktop scene lane.

The desktop daemon is the Central and this fixture process owns the BTP session, so no other
process can ARM between the link coming up and the App's first write. The scene therefore
declares the exact request in a control document and the fixture executes it: wait for the
peer, bind the firmware ticket to that exact request, wait for the firmware to report that it
captured it, and refuse it.

The receipt keeps the host's RESOLVE request separate from the firmware's STATUS. Only the
App's own scene receipt can establish which ATT error the Central actually saw.
"""

from __future__ import annotations

import json
import math
import os
import re
import time
from collections.abc import Iterator, Mapping
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING, Any

from nrfix.btp.fault import (
    HOLD_MAX_MS,
    REJECT_ATT_RESULT,
    RESOLUTION_MAX_MS,
    RETIREMENT_MAX_MS,
    VALUE_MAX,
    Decision,
    FaultCommandError,
    FaultWireError,
    Opcode,
    Operation,
    Status,
    StatusFlags,
    Ticket,
    cleanup_ready,
    encode_ticket_command,
    injected_reject,
    mutation_committed,
    owner_nonce,
    read_completed,
    status_document,
    status_from_document,
    ticket_document,
    ticket_from_document,
    valid_reject_att_error,
)
from nrfix.fixture.session import require_multifunction

from tools.io import evidence_io
from tools.io.document import MAX_DOCUMENT_BYTES, write_document

if TYPE_CHECKING:  # pragma: no cover - typing only, avoids a runtime import cycle
    from nrfix.btp.fault import ArmedHold
    from nrfix.fixture.direct import DirectFixture
    from nrfix.fixture.session import FixtureSession

SCENARIO = "desktop-write-reject"
MODE = SCENARIO
SCHEMA_VERSION = 1
RECEIPT_SCHEMA_VERSION = 2
CONTROL_NAME = "desktop-write-reject-control.json"
RECEIPT_NAME = "desktop-write-reject-receipt.json"

ROLES = ("read-write",)
OPERATIONS = ("write",)
DECISIONS = {"reject": Decision.REJECT, "commit": Decision.COMMIT}
REQUIRED_CAPABILITIES = ("att-write-fault-v2",)

POLL_SECONDS = 0.05
CONNECT_SECONDS = 90.0
ARM_SECONDS = 5.0
RELEASE_SECONDS = (RESOLUTION_MAX_MS + RETIREMENT_MAX_MS) / 1000.0
# Wait at most the firmware's maximum hold window; waiting longer can only observe expiry.
HOLD_SECONDS = HOLD_MAX_MS / 1000.0


@dataclass(frozen=True)
class Control:
    """What the fixture must do, declared by the host before the fixture starts.

    `request` is the exact payload the App will write. ARM binds it, and the firmware only
    captures that exact request, so a scene cannot claim to hold whatever the App happened
    to send. `att_error_code` optionally overrides the default ATT 0x0E rejection error.
    """

    role: str
    request: bytes
    decision: str
    att_error_code: int | None = None


def _require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def read_fault_document(path: Path) -> tuple[dict[str, Any], str]:
    """Hash and strictly decode one stable read, including duplicate checks at every depth."""
    digest, _, raw = evidence_io.read_bytes(
        path, limit=MAX_DOCUMENT_BYTES, deadline=time.monotonic() + 5.0
    )
    return evidence_io.strict_json(raw), digest


def load_control(coordination_path: Path) -> Control:
    """Read and strictly validate the declared fault before arming."""
    control, _ = _load_control(coordination_path)
    return control


def _load_control(coordination_path: Path) -> tuple[Control, str]:
    path = coordination_path / CONTROL_NAME
    try:
        document, digest = read_fault_document(path)
    except FileNotFoundError as error:
        raise ValueError(f"{MODE} requires the control document {path}") from error
    except json.JSONDecodeError as error:
        raise ValueError(f"malformed {MODE} control document: {error}") from error
    return _parse_control(document), digest


def require_control_schema(
    document: dict[str, Any],
    label: str,
    *,
    required: set[str],
    optional: frozenset[str] = frozenset(),
) -> None:
    keys = {"schema_version", "scenario", "role", "request_hex"} | required
    _require(
        keys <= document.keys() <= keys | optional,
        f"{label} control has unexpected fields",
    )
    version = document["schema_version"]
    _require(
        type(version) is int and version == SCHEMA_VERSION,
        f"{label} control schema_version must be {SCHEMA_VERSION}",
    )


def _parse_control(document: dict[str, Any]) -> Control:
    require_control_schema(
        document,
        MODE,
        required={"operation", "decision"},
        optional=frozenset({"att_error_code"}),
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
        type(document["decision"]) is str and document["decision"] in DECISIONS,
        f"{MODE} control decision must be one of {tuple(DECISIONS)}",
    )
    request_hex = document["request_hex"]
    _require(
        type(request_hex) is str and 0 < len(request_hex) <= 2 * VALUE_MAX,
        f"{MODE} control request_hex must encode 1 to {VALUE_MAX} bytes",
    )
    try:
        request = bytes.fromhex(request_hex)
    except ValueError as error:
        raise ValueError(f"{MODE} control request_hex is not hex") from error
    _require(request.hex() == request_hex, f"{MODE} control requires canonical hex")
    att_error_code = document.get("att_error_code")
    if "att_error_code" in document:
        _require(
            document["decision"] == "reject",
            f"{MODE} control att_error_code is only valid with reject decision",
        )
        _require(
            valid_reject_att_error(att_error_code),
            f"{MODE} control att_error_code is not a valid ATT error code",
        )
    return Control(
        role=document["role"],
        request=request,
        decision=document["decision"],
        att_error_code=att_error_code,
    )


def step_deadline(seconds: float, deadline: float | None) -> float:
    """An optional caller budget can only shorten a step."""
    if deadline is not None and (
        type(deadline) not in (int, float) or not math.isfinite(deadline)
    ):
        raise ValueError("desktop fault deadline must be finite")
    if not math.isfinite(seconds):
        raise ValueError("desktop fault budget must be finite")
    end = time.monotonic() + seconds
    return end if deadline is None else min(end, deadline)


def check_running(fixture: DirectFixture, deadline: float, action: str) -> float:
    if fixture.stop_requested:
        raise RuntimeError(f"fixture stop requested during {action}")
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError(f"timed out during {action}")
    return remaining


@contextmanager
def fault_commands(
    fixture: DirectFixture, deadline: float, action: str
) -> Iterator[None]:
    """Leave diagnostic STATUS and cleanup outside the cancellation scope."""

    def guard() -> None:
        check_running(fixture, deadline, action)

    guard()
    with fixture.command_budget(deadline, before_request=guard):
        yield


def wait_for_peer(
    fixture: DirectFixture,
    *,
    required_capabilities: tuple[str, ...] = REQUIRED_CAPABILITIES,
    label: str = MODE,
    deadline: float | None = None,
) -> None:
    """Block until the fault engine reports a live peer channel.

    A live channel *is* the connection fact for this engine; it is also exactly the condition
    `arm_hold` requires, so the wait states the same fact the ARM will be bound to. The
    capability set and the label belong to the caller so every desktop fault mode states its own
    requirement through one implementation.
    """
    require_multifunction(
        fixture.fixture_session, required_capabilities=required_capabilities
    )
    limit = step_deadline(CONNECT_SECONDS, deadline)
    action = f"{label} peer wait"
    while True:
        remaining = check_running(fixture, limit, action)
        # Discovery can still be busy. Only require the channel ARM will bind.
        present = fixture.fault_limits(
            deadline=limit, timeout=min(POLL_SECONDS, remaining)
        ).peer_present
        remaining = check_running(fixture, limit, action)
        if present:
            return
        time.sleep(min(POLL_SECONDS, remaining))


def arm(
    fixture: DirectFixture,
    control: Control,
    handles: Mapping[str, int],
    *,
    deadline: float | None = None,
) -> ArmedHold:
    """ARM the declared response write on the declared role's live value handle.

    The fault engine enforces the live firmware's maximum value length (`limits.max_value_length`).
    """
    if control.role not in handles:
        raise ValueError(f"installed profile has no {control.role!r} handle")
    limit = step_deadline(ARM_SECONDS, deadline)
    try:
        return fixture.arm_write_hold(control.role, control.request, deadline=limit)
    except FaultWireError as error:
        raise ValueError(
            f"{MODE}: the declared write violates the firmware fault limits: {error}"
        ) from error


def _resolve_request(
    ticket: Ticket, decision: Decision, att_error_code: int | None
) -> dict[str, Any]:
    """Retain the exact host request, including whether the optional byte was present."""
    payload = encode_ticket_command(
        Opcode.RESOLVE, ticket, decision, att_error_code=att_error_code
    )
    fields: dict[str, Any] = {"resolve_request_hex": payload.hex()}
    if decision is Decision.REJECT:
        fields["requested_att_error_code"] = (
            REJECT_ATT_RESULT if att_error_code is None else att_error_code
        )
    return fields


def resolve_when_held(
    fixture: DirectFixture,
    hold: ArmedHold,
    decision: Decision,
    *,
    evidence: dict[str, Any],
    att_error_code: int | None = None,
    deadline: float | None = None,
    release_timeout: float | None = 5.0,
) -> Status:
    """Wait for HELD and retain the request even if release later fails."""
    limit = step_deadline(HOLD_SECONDS, deadline)
    with fault_commands(fixture, limit, "HELD wait"):
        fixture.require_hold_held(hold, deadline=limit)
    check_running(fixture, limit, "HELD wait")
    release_by = step_deadline(
        RELEASE_SECONDS if release_timeout is None else release_timeout, limit
    )
    request = _resolve_request(hold.ticket, decision, att_error_code)
    with fault_commands(fixture, release_by, "RESOLVE"):
        evidence.update(request)
        status = fixture.release_hold(
            hold, decision, att_error_code=att_error_code, deadline=release_by
        )
    try:
        check_running(fixture, release_by, "RESOLVE")
    except (RuntimeError, TimeoutError):
        _record_reluctant_status(fixture, hold, evidence, status=status)
        raise
    return status


def write_control(
    coordination_path: Path,
    *,
    role: str = "read-write",
    request: bytes,
    decision: str = "reject",
    att_error_code: int | None = None,
) -> Path:
    """Validate before publication and verify the declaration read back from disk."""
    if not isinstance(request, bytes) or request == b"":
        raise ValueError("the declared request must be non-empty bytes")
    path = coordination_path / CONTROL_NAME
    document: dict[str, Any] = {
        "schema_version": SCHEMA_VERSION,
        "scenario": SCENARIO,
        "operation": "write",
        "role": role,
        "request_hex": request.hex(),
        "decision": decision,
    }
    if att_error_code is not None:
        document["att_error_code"] = att_error_code
    declared = _parse_control(document)
    coordination_path.mkdir(parents=True, exist_ok=True)
    write_document(path, document)
    _require(
        load_control(coordination_path) == declared,
        f"{MODE} control changed on readback",
    )
    return path


def verify_write_status(
    receipt: dict[str, Any],
    *,
    operation: Operation,
    control_sha256: str,
    request: bytes,
    decision: str,
    att_error_code: int | None = None,
) -> Status:
    """Bind the declaration and RESOLVE to the captured write and its retired ticket."""
    # A failed resolver may have no STATUS or a later snapshot that looks successful.
    state = receipt.get("status")
    if state == "failed":
        error = receipt.get("error")
        reason = error.strip() if isinstance(error, str) else ""
        raise ValueError(
            f"desktop write receipt failed: {reason or 'no error recorded'}"
        )
    if state not in ("rejected", "committed"):
        if state not in ("waiting-for-peer", "armed", "unverified"):
            state = "unknown"
        raise ValueError(f"desktop write receipt incomplete: {state}")
    _require(
        "error" not in receipt and "status_query_error" not in receipt,
        "desktop write receipt contains failure diagnostics",
    )
    version = receipt.get("schema_version")
    _require(
        type(version) is int and version in (1, RECEIPT_SCHEMA_VERSION),
        "desktop write receipt schema_version mismatch",
    )
    try:
        status = status_from_document(receipt.get("firmware"))
    except FaultCommandError as error:
        raise ValueError(f"desktop write receipt has no STATUS: {error}") from error
    ticket = ticket_from_document(receipt.get("ticket"))
    _require(
        ticket == status.ticket
        and ticket.owner_nonce == owner_nonce(receipt.get("session_id"))
        and ticket.operation is operation,
        "desktop write receipt ticket, owner or operation mismatch",
    )
    _require(status.observed == request, "desktop fault captured a different request")
    refused = injected_reject(status)
    committed = mutation_committed(status, request)
    _require(
        (decision == "reject" and refused and not committed)
        or (decision == "commit" and committed and not refused),
        "firmware status does not prove the declared write decision and cleanup",
    )
    # STATUS proves local response progress. The normal-path fields carry no
    # injected error code, and even TX_COMPLETED cannot prove Central delivery.
    response = (
        StatusFlags.RESPONSE_QUEUED
        | StatusFlags.ANSWER_ORDERED
        | StatusFlags.TX_COMPLETED
    )
    _require(
        status.flags & response == response
        and not status.flags & StatusFlags.TX_FAILED
        and (
            not refused
            or (status.normal_att_result == 0 and status.callback_result == 0)
        ),
        "desktop write receipt has inconsistent firmware response evidence",
    )
    expected: dict[str, Any] = {
        "target_handle": ticket.handle,
        "peer": status.peer.hex(),
        "decision": decision,
        "requested_hex": request.hex(),
        "observed_hex": status.observed.hex(),
        "before_hex": status.before.hex(),
        "after_hex": status.after.hex(),
        "winner": status.winner.name,
        "outcome": status.outcome.name,
        "phase": status.phase.name,
        "status": "rejected" if refused else "committed",
        "committed": committed,
        "refused": refused,
    }
    if version == RECEIPT_SCHEMA_VERSION:
        expected["control_sha256"] = control_sha256
        expected.update(_resolve_request(ticket, DECISIONS[decision], att_error_code))
    else:
        # A v1 refusal can only support the original implicit default. Even an
        # explicit 0x0e would require evidence of the extra RESOLVE byte.
        _require(
            decision == "reject" and att_error_code is None,
            "legacy desktop receipt cannot prove an explicit RESOLVE request",
        )
    other_fields = {
        "schema_version",
        "scenario",
        "coordination_mode",
        "role",
        "session_id",
        "contract_sha256",
        "profile_sha256",
        "fixture_pid",
        "fixture_pgid",
        "ticket",
        "firmware",
    }
    if operation is Operation.CCC_WRITE:
        other_fields.add("marker")
        expected["cleanup_ready"] = True
    _require(
        set(receipt) == other_fields | expected.keys(),
        "desktop write receipt has missing or unexpected fields",
    )
    for key in ("contract_sha256", "profile_sha256"):
        digest = receipt[key]
        _require(
            isinstance(digest, str)
            and re.fullmatch(r"[0-9a-f]{64}", digest) is not None,
            f"desktop write receipt {key} must be a canonical SHA-256 digest",
        )
    for key in ("fixture_pid", "fixture_pgid"):
        identity = receipt[key]
        _require(
            type(identity) is int and identity > 0,
            f"desktop write receipt {key} must be a positive integer",
        )
    for key, value in expected.items():
        _require(
            type(receipt.get(key)) is type(value) and receipt[key] == value,
            f"desktop write receipt {key} mismatch",
        )
    return status


def verify_receipt(coordination_path: Path) -> dict[str, Any]:
    """Check the peer's receipt against the declared characteristic write."""
    control, digest = _load_control(coordination_path)
    path = coordination_path / RECEIPT_NAME
    try:
        receipt, _ = read_fault_document(path)
    except FileNotFoundError as error:
        raise ValueError(f"{MODE} wrote no receipt at {path}") from error
    _verify_receipt(receipt, control, digest)
    return receipt


def _verify_receipt(receipt: dict[str, Any], control: Control, digest: str) -> None:
    _require(
        receipt.get("scenario") == SCENARIO
        and receipt.get("coordination_mode") == MODE
        and receipt.get("role") == control.role,
        f"{MODE} receipt scenario, mode or role mismatch",
    )
    verify_write_status(
        receipt,
        operation=Operation.RESPONSE_WRITE,
        control_sha256=digest,
        request=control.request,
        decision=control.decision,
        att_error_code=control.att_error_code,
    )


def initial_receipt(plan: FixtureSession, digest: str) -> dict[str, Any]:
    return {
        "schema_version": RECEIPT_SCHEMA_VERSION,
        "control_sha256": digest,
        "session_id": plan.session_id,
        "contract_sha256": plan.contract_sha256,
        "profile_sha256": plan.profile_sha256,
        "fixture_pid": os.getpid(),
        "fixture_pgid": os.getpgid(0),
        "status": "waiting-for-peer",
    }


def publish_armed(
    fixture: DirectFixture,
    hold: ArmedHold,
    path: Path,
    evidence: dict[str, Any],
    *,
    operation: Operation,
    arm_by: float,
    deadline: float | None,
    before: bytes | None = None,
) -> float:
    """Keep the ticket even on late ARM, then bind it before allowing RESOLVE."""
    ticket = hold.ticket
    evidence.update(
        status="armed",
        before_hex=hold.before.hex(),
        peer=hold.peer.hex(),
        ticket=ticket_document(ticket),
    )
    # Only the fixture knows the descriptor handle. The host supplied the value handle.
    if operation is Operation.CCC_WRITE:
        evidence["target_handle"] = hold.handle
    check_running(
        fixture, arm_by, "CCC ARM" if operation is Operation.CCC_WRITE else "write ARM"
    )
    _require(
        ticket.owner_nonce == owner_nonce(evidence["session_id"])
        and ticket.operation is operation
        and hold.operation is operation,
        "desktop ARM ticket owner or operation mismatch",
    )
    _require(
        hold.handle == ticket.handle == evidence["target_handle"],
        "desktop ARM target handle mismatch",
    )
    _require(
        hold.requested.hex() == evidence["requested_hex"],
        "desktop ARM request mismatch",
    )
    _require(before is None or hold.before == before, "desktop ARM pre-state mismatch")
    hold_by = step_deadline(HOLD_SECONDS, deadline)
    write_document(path, evidence)
    return hold_by


def record_outcome(
    evidence: dict[str, Any], status: Status, *, refused: bool, committed: bool
) -> None:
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


def _record_reluctant_status(
    fixture: DirectFixture,
    hold: ArmedHold,
    evidence: dict[str, Any],
    *,
    status: Status | None = None,
) -> None:
    """Keep a returned STATUS or make one bounded read without retrying resolution."""
    try:
        if status is None:
            status = fixture.inspect_hold(hold, deadline=time.monotonic() + 1.0)
        evidence.update(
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
    except BaseException as error:  # noqa: BLE001 - diagnostics must not mask the failure
        evidence["status_query_error"] = str(error)


def publish_failure(
    fixture: DirectFixture,
    hold: ArmedHold | None,
    status: Status | None,
    path: Path,
    evidence: dict[str, Any],
    error: BaseException,
    *,
    label: str,
) -> None:
    evidence.update(status="failed", error=str(error))
    if hold is not None and "firmware" not in evidence:
        # The outer budget may expire after ARM returned but before publish_armed ran.
        evidence.setdefault("ticket", ticket_document(hold.ticket))
        evidence.setdefault("before_hex", hold.before.hex())
        evidence.setdefault("peer", hold.peer.hex())
        evidence.setdefault("target_handle", hold.handle)
        _record_reluctant_status(fixture, hold, evidence, status=status)
    try:
        write_document(path, evidence)
    except BaseException as publication_error:  # noqa: BLE001 - keep the scenario failure
        error.add_note(f"{label} failure publication: {publication_error}")


def run(
    fixture: DirectFixture,
    coordination_path: Path,
    handles: Mapping[str, int],
    *,
    deadline: float | None = None,
) -> dict[str, Any]:
    """Execute the declared fault and publish the peer's receipt.

    Returns the receipt so a test can assert it without re-reading the file; the file is what
    the recipe verifies.
    """
    control, digest = _load_control(coordination_path)
    plan = require_multifunction(
        fixture.fixture_session, required_capabilities=REQUIRED_CAPABILITIES
    )
    if control.role not in handles:
        raise ValueError(f"installed profile has no {control.role!r} handle")
    receipt_path = coordination_path / RECEIPT_NAME
    evidence = initial_receipt(plan, digest)
    evidence.update(
        scenario=SCENARIO,
        coordination_mode=MODE,
        role=control.role,
        target_handle=handles[control.role],
        requested_hex=control.request.hex(),
        decision=control.decision,
    )
    write_document(receipt_path, evidence)
    hold: ArmedHold | None = None
    status: Status | None = None
    try:
        wait_for_peer(fixture, deadline=deadline)
        arm_by = step_deadline(ARM_SECONDS, deadline)
        with fault_commands(fixture, arm_by, "write ARM"):
            hold = arm(fixture, control, handles, deadline=arm_by)
        hold_by = publish_armed(
            fixture,
            hold,
            receipt_path,
            evidence,
            operation=Operation.RESPONSE_WRITE,
            arm_by=arm_by,
            deadline=deadline,
        )
        status = resolve_when_held(
            fixture,
            hold,
            DECISIONS[control.decision],
            evidence=evidence,
            att_error_code=control.att_error_code,
            deadline=hold_by,
        )
        refused = injected_reject(status)
        committed = mutation_committed(status, control.request)
        if control.decision == "reject" and not refused:
            raise RuntimeError(f"{MODE}: the peer did not produce a refused receipt")
        if control.decision == "commit" and not committed:
            raise RuntimeError(f"{MODE}: the peer did not commit the exact request")
        record_outcome(evidence, status, refused=refused, committed=committed)
        _verify_receipt(evidence, control, digest)
        write_document(receipt_path, evidence)
        return evidence
    except BaseException as error:
        publish_failure(
            fixture, hold, status, receipt_path, evidence, error, label=MODE
        )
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
