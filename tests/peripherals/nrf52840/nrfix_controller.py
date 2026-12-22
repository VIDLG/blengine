"""Shared single-protocol Rust ``nrfix gatt`` controller for Layer 2 Python orchestration.

Used by both desktop/Tauri (`tools/desktop/native_*.py`) and mobile (`tools/rf/`) orchestrators.
Speaks the canonical full-duplex COBS + CRC-32 NDJSON protocol (`nrfix/crates/nrfix/src/wire_session.rs`),
matching Layer 1 (`tests/rf-rust/src/fixture.rs`) 1:1. Characteristic and CCCD handles are resolved
dynamically by `nrfix` from the board's live `Hello.handles`.
"""

from __future__ import annotations

import json
import queue
import subprocess
import threading
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Self

from tools.io.digest import sha256_file
from tools.io.host_command import stop

VALID_ROLES = frozenset(
    {"read-write", "updates", "indications", "read-only", "write-only", "description"}
)
VALID_ATT_ERRORS = frozenset(
    (*range(0x01, 0x14), *range(0x80, 0xA0), *range(0xE0, 0x100))
)
# Matches `nrfix_protocol::wire::FaultDecision` numeric discriminant emitted in `fault-completed`.
FAULT_OUTCOME_CODE: dict[str, int] = {"commit": 1, "reject": 2}


class NativeFixtureError(RuntimeError):
    """The Rust fixture owner did not produce the required bounded event sequence."""


@dataclass(frozen=True)
class GattOwnerSpec:
    """Pinned inputs for one canonical single-protocol ``nrfix gatt`` owner."""

    cli: Path
    cli_sha256: str
    manifest: Path
    manifest_sha256: str
    port: str
    probe_serial: str
    seconds: int = 120

    def validate(self) -> None:
        if not 1 <= self.seconds <= 600:
            raise NativeFixtureError(
                "native GATT lease must be between 1 and 600 seconds"
            )
        if not self.port or not self.probe_serial:
            raise NativeFixtureError(
                "native GATT requires an explicit port and probe serial"
            )
        for path, label in ((self.cli, "CLI"), (self.manifest, "manifest")):
            if not path.is_file() or path.is_symlink():
                raise NativeFixtureError(f"native GATT {label} is not a regular file")
        if sha256_file(self.cli) != self.cli_sha256:
            raise NativeFixtureError("native GATT CLI digest mismatch")
        if sha256_file(self.manifest) != self.manifest_sha256:
            raise NativeFixtureError("native GATT manifest digest mismatch")


@dataclass(frozen=True)
class FaultRequest:
    """Canonical ``arm-fault`` declaration sent over ``nrfix gatt`` stdin."""

    operation: str
    role: str
    decision: str = "reject"
    att_error_code: int = 0x0E
    hold_ms: int = 15_000
    delay_ms: int = 0
    disconnect_on_capture: bool = False
    defer: bool = False

    def document(self, *, conn_id: int = 1, seq: int = 1) -> dict[str, Any]:
        if self.operation not in {"write", "ccc", "read"}:
            raise NativeFixtureError("unsupported native GATT fault operation")
        if self.role not in VALID_ROLES:
            raise NativeFixtureError("unsupported native GATT fault role")
        if self.decision not in {"reject", "commit"}:
            raise NativeFixtureError("unsupported native GATT fault decision")
        if self.decision == "reject":
            if self.att_error_code not in VALID_ATT_ERRORS:
                raise NativeFixtureError("native GATT ATT error code is not supported")
        elif self.att_error_code != 0x0E:
            raise NativeFixtureError("custom ATT error code requires reject decision")
        if self.hold_ms <= 0:
            raise NativeFixtureError("native GATT hold_ms must be positive")
        return {
            "op": "arm-fault",
            "conn_id": conn_id,
            "seq": seq,
            "operation": self.operation,
            "role": self.role,
            "decision": "hold" if self.defer else self.decision,
            "att_error_code": self.att_error_code if self.decision == "reject" else 0,
            "delay_ms": self.delay_ms,
            "disconnect_on_capture": self.disconnect_on_capture,
            "hold_ms": self.hold_ms,
        }


