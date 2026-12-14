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

from tests.peripherals.nrftest_fixture.direct_fixture import DirectFixture
from tests.peripherals.nrftest_fixture.fault_control import (
    RESOLUTION_MAX_MS,
    RETIREMENT_MAX_MS,
    ArmedHold,
    Decision,
    Operation,
    Status,
    Ticket,
    injected_reject,
    mutation_committed,
    read_completed,
)


class PeerHold:
    """Arm, confirm and resolve one operation-level fault on the fixture."""

    def __init__(
        self,
        *,
        fixture: DirectFixture,
        role: str,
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
        self._operation = operation
        self._requested = requested
        self._before = before
        self._guard = guard
        self._deadline = deadline
        # A lost reply or a failed post-guard cannot authorize a second mutation.
        self._arm_attempted = False
        self._armed: ArmedHold | None = None
        self._held = False
        self._resolution_attempted = False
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
        self._guard()
        if (
            type(armed) is not ArmedHold
            or type(armed.ticket) is not Ticket
            or armed.operation is not self._operation
            or armed.ticket.operation is not self._operation
            or armed.ticket.handle != armed.handle
            or armed.requested != self._requested
            or (self._before is not None and armed.before != self._before)
        ):
            raise RuntimeError(
                "peer hold ticket does not match the requested operation"
            )
        self._armed = armed

    def require_held(self) -> None:
        if self._armed is None or self._held or self._resolution_attempted:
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
        if self._armed is None or not self._held or self._resolution_attempted:
            raise RuntimeError("resolve() needs a held, unresolved request")
        self._guard()
        # An explicit deadline replaces NRFT's default resolution + retirement cap.
        limit = time.monotonic() + (RESOLUTION_MAX_MS + RETIREMENT_MAX_MS) / 1000
        self._resolution_attempted = True
        self.receipt = self._fixture.release_hold(
            self._armed, decision, deadline=min(self._deadline, limit)
        )
        self._guard()
        self.require_receipt(self._operation, decision)

    def require_receipt(self, operation: Operation, decision: Decision) -> None:
        """Prove the exact armed request retired with the scene's required decision."""
        armed, receipt = self._armed, self.receipt
        if (
            armed is None
            or not self._held
            or not self._resolution_attempted
            or type(receipt) is not Status
            or type(receipt.ticket) is not Ticket
            or receipt.ticket != armed.ticket
            or receipt.ticket.operation is not operation
            or receipt.peer != armed.peer
            or receipt.before != armed.before
            or receipt.observed != armed.requested
        ):
            raise RuntimeError("missing or mismatched peer hold receipt")
        if decision is Decision.REJECT:
            valid = injected_reject(receipt)
        elif operation is Operation.READ:
            valid = read_completed(receipt)
        else:
            valid = mutation_committed(receipt, armed.requested)
        if not valid:
            raise RuntimeError(f"peer hold receipt does not prove {decision.name}")


__all__ = ["PeerHold"]
