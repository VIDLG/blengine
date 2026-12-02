"""One declared peer-side CCC refusal for the desktop scene lane.

A CCC write is how a Central subscribes and unsubscribes, and the firmware already exposes an
ARM contract for exactly that descriptor write (`arm_ccc_hold`). This module wires it to the
external Central the scene runs: the fixture holds the *next* CCC write for the declared role and
resolves it as a refusal, so the App's own subscribe/disable command is the operation that fails.

Two cases, one module, because they differ only in what must be true before arming:

* **enable** — the CCC is `00 00`; ARM immediately (right after the peer appears) so the App's
  first subscription write is the captured one.
* **disable** — the CCC must already be `01 00`, so the scene subscribes successfully, writes the
  `subscription-enabled` handoff marker, and only then does the fixture arm the `00 00` write.

The published receipt is the *peer's* statement (before/after, winner, outcome). What the App
saw is the scene receipt; neither side claims the other's fact.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import time
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING, Any

from tools.scenes import handoffs

from .cancellation_control import require_multifunction, write_document
from .fault_control import (
    Decision,
    FaultController,
    cleanup_ready,
    injected_reject,
    mutation_committed,
    status_document,
    ticket_document,
)

if TYPE_CHECKING:  # pragma: no cover - typing only, avoids a runtime import cycle
    from .direct_fixture import ArmedHold, DirectFixture

SCHEMA_VERSION = 1
ROLE = "updates"
CONTROL_NAME = "desktop-ccc-reject-control.json"
RECEIPT_NAME = "desktop-ccc-reject-receipt.json"
REQUIRED_CAPABILITIES = frozenset({"att-write-fault-v2"})
POLL_SECONDS = 0.05
CONNECT_SECONDS = 90.0
MARKER_SECONDS = 120.0
HOLD_SECONDS = 20.0


@dataclass(frozen=True)
class Case:
    """What one coordination mode holds, and what must already be true."""

    mode: str
    scenario: str
    #: Host-written marker that must exist before ARM (empty: arm at peer presence).
    marker: str
    #: The exact u16 the App will write to the CCC descriptor.
    request: bytes
    #: The pre-state the caller proves. The Tester value getter reads the descriptor's *stored*
    #: value, which the firmware does not update when a Central subscribes, so a disable states
    #: `01 00` from the subscription itself; the firmware still re-checks it at capture.
    before: bytes


CASES = {
    "desktop-ccc-enable-reject": Case(
        mode="desktop-ccc-enable-reject",
        scenario="ccc-enable-reject",
        marker="",
        request=b"\x01\x00",
        before=b"\x00\x00",
    ),
    "desktop-ccc-disable-reject": Case(
        mode="desktop-ccc-disable-reject",
        scenario="ccc-disable-reject",
        marker=handoffs.Marker.SUBSCRIPTION_ENABLED,
        request=b"\x00\x00",
        before=b"\x01\x00",
    ),
}


def case(mode: str) -> Case:
    """The declared case for one coordination mode."""
    try:
        return CASES[mode]
    except KeyError as error:
        raise ValueError(f"unknown desktop CCC fault mode {mode!r}") from error


def _require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def load_control(coordination_path: Path) -> Case:
    """Read and strictly validate the declared case; a typo fails before anything is armed."""
    path = coordination_path / CONTROL_NAME
    try:
        document = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError as error:
        raise ValueError(
            f"desktop CCC fault requires the control document {path}"
        ) from error
    except json.JSONDecodeError as error:
        raise ValueError(f"malformed desktop CCC control document: {error}") from error
    _require(type(document) is dict, "desktop CCC control must be a JSON object")
    _require(
        set(document) == {"schema_version", "mode", "scenario", "role", "request_hex"},
        "desktop CCC control has unexpected fields",
    )
    _require(
        document["schema_version"] == SCHEMA_VERSION,
        f"desktop CCC control schema_version must be {SCHEMA_VERSION}",
    )
    declared = case(document["mode"])
    _require(
        document["scenario"] == declared.scenario,
        "desktop CCC control scenario mismatch",
    )
    _require(document["role"] == ROLE, f"desktop CCC control role must be {ROLE!r}")
    _require(
        document["request_hex"] == declared.request.hex(),
        "desktop CCC control request does not match the declared case",
    )
    return declared


def write_control(coordination_path: Path, mode: str) -> Path:
    """Publish the declared case, then re-read it so a typo cannot reach the fixture."""
    declared = case(mode)
    coordination_path.mkdir(parents=True, exist_ok=True)
    path = coordination_path / CONTROL_NAME
    write_document(
        path,
        {
            "schema_version": SCHEMA_VERSION,
            "mode": declared.mode,
            "scenario": declared.scenario,
            "role": ROLE,
            "request_hex": declared.request.hex(),
        },
    )
    _ = load_control(coordination_path)
    return path


def wait_for_peer(fixture: DirectFixture, *, deadline: float | None = None) -> None:
    """Block until the fault engine reports a live peer channel (the ARM precondition)."""
    plan = require_multifunction(
        fixture._fixture_session, required_capabilities=REQUIRED_CAPABILITIES
    )
    fault = FaultController(fixture._session, plan.session_id)
    limit = time.monotonic() + CONNECT_SECONDS if deadline is None else deadline
    while True:
        if fixture._stop_requested:
            raise RuntimeError(
                "desktop CCC fault: fixture stop requested before a peer"
            )
        if time.monotonic() >= limit:
            raise TimeoutError(
                "desktop CCC fault: timed out waiting for a connected peer"
            )
        if fault.get_limits(timeout=POLL_SECONDS).peer_present:
            return
        time.sleep(POLL_SECONDS)


def wait_for_marker(path: Path, *, deadline: float | None = None) -> None:
    """Block until the App-side plan wrote its handoff marker."""
    limit = time.monotonic() + MARKER_SECONDS if deadline is None else deadline
    while True:
        if time.monotonic() >= limit:
            raise TimeoutError(f"desktop CCC fault: timed out waiting for {path.name}")
        if path.is_file():
            return
        time.sleep(POLL_SECONDS)


def run(
    fixture: DirectFixture, coordination_path: Path, handles: dict[str, int]
) -> dict[str, Any]:
    """Hold the declared CCC write, refuse it, and publish the peer's receipt."""
    declared = load_control(coordination_path)
    plan = require_multifunction(
        fixture._fixture_session, required_capabilities=REQUIRED_CAPABILITIES
    )
    if ROLE not in handles:
        raise ValueError(f"installed profile has no {ROLE!r} handle")
    receipt_path = coordination_path / RECEIPT_NAME
    evidence: dict[str, Any] = {
        "schema_version": SCHEMA_VERSION,
        "scenario": declared.scenario,
        "coordination_mode": declared.mode,
        "session_id": plan.session_id,
        "contract_sha256": plan.contract_sha256,
        "profile_sha256": plan.profile_sha256,
        "fixture_pid": os.getpid(),
        "fixture_pgid": os.getpgid(0),
        "role": ROLE,
        "marker": declared.marker,
        "requested_hex": declared.request.hex(),
        "decision": "reject",
        "status": "waiting-for-peer",
    }
    write_document(receipt_path, evidence)
    try:
        wait_for_peer(fixture)
        if declared.marker:
            wait_for_marker(coordination_path / declared.marker)
        hold: ArmedHold = fixture.arm_ccc_hold(
            ROLE, declared.request, before=declared.before
        )
        evidence.update(
            status="armed",
            target_handle=hold.handle,
            before_hex=hold.before.hex(),
            peer=hold.peer.hex(),
            ticket=ticket_document(hold.ticket),
        )
        write_document(receipt_path, evidence)
        fixture.require_hold_held(hold, deadline=time.monotonic() + HOLD_SECONDS)
        status = fixture.release_hold(hold, Decision.REJECT)
        refused = injected_reject(status)
        if not refused:
            raise RuntimeError("desktop CCC fault: the peer did not refuse the write")
        if mutation_committed(status, declared.request):
            raise RuntimeError("desktop CCC fault: the refused write was committed")
        evidence.update(
            status="rejected",
            refused=True,
            committed=False,
            winner=status.winner.name,
            outcome=status.outcome.name,
            phase=status.phase.name,
            after_hex=status.after.hex(),
            observed_hex=status.observed.hex(),
            cleanup_ready=cleanup_ready(status),
            firmware=status_document(status),
        )
        write_document(receipt_path, evidence)
        return evidence
    except BaseException as error:
        evidence.update(status="failed", error=str(error))
        try:
            write_document(receipt_path, evidence)
        except BaseException as publication_error:  # noqa: BLE001 - keep the scenario failure
            error.add_note(
                f"desktop CCC fault failure publication: {publication_error}"
            )
        raise