def require_clean_close(close: object, label: str = "fixture") -> dict[str, Any]:
    """Verify the final WireInspection emitted by ``nrfix gatt`` is clean and idle."""
    if not isinstance(close, dict):
        raise NativeFixtureError(f"{label} produced no closing inspection")
    if (
        close.get("mode") != 0
        or close.get("active_connections") != 0
        or close.get("active_fault_rules") != 0
    ):
        raise NativeFixtureError(f"{label} did not return to clean idle state")
    return close


class NrfixGattController:
    """Own one canonical ``nrfix gatt`` process speaking full-duplex NDJSON over stdio."""

    def __init__(self, spec: GattOwnerSpec):
        spec.validate()
        self.spec = spec
        self.process: subprocess.Popen[str] | None = None
        self._events: queue.Queue[tuple[str, str]] = queue.Queue()
        self._stdout_thread: threading.Thread | None = None
        self._stderr_thread: threading.Thread | None = None
        self._fault_thread: threading.Thread | None = None
        self._fault_error: BaseException | None = None
        self._terminal: dict[str, Any] | None = None
        self._connected: dict[str, Any] | None = None
        self._next_seq = 1
        self._closed = False
        self._stderr: list[str] = []

    @property
    def terminal(self) -> dict[str, Any] | None:
        return self._terminal

    @property
    def conn_id(self) -> int:
        if self._connected and isinstance(self._connected.get("conn_id"), int):
            return int(self._connected["conn_id"])
        return 1

    @property
    def raw_lines(self) -> tuple[tuple[str, str], ...]:
        return tuple(self._drained_lines)

    @property
    def events(self) -> tuple[dict[str, Any], ...]:
        return tuple(
            json.loads(line)
            for kind, line in list(self._drained_lines)
            if kind == "stdout"
        )

    @property
    def _drained_lines(self) -> list[tuple[str, str]]:
        return getattr(self, "__lines", [])

    def _remember(self, kind: str, line: str) -> None:
        lines = getattr(self, "__lines", None)
        if lines is None:
            lines = []
            setattr(self, "__lines", lines)
        lines.append((kind, line))

    def _argv(self) -> list[str]:
        return [
            str(self.spec.cli),
            "gatt",
            "--port",
            self.spec.port,
            "--probe-serial",
            self.spec.probe_serial,
            "--manifest",
            str(self.spec.manifest),
            "--pin",
            self.spec.manifest_sha256,
            "--seconds",
            str(self.spec.seconds),
        ]

    def start(self) -> None:
        self.spec.validate()
        if self.process is not None:
            raise NativeFixtureError("native GATT owner is already started")
        try:
            process = subprocess.Popen(
                self._argv(),
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                encoding="utf-8",
                errors="replace",
                bufsize=1,
                start_new_session=True,
            )
        except OSError as error:
            raise NativeFixtureError("native GATT owner could not start") from error
        self.process = process
        self._stdout_thread = threading.Thread(
            target=self._pump, args=(process.stdout, "stdout"), daemon=True
        )
        self._stderr_thread = threading.Thread(
            target=self._pump, args=(process.stderr, "stderr"), daemon=True
        )
        self._stdout_thread.start()
        self._stderr_thread.start()

    def _pump(self, stream, kind: str) -> None:
        try:
            for line in stream:
                line = line.rstrip("\r\n")
                self._remember(kind, line)
                self._events.put((kind, line))
        finally:
            self._events.put((kind, ""))

    def _send(self, document: dict[str, Any]) -> None:
        process = self.process
        if process is None or process.stdin is None or process.poll() is not None:
            raise NativeFixtureError("native GATT owner is not writable")
        try:
            process.stdin.write(json.dumps(document, separators=(",", ":")) + "\n")
            process.stdin.flush()
        except (OSError, ValueError) as error:
            raise NativeFixtureError("native GATT command could not be sent") from error

    def _next_document(self, deadline: float) -> dict[str, Any]:
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise NativeFixtureError("native GATT event deadline")
            try:
                kind, line = self._events.get(timeout=remaining)
            except queue.Empty as error:
                raise NativeFixtureError("native GATT event deadline") from error
            if kind == "stderr":
                if line:
                    self._stderr.append(line)
                continue
            if not line:
                detail = "; ".join(self._stderr[-5:])
                suffix = f" (stderr: {detail})" if detail else ""
                raise NativeFixtureError(
                    f"native GATT owner exited before its event{suffix}"
                )
            try:
                document = json.loads(line)
            except (TypeError, ValueError) as error:
                raise NativeFixtureError(
                    "native GATT emitted a non-JSON document"
                ) from error
            if not isinstance(document, dict):
                raise NativeFixtureError("native GATT emitted a non-object document")
            return document

    def _next(self, deadline: float) -> dict[str, Any]:
        document = self._next_document(deadline)
        if not isinstance(document.get("event"), str):
            raise NativeFixtureError("native GATT emitted an invalid event")
        return document

    def wait_event(self, name: str, *, timeout: float | None = None) -> dict[str, Any]:
        deadline = time.monotonic() + (
            timeout if timeout is not None else self.spec.seconds
        )
        while True:
            event = self._next(deadline)
            if event["event"] == name:
                return event
            if event["event"] == "fault-completed":
                self._terminal = event

    def wait_advertising(self, *, timeout: float | None = None) -> dict[str, Any]:
        return self.wait_event("advertising", timeout=timeout)

    def wait_connected(self, *, timeout: float | None = None) -> dict[str, Any]:
        self._connected = self.wait_event("peer-connected", timeout=timeout)
        return self._connected

    def wait_disconnected(self, *, timeout: float | None = None) -> dict[str, Any]:
        return self.wait_event("peer-disconnected", timeout=timeout)

    def renew_lease(
        self, lease_seconds: int = 120, *, timeout: float | None = None
    ) -> dict[str, Any]:
        self._send({"op": "renew-lease", "lease_seconds": lease_seconds})
        return self._wait_ack("renew-lease", timeout=timeout)

    def update_advertising(
        self,
        local_name: str,
        *,
        connectable: bool = True,
        mfg_company_id: int = 0x0059,
        mfg_payload_hex: str = "",
        tx_power_dbm: int = 0,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        self._send(
            {
                "op": "update-advertising",
                "local_name": local_name,
                "mfg_company_id": mfg_company_id,
                "mfg_payload_hex": mfg_payload_hex,
                "connectable": connectable,
                "tx_power_dbm": tx_power_dbm,
            }
        )
        return self.wait_event("advertising-updated", timeout=timeout)

    def mutate_gatt(
        self,
        mutation: str,
        service_uuid_hex: str,
        *,
        service_changed_handle: int = 0,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        self._send(
            {
                "op": "mutate-gatt",
                "mutation": mutation,
                "service_uuid_hex": service_uuid_hex,
                "service_changed_handle": service_changed_handle,
            }
        )
        return self.wait_event("gatt-changed", timeout=timeout)

    def _wait_ack(self, op: str, *, timeout: float | None = None) -> dict[str, Any]:
        deadline = time.monotonic() + (
            timeout if timeout is not None else self.spec.seconds
        )
        while True:
            event = self._next(deadline)
            if event["event"] == "ack" and event.get("op") == op:
                return event
            if event["event"] == "fault-completed":
                self._terminal = event

    def publish(
        self,
        role: str,
        value: bytes,
        *,
        mode: str = "notify",
        conn_id: int | None = None,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        self._send(
            {
                "op": "publish",
                "conn_id": self.conn_id if conn_id is None else conn_id,
                "role": role,
                "mode": mode,
                "value_hex": value.hex(),
            }
        )
        return self._wait_ack("publish", timeout=timeout)

    def end_link(
        self,
        *,
        conn_id: int | None = None,
        reason: int = 0x13,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        """Request a board-initiated GAP disconnect and wait for ``peer-disconnected``."""
        self._send(
            {
                "op": "end-link",
                "conn_id": self.conn_id if conn_id is None else conn_id,
                "reason": reason,
            }
        )
        return self.wait_disconnected(timeout=timeout)

    def arm_fault(
        self,
        request: FaultRequest,
        *,
        conn_id: int | None = None,
        timeout: float | None = None,
    ) -> tuple[int, dict[str, Any]]:
        """Send ``arm-fault`` and wait for ``ack``; return ``(seq, ack_event)``."""
        target_conn = self.conn_id if conn_id is None else conn_id
        seq = self._next_seq
        self._next_seq += 1
        self._send(request.document(conn_id=target_conn, seq=seq))
        ack = self._wait_ack("arm-fault", timeout=timeout)
        return seq, ack

    def wait_fault_held(
        self, seq: int, *, timeout: float | None = None
    ) -> dict[str, Any]:
        """Wait for the board's ``fault-held`` confirmation for ``seq``."""
        deadline = time.monotonic() + (
            timeout if timeout is not None else self.spec.seconds
        )
        while True:
            event = self._next(deadline)
            name = event["event"]
            if name == "fault-held" and event.get("seq") == seq:
                return event
            if name == "fault-completed":
                self._terminal = event
                if event.get("seq") == seq:
                    raise NativeFixtureError(
                        "native GATT fault completed before fault-held confirmation"
                    )
            if name == "finished":
                raise NativeFixtureError("native GATT finished before fault-held")

    def resolve_fault(
        self,
        seq: int,
        *,
        decision: str,
        att_error_code: int = 0,
        conn_id: int | None = None,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        """Send ``resolve-fault`` for a held request and wait for ``fault-completed``."""
        if decision not in {"commit", "reject"}:
            raise NativeFixtureError(f"unsupported resolve decision: {decision!r}")
        if decision == "reject" and att_error_code not in VALID_ATT_ERRORS:
            raise NativeFixtureError("native GATT ATT error code is not supported")
        target_conn = self.conn_id if conn_id is None else conn_id
        self._send(
            {
                "op": "resolve-fault",
                "conn_id": target_conn,
                "seq": seq,
                "decision": decision,
                "att_error_code": att_error_code if decision == "reject" else 0,
            }
        )
        deadline = time.monotonic() + (
            timeout if timeout is not None else self.spec.seconds
        )
        while True:
            event = self._next(deadline)
            name = event["event"]
            if name == "fault-completed" and event.get("seq") == seq:
                self._terminal = event
                return event
            if name == "finished":
                raise NativeFixtureError("native GATT finished before fault-completed")

    def fault(
        self,
        request: FaultRequest,
        *,
        conn_id: int | None = None,
        timeout: float | None = None,
        ack_marker: Path | None = None,
        terminal_ack_marker: Path | None = None,
    ) -> dict[str, Any]:
        target_conn = self.conn_id if conn_id is None else conn_id
        seq = self._next_seq
        self._next_seq += 1
        self._send(request.document(conn_id=target_conn, seq=seq))
        deadline = time.monotonic() + (
            timeout if timeout is not None else self.spec.seconds
        )
        while True:
            event = self._next(deadline)
            name = event["event"]
            if name == "ack" and event.get("op") == "arm-fault":
                if ack_marker is not None:
                    temporary = ack_marker.with_name(ack_marker.name + ".tmp")
                    temporary.write_text("ready\n", encoding="ascii")
                    temporary.replace(ack_marker)
            elif name == "fault-held" and request.defer and event.get("seq") == seq:
                self._send(
                    {
                        "op": "resolve-fault",
                        "conn_id": target_conn,
                        "seq": seq,
                        "decision": request.decision,
                        "att_error_code": (
                            request.att_error_code
                            if request.decision == "reject"
                            else 0
                        ),
                    }
                )
            elif name == "fault-completed" and event.get("seq") == seq:
                self._terminal = event
                if terminal_ack_marker is not None:
                    temporary = terminal_ack_marker.with_name(
                        terminal_ack_marker.name + ".tmp"
                    )
                    temporary.write_text("ready\n", encoding="ascii")
                    temporary.replace(terminal_ack_marker)
                return event
            elif name == "finished":
                raise NativeFixtureError("native GATT finished before fault-completed")

    def arm_after_connected(
        self,
        request: FaultRequest,
        *,
        marker: Path | None = None,
        request_marker: Path | None = None,
        ack_marker: Path | None = None,
        terminal_ack_marker: Path | None = None,
        timeout: float | None = None,
    ) -> None:
        if self._fault_thread is not None:
            raise NativeFixtureError("native GATT fault worker is already running")

        def worker() -> None:
            try:
                self.wait_connected(timeout=timeout)
                wait_for = request_marker or marker
                if wait_for is not None:
                    deadline = time.monotonic() + (
                        timeout if timeout is not None else self.spec.seconds
                    )
                    while not wait_for.is_file():
                        if time.monotonic() >= deadline:
                            raise NativeFixtureError(
                                "native GATT handoff marker deadline"
                            )
                        time.sleep(0.05)
                self.fault(
                    request,
                    timeout=timeout,
                    ack_marker=ack_marker,
                    terminal_ack_marker=terminal_ack_marker,
                )
            except BaseException as error:  # noqa: BLE001 - joined by the owner
                self._fault_error = error

        self._fault_thread = threading.Thread(
            target=worker, name="nrfix-gatt-fault", daemon=True
        )
        self._fault_thread.start()

    def join_fault(self, *, timeout: float | None = None) -> None:
        thread = self._fault_thread
        if thread is None:
            raise NativeFixtureError("native GATT fault worker was not started")
        thread.join(timeout=timeout if timeout is not None else self.spec.seconds + 5)
        if thread.is_alive():
            raise NativeFixtureError("native GATT fault worker deadline")
        if self._fault_error is not None:
            error, self._fault_error = self._fault_error, None
            raise error
        if self._terminal is None:
            raise NativeFixtureError("native GATT fault produced no fault-completed")

    def _wait_exit(self, *, timeout: float | None = None) -> None:
        process = self.process
        if process is None:
            raise NativeFixtureError("native fixture owner is not started")
        try:
            code = process.wait(
                timeout=timeout if timeout is not None else self.spec.seconds + 5
            )
        except subprocess.TimeoutExpired as error:
            raise NativeFixtureError("native fixture owner did not exit") from error
        if code != 0:
            raise NativeFixtureError("native fixture owner failed")
        self._closed = True

    def finish(self, *, timeout: float | None = None) -> dict[str, Any]:
        self._send({"op": "finish"})
        deadline = time.monotonic() + (
            timeout if timeout is not None else self.spec.seconds
        )
        self.wait_event("finished", timeout=max(1.0, deadline - time.monotonic()))
        final = self._next_document(deadline)
        self._wait_exit(timeout=max(1.0, deadline - time.monotonic()))
        return final

    def close(self) -> None:
        process, self.process = self.process, None
        if process is None:
            return
        try:
            if process.poll() is None:
                if process.stdin is not None:
                    try:
                        process.stdin.write('{"op":"finish"}\n')
                        process.stdin.flush()
                        process.stdin.close()
                    except OSError:
                        pass
                try:
                    process.wait(timeout=3.0)
                except subprocess.TimeoutExpired:
                    stop(process, grace=3)
        finally:
            for stream in (process.stdin, process.stdout, process.stderr):
                if stream is not None:
                    try:
                        stream.close()
                    except OSError:
                        pass
            self._closed = True

    def __enter__(self) -> Self:
        self.start()
        return self

    def __exit__(self, *_: object) -> None:
        self.close()


NativeGattOwner = NrfixGattController

__all__ = [
    "FaultRequest",
    "GattOwnerSpec",
    "NativeFixtureError",
    "NativeGattOwner",
    "NrfixGattController",
    "require_clean_close",
]
