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
    if kind not in FAULT_SPECS:
        raise ValueError(f"no peer hold is declared for a {kind!r} scene")
    operation, _, _ = FAULT_SPECS[kind]
    if operation == "read":
        return (operation, b"", None)
    if operation == "write":
        if gatt is None:
            raise ValueError("a refused write needs the declared payload")
        return (operation, gatt["write"].encode("ascii"), None)
    if operation == "ccc":
        if subscription is None:
            raise ValueError(f"{kind} needs the profile-derived subscription target")
        mode = subscription["mode"]
        enabled = _ccc_request(mode, enabled=True)
        if kind == "ccc-enable-reject":
            return (operation, enabled, None)
        return (operation, _ccc_request(mode, enabled=False), enabled)
    raise ValueError(f"no peer hold is declared for a {kind!r} scene")


def _uint(value: object, bits: int, field: str, *, minimum: int = 1) -> int:
    if type(value) is not int or not minimum <= value < 1 << bits:
        raise RuntimeError(f"invalid peer_hold {field}")
    return value


def require_scene_generation(preflight: dict, index: int, generation: object) -> None:
    """Each scene opens one DK session; inspect does not advance its generation."""
    previous = _uint(preflight.get("generation"), 32, "preflight generation", minimum=0)
    # nrfix-board OpenSession increments a u32, skipping zero on wrap.
    expected = (previous + index) % ((1 << 32) - 1) + 1
    if _uint(generation, 32, "session generation") != expected:
        raise RuntimeError("fault scene generation does not match session order")


def require_fault_close(advertising: dict, closing: dict) -> None:
    # Managed fault plans do not mutate the GATT database.
    for key in ("generation", "database_epoch"):
        minimum = 1 if key == "generation" else 0
        opened = _uint(advertising.get(key), 32, f"advertising {key}", minimum=minimum)
        if _uint(closing.get(key), 32, f"closing {key}", minimum=minimum) != opened:
            raise RuntimeError(f"fault scene advertising/closing {key} mismatch")


def fault_handle(handles: object, operation: str, role: str) -> int:
    # The arm command names a characteristic even when the held ATT target is its CCCD.
    key = role.replace("-", "_") + ("_ccc" if operation == "ccc" else "")
    if not isinstance(handles, dict) or key not in handles:
        raise RuntimeError(f"missing inspection handle {key}")
    handle = _uint(handles.get(key), 16, f"inspection handle {key}")
    if any(value == handle for name, value in handles.items() if name != key):
        raise RuntimeError(f"ambiguous inspection handle {key}")
    return handle


def _require_ack(ack: object, op: str, identity: dict[str, int]) -> None:
    # nrfix-gatt-v1 emits only the command name. An ACK is not a radio outcome.
    if (
        not isinstance(ack, dict)
        or ack.get("event") != "ack"
        or ack.get("op") != op
        or any(
            key in ack and (type(ack[key]) is not int or ack[key] != value)
            for key, value in identity.items()
        )
    ):
        raise RuntimeError(
            f"missing or invalid peer_hold {op.removesuffix('-fault')}_ack"
        )


def _require_connection(
    connected: object, generation: object, *, persistent: object
) -> int:
    if persistent is not False:
        raise RuntimeError("peer_hold requires a non-persistent GATT session")
    _uint(generation, 32, "advertising generation")
    if not isinstance(connected, dict) or connected.get("event") != "peer-connected":
        raise RuntimeError("missing peer_hold peer-connected event")
    if _uint(connected.get("generation"), 32, "connected generation") != generation:
        raise RuntimeError("peer-connected generation mismatch")
    if "peer_hex" in connected:
        raise RuntimeError("peer_hold must not contain a raw peer identity")
    _uint(connected.get("timestamp_us"), 64, "connected timestamp_us", minimum=0)
    return _uint(connected.get("conn_id"), 8, "connected conn_id")


