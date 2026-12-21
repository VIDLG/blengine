"""One ATT fault the peer (fixture) applies, owned by the host.

A hold is three facts, and each of them is a wire command: *arm* the firmware for one
operation on one characteristic, *prove* the firmware is holding the request this scene
submitted, then *resolve* it — commit it or refuse it. Keeping those three apart is what
makes a fault scene deterministic: the scene can only observe the App's own publications
while the peer is provably holding something.

Both in-process scene drivers use this seam (the iOS XCTest lane as one phase,
host actions), so it lives here rather than inside either driver. The scene decides what
a hold means; this class only performs it, re-running the caller's ownership guard around
every fixture command so a scene that lost fixture ownership stops before the next wire
command instead of acting on a lease it can no longer prove.
"""

from __future__ import annotations

import time
from collections.abc import Callable
from typing import Any

from nrfix.btp.fault import (
    RESOLUTION_MAX_MS,
    RETIREMENT_MAX_MS,
    ArmedHold,
    Decision,
    Operation,
    Status,
    StatusFlags,
    Ticket,
    injected_reject,
    mutation_committed,
    owner_nonce,
    read_completed,
    status_document,
    ticket_document,
)
from nrfix.fixture.direct import DirectFixture
from nrfix.fixture.session import FixtureSession


def arm_document(
    plan: FixtureSession, role: str, target_uuid: str, armed: ArmedHold
) -> dict[str, Any]:
    """Keep the original ARM binding independent of the terminal STATUS."""
    return {
        "session_id": plan.session_id,
        "resource_identity": plan.resource_identity,
        "contract_sha256": plan.contract_sha256,
        "profile_sha256": plan.profile_sha256,
        "role": role,
        "target_uuid": target_uuid,
        "target_handle": armed.handle,
        "operation": armed.operation.name,
        "peer": armed.peer.hex(),
        "before_hex": armed.before.hex(),
        "requested_hex": armed.requested.hex(),
        "ticket": ticket_document(armed.ticket),
    }


def require_terminal(armed: ArmedHold, receipt: Status, decision: Decision) -> None:
    """Apply the same capture, retirement and local response checks live and offline."""
    if (
        type(receipt) is not Status
        or type(receipt.ticket) is not Ticket
        or receipt.ticket != armed.ticket
        or receipt.ticket.operation is not armed.operation
        or receipt.ticket.handle != armed.handle
        or receipt.peer != armed.peer
        or receipt.before != armed.before
        or receipt.observed != armed.requested
    ):
        raise RuntimeError("missing or mismatched peer hold receipt")
    if decision is Decision.REJECT:
        response = (
            StatusFlags.RESPONSE_QUEUED
            | StatusFlags.ANSWER_ORDERED
            | StatusFlags.TX_COMPLETED
        )
        valid = (
            injected_reject(receipt)
            and receipt.flags & response == response
            and not receipt.flags & StatusFlags.TX_FAILED
            and receipt.normal_att_result == receipt.callback_result == 0
        )
    elif armed.operation is Operation.READ:
        valid = read_completed(receipt) and receipt.after == armed.before
    else:
        valid = mutation_committed(receipt, armed.requested)
    if not valid:
        raise RuntimeError(f"peer hold receipt does not prove {decision.name}")


class PeerHold:
    """Arm, confirm and resolve one operation-level fault on the fixture."""

    def __init__(
        self,
        *,
        fixture: DirectFixture,
        role: str,
        target_uuid: str,
        operation: Operation,
        requested: bytes = b"",
        before: bytes | None = None,
        guard: Callable[[], None],
        deadline: float,
    ) -> None:
        if type(operation) is not Operation:
            raise TypeError("operation must be a fault_control.Operation")
        self._fixture = fixture
        self._role = role
        self._target_uuid = target_uuid
        self._operation = operation
        self._requested = requested
        self._before = before
        self._guard = guard
        self._deadline = deadline
        # A lost reply or a failed post-guard cannot authorize a second mutation.
        self._arm_attempted = False
        self._armed: ArmedHold | None = None
        self._arm_verified = False
        self._held = False
        self._decision: Decision | None = None
        self.receipt: Status | None = None

    def arm(self) -> None:
        if self._arm_attempted:
            raise RuntimeError("a peer hold was already requested for this scene")
        self._guard()
        self._arm_attempted = True
        armed = self._fixture.arm_hold(
            self._operation,
            self._role,
            self._requested,
            before=self._before,
            deadline=self._deadline,
        )
        self._armed = armed
        self._guard()
        plan = self._fixture.fixture_session
        if (
            plan is None
            or type(armed) is not ArmedHold
            or type(armed.ticket) is not Ticket
            or armed.ticket.owner_nonce != owner_nonce(plan.session_id)
            or armed.operation is not self._operation
            or armed.ticket.operation is not self._operation
            or armed.ticket.handle != armed.handle
            or armed.requested != self._requested
            or (self._before is not None and armed.before != self._before)
        ):
            raise RuntimeError(
                "peer hold ticket does not match the requested operation"
            )
        self._arm_verified = True

    def require_held(self) -> None:
        if (
            self._armed is None
            or not self._arm_verified
            or self._held
            or self._decision is not None
        ):
            raise RuntimeError("require_held() needs the armed, unresolved hold")
        self._guard()
        self._fixture.require_hold_held(self._armed, deadline=self._deadline)
        self._guard()
        self._held = True

    def release(self) -> None:
        self._resolve(Decision.COMMIT)

    def reject(self) -> None:
        self._resolve(Decision.REJECT)

    def _resolve(self, decision: Decision) -> None:
        if self._armed is None or not self._held or self._decision is not None:
            raise RuntimeError("resolve() needs a held, unresolved request")
        self._guard()
        # An explicit deadline replaces NRFT's default resolution + retirement cap.
        limit = time.monotonic() + (RESOLUTION_MAX_MS + RETIREMENT_MAX_MS) / 1000
        self._decision = decision
        self.receipt = self._fixture.release_hold(
            self._armed, decision, deadline=min(self._deadline, limit)
        )
        self._guard()
        self.require_receipt(self._operation, decision)

    def require_receipt(self, operation: Operation, decision: Decision) -> None:
        """Prove the exact armed request retired with the scene's required decision."""
        if (
            self._armed is None
            or self._armed.operation is not operation
            or not self._held
            or self._decision is not decision
            or self.receipt is None
        ):
            raise RuntimeError("missing or mismatched peer hold receipt")
        require_terminal(self._armed, self.receipt, decision)

    def evidence(self) -> dict[str, Any]:
        """Retain the furthest observed stage, including a lost RESOLVE reply."""
        plan = self._fixture.fixture_session
        return {
            "schema_version": 1,
            "arm": arm_document(plan, self._role, self._target_uuid, self._armed)
            if plan is not None and self._armed is not None
            else None,
            "held": self._held,
            "decision": self._decision.name if self._decision is not None else None,
            "firmware": status_document(self.receipt)
            if self.receipt is not None
            else None,
        }


__all__ = ["PeerHold", "arm_document", "require_terminal"]
