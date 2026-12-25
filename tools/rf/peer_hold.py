"""Deferred fault-hold coordination over canonical single-protocol ``nrfix gatt``."""

from __future__ import annotations

import math
import time
from collections.abc import Callable
from typing import Any

from tests.peripherals.nrf52840.nrfix_controller import (
    FAULT_OUTCOME_CODE,
    FaultRequest,
    NrfixGattController,
)
from tools.rf.plans import CCC_BITS
from tools.rf.spec import FAULT_SPECS, REJECT_ATT_RESULT


def _remaining(deadline: float) -> float:
    if type(deadline) not in (int, float) or not math.isfinite(deadline):
        raise ValueError("finite absolute deadline required")
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError("prepared scan deadline exceeded")
    return remaining


def _ccc_request(mode: str, *, enabled: bool) -> bytes:
    if mode not in CCC_BITS:
        raise ValueError(f"unsupported notification mode {mode!r}")
    return CCC_BITS[mode] if enabled else bytes(2)


def fault_decision(kind: str) -> str:
    if kind not in FAULT_SPECS:
        raise ValueError(f"no fault decision for {kind!r}")
    return FAULT_SPECS[kind][2]


def _peer_hold_spec(
    kind: str,
    gatt: dict[str, str] | None,
    subscription: dict[str, str] | None,
) -> tuple[str, bytes, bytes | None]:
    """Which single-protocol ``nrfix gatt`` operation one fault scene parks."""
    if kind == "cancellation":
        return ("read", b"", None)
    if kind == "write-reject":
        if gatt is None:
            raise ValueError("a refused write needs the declared payload")
        return ("write", gatt["write"].encode("ascii"), None)
    if kind in {"ccc-enable-reject", "ccc-disable-reject"}:
        if subscription is None:
            raise ValueError(f"{kind} needs the profile-derived subscription target")
        mode = subscription["mode"]
        if kind == "ccc-enable-reject":
            return ("ccc", _ccc_request(mode, enabled=True), None)
        return (
            "ccc",
            bytes(2),
            _ccc_request(mode, enabled=True),
        )
    raise ValueError(f"no peer hold is declared for a {kind!r} scene")


class _NativePeerHold:
    """One guarded deferred fault hold over canonical ``NrfixGattController``."""

    def __init__(
        self,
        *,
        controller: NrfixGattController,
        role: str,
        target_uuid: str,
        operation: str,
        requested: bytes,
        decision: str,
        guard: Callable[[], None],
        deadline: float,
    ) -> None:
        self._controller = controller
        self.role = role
        self.target_uuid = target_uuid
        self.operation = operation
        self.requested = requested
        self.decision = decision
        self._guard = guard
        self._deadline = deadline
        self.seq: int | None = None
        self.arm_ack: dict[str, Any] | None = None
        self.held_event: dict[str, Any] | None = None
        self.terminal_event: dict[str, Any] | None = None

    def _timeout(self) -> float:
        return _remaining(self._deadline)

    def arm(self) -> None:
        self._guard()
        req = FaultRequest(
            operation=self.operation,
            role=self.role,
            decision=self.decision,
            att_error_code=REJECT_ATT_RESULT if self.decision == "reject" else 0x0E,
            hold_ms=30_000,
            defer=True,
        )
        self.seq, self.arm_ack = self._controller.arm_fault(
            req, timeout=self._timeout()
        )
        self._guard()

    def require_held(self) -> None:
        if self.seq is None:
            raise RuntimeError("cannot verify fault hold before arming")
        if self.held_event is not None:
            return
        self._guard()
        self.held_event = self._controller.wait_fault_held(
            self.seq, timeout=self._timeout()
        )
        self._guard()

    def resolve(self, decision: str) -> None:
        if self.seq is None:
            raise RuntimeError("cannot resolve fault hold before arming")
        self._guard()
        self.terminal_event = self._controller.resolve_fault(
            self.seq,
            decision=decision,
            att_error_code=REJECT_ATT_RESULT if decision == "reject" else 0,
            timeout=self._timeout(),
        )
        self._guard()

    def require_receipt(self, expected_op: str, expected_decision: str) -> None:
        if self.operation != expected_op:
            raise RuntimeError(
                f"peer hold operation mismatch: {self.operation!r} != {expected_op!r}"
            )
        if (
            self.arm_ack is None
            or self.held_event is None
            or self.terminal_event is None
        ):
            raise RuntimeError("incomplete single-protocol peer hold evidence")
        expected_code = FAULT_OUTCOME_CODE[expected_decision]
        outcome = self.terminal_event.get("outcome")
        if outcome != expected_code:
            raise RuntimeError(
                f"peer hold outcome mismatch: {outcome!r} != {expected_code!r} ({expected_decision})"
            )
        if expected_decision == "reject":
            code = self.terminal_event.get("att_code")
            if code != REJECT_ATT_RESULT:
                raise RuntimeError(
                    f"peer hold ATT code mismatch: {code!r} != {REJECT_ATT_RESULT}"
                )

    def evidence(self) -> dict[str, Any]:
        return {
            "role": self.role,
            "target_uuid": self.target_uuid,
            "operation": self.operation,
            "decision": self.decision,
            "requested_hex": self.requested.hex(),
            "seq": self.seq,
            "arm_ack": self.arm_ack,
            "held": self.held_event,
            "terminal": self.terminal_event,
        }


__all__ = [
    "_NativePeerHold",
    "_ccc_request",
    "_peer_hold_spec",
    "_remaining",
    "fault_decision",
]