def require_fault_trace(
    hold: dict[str, Any],
    *,
    expected: tuple[str, str, str],
    generation: object,
    persistent: object,
    handles: object,
    requested: bytes,
    target_uuid: str,
    held_only: bool = False,
) -> None:
    """Check the same wire evidence before resolution, at settlement and on replay."""
    operation, role, decision = expected
    for key, value in zip(("operation", "role", "decision"), expected, strict=True):
        if hold.get(key) != value:
            raise RuntimeError(f"peer_hold {key} mismatch")
    if expected not in FAULT_SPECS.values():
        raise RuntimeError("unsupported peer_hold operation/role/decision")
    seq = _uint(hold.get("seq"), 32, "seq")
    connected = hold.get("connected")
    conn_id = _require_connection(connected, generation, persistent=persistent)
    identity = {"seq": seq, "conn_id": conn_id, "generation": generation}
    _require_ack(hold.get("arm_ack"), "arm-fault", identity)
    if (
        not isinstance(target_uuid, str)
        or not target_uuid.strip()
        or hold.get("target_uuid") != target_uuid
    ):
        raise RuntimeError("peer_hold target_uuid mismatch")
    if (
        hold.get("requested_hex") != requested.hex()
        or hold.get("value_capture") != "length-only"
    ):
        raise RuntimeError("peer_hold requested_hex or capture mismatch")
    if (
        (operation == "read" and requested)
        or (operation == "write" and not requested)
        or (operation == "ccc" and requested not in (*CCC_BITS.values(), bytes(2)))
    ):
        raise RuntimeError("invalid peer_hold request for operation")

    def event(key: str, name: str) -> dict[str, Any]:
        doc = hold.get(key)
        if (
            not isinstance(doc, dict)
            or doc.get("event") != name
            or any(
                type(doc.get(k)) is not int or doc[k] != v for k, v in identity.items()
            )
        ):
            raise RuntimeError(
                f"missing or mismatched {name} evidence (seq/conn_id/generation)"
            )
        return doc

    held = event("held", "fault-held")
    if held.get("operation") != operation:
        raise RuntimeError("fault-held operation mismatch")
    if _uint(held.get("handle"), 16, "handle") != fault_handle(
        handles, operation, role
    ):
        raise RuntimeError("fault-held handle mismatch")
    if _uint(held.get("value_len"), 16, "value_len", minimum=0) != len(requested):
        raise RuntimeError("fault-held value_len mismatch")
    held_at = _uint(held.get("timestamp_us"), 64, "held timestamp_us", minimum=0)
    if held_at < connected["timestamp_us"]:
        raise RuntimeError("fault-held precedes peer-connected")
    if held_only:
        return
    _require_ack(hold.get("resolve_ack"), "resolve-fault", identity)
    terminal = event("terminal", "fault-completed")
    if (
        _uint(terminal.get("timestamp_us"), 64, "terminal timestamp_us", minimum=0)
        < held_at
    ):
        raise RuntimeError("fault-completed precedes fault-held")
    if (
        type(terminal.get("outcome")) is not int
        or terminal["outcome"] != FAULT_OUTCOME_CODE[decision]
    ):
        raise RuntimeError("terminal outcome mismatch")
    if terminal.get("decision") != decision:
        raise RuntimeError("terminal decision mismatch")
    att_code = REJECT_ATT_RESULT if decision == "reject" else 0
    if type(terminal.get("att_code")) is not int or terminal["att_code"] != att_code:
        raise RuntimeError("terminal att_code mismatch")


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
        self.connected: dict[str, Any] | None = None
        self.arm_ack: dict[str, Any] | None = None
        self.resolve_ack: dict[str, Any] | None = None
        self.held_event: dict[str, Any] | None = None
        self.terminal_event: dict[str, Any] | None = None

    def _timeout(self) -> float:
        return _remaining(self._deadline)

    def require_connection(self) -> int:
        # A disable scene first publishes on this same connection, before arming.
        self._guard()
        if self.connected is None:
            event = self._controller.wait_connected(timeout=self._timeout())
            if not isinstance(event, dict) or event.get("event") != "peer-connected":
                raise RuntimeError("missing peer_hold peer-connected event")
            # peer_hex is a raw radio identity and must never enter driver evidence.
            self.connected = {
                k: event.get(k)
                for k in ("event", "generation", "conn_id", "timestamp_us")
            }
        conn_id = _require_connection(
            self.connected,
            self._controller.generation,
            persistent=self._controller.spec.persistent,
        )
        self._guard()
        return conn_id

    def arm(self) -> None:
        if self.seq is not None:
            raise RuntimeError("peer hold already armed")
        if (self.operation, self.role, self.decision) not in FAULT_SPECS.values():
            raise RuntimeError("unsupported peer_hold operation/role/decision")
        fault_handle(self._controller.handles, self.operation, self.role)
        conn_id = self.require_connection()
        req = FaultRequest(
            operation=self.operation,
            role=self.role,
            decision=self.decision,
            att_error_code=REJECT_ATT_RESULT,
            hold_ms=30_000,
            defer=True,
        )
        self.seq, self.arm_ack = self._controller.arm_fault(
            req, conn_id=conn_id, timeout=self._timeout()
        )
        _uint(self.seq, 32, "seq")
        _require_ack(
            self.arm_ack,
            "arm-fault",
            {
                "seq": self.seq,
                "conn_id": conn_id,
                "generation": self._controller.generation,
            },
        )
        self._guard()

    def require_held(self) -> None:
        if self.seq is None:
            raise RuntimeError("cannot verify fault hold before arming")
        self._guard()
        if self.held_event is None:
            self.held_event = self._controller.wait_fault_held(
                self.seq, timeout=self._timeout()
            )
        self._check_trace(self.operation, self.decision, held_only=True)
        self._guard()

    def resolve(self, decision: str) -> None:
        if self.seq is None or self.connected is None or self.held_event is None:
            raise RuntimeError("cannot resolve before fault-held confirmation")
        if decision != self.decision:
            raise RuntimeError("peer hold decision mismatch")
        if self.terminal_event is not None or self.resolve_ack is not None:
            raise RuntimeError("peer hold already resolved")
        self.require_held()
        try:
            self.terminal_event = self._controller.resolve_fault(
                self.seq,
                conn_id=self.connected["conn_id"],
                decision=decision,
                att_error_code=REJECT_ATT_RESULT if decision == "reject" else 0,
                timeout=self._timeout(),
            )
        finally:
            # The ACK may have arrived even if the terminal wait failed.
            self.resolve_ack = self._controller.resolve_ack
        self._guard()
        self.require_receipt(self.operation, decision)

    def _check_trace(
        self, operation: str, decision: str, *, held_only: bool = False
    ) -> None:
        require_fault_trace(
            self.evidence(),
            expected=(operation, self.role, decision),
            generation=self._controller.generation,
            persistent=self._controller.spec.persistent,
            handles=self._controller.handles,
            requested=self.requested,
            target_uuid=self.target_uuid,
            held_only=held_only,
        )

    def require_receipt(self, expected_op: str, expected_decision: str) -> None:
        self._check_trace(expected_op, expected_decision)

    def evidence(self) -> dict[str, Any]:
        return {
            "role": self.role,
            "target_uuid": self.target_uuid,
            "operation": self.operation,
            "decision": self.decision,
            # FaultHeld reports only value_len. These bytes are intent, not an ATT capture.
            "requested_hex": self.requested.hex(),
            "value_capture": "length-only",
            "seq": self.seq,
            "connected": self.connected,
            "arm_ack": self.arm_ack,
            "resolve_ack": self.resolve_ack,
            "held": self.held_event,
            "terminal": self.terminal_event,
        }


__all__ = [
    "_NativePeerHold",
    "_ccc_request",
    "_peer_hold_spec",
    "_remaining",
    "fault_decision",
    "fault_handle",
    "require_fault_close",
    "require_fault_trace",
    "require_scene_generation",
]