def verify_receipt(coordination_path: Path) -> dict[str, Any]:
    """Check the peer's receipt against what the declared case promised."""
    declared = load_control(coordination_path)
    path = coordination_path / RECEIPT_NAME
    try:
        receipt = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError as error:
        raise ValueError(f"desktop CCC fault wrote no receipt at {path}") from error
    _require(
        receipt.get("status") == "rejected",
        f"desktop CCC receipt status is {receipt.get('status')!r}, expected 'rejected'",
    )
    _require(
        receipt.get("requested_hex") == declared.request.hex(),
        "desktop CCC receipt bound a different request",
    )
    _require(
        receipt.get("observed_hex") == declared.request.hex(),
        "desktop CCC receipt captured another write",
    )
    _require(
        receipt.get("before_hex") == declared.before.hex(),
        "desktop CCC receipt captured a different pre-state",
    )
    _require(receipt.get("refused") is True, "desktop CCC receipt is not a refusal")
    _require(
        receipt.get("after_hex") == receipt.get("before_hex"),
        "desktop CCC refused write changed the stored CCC",
    )
    return receipt


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Declare and verify one peer-side CCC refusal for the desktop lane"
    )
    subparsers = parser.add_subparsers(dest="command", required=True)
    control_parser = subparsers.add_parser("control")
    _ = control_parser.add_argument("--directory", type=Path, required=True)
    _ = control_parser.add_argument("--mode", choices=tuple(CASES), required=True)
    verify_parser = subparsers.add_parser("verify")
    _ = verify_parser.add_argument("--directory", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        if args.command == "control":
            path = write_control(args.directory, args.mode)
            print(f"desktop_ccc_control={path}")
            return 0
        receipt = verify_receipt(args.directory)
    except (OSError, ValueError) as error:
        print(f"desktop_ccc_reject=failed: {error}", file=sys.stderr)
        return 1
    print(
        f"desktop_ccc_reject=rejected role={receipt['role']} "
        f"handle=0x{receipt['target_handle']:04x} "
        f"before={receipt['before_hex']} after={receipt['after_hex']}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
