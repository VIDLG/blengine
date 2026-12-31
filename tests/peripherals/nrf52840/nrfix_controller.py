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
from collections import deque
from collections.abc import Callable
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
    persistent: bool = True

    def validate(self) -> None:
        if type(self.persistent) is not bool:
            raise NativeFixtureError("native GATT persistent must be a boolean")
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
    if not isinstance(close, dict) or "event" in close:
        raise NativeFixtureError(f"{label} produced no closing inspection")

    def _is_zero_int(value: object) -> bool:
        return type(value) is int and value == 0

    if (
        not _is_zero_int(close.get("mode"))
        or not _is_zero_int(close.get("active_connections"))
        or not _is_zero_int(close.get("active_fault_rules"))
        or not _is_zero_int(close.get("active_burst_id", 0))
        or not _is_zero_int(close.get("resyncs"))
    ):
        raise NativeFixtureError(f"{label} did not return to clean idle state")
    return close


MAX_QUEUED_EVENTS = 4096
MAX_PENDING_EVENTS = 4096
MAX_RAW_LINES = 8192
MAX_RAW_CHARS = 8 * 1024 * 1024
MAX_LINE_CHARS = 16 * 1024


class NrfixGattController:
    """Own one canonical ``nrfix gatt`` process speaking full-duplex NDJSON over stdio."""

    def __init__(self, spec: GattOwnerSpec):
        spec.validate()
        self.spec = spec
        self.process: subprocess.Popen[str] | None = None
        self._events: queue.Queue[tuple[str, str | None]] = queue.Queue(
            MAX_QUEUED_EVENTS
        )
        self._reader_failure: str | None = None
        self._drained_lines: list[tuple[str, str]] = []
        self._raw_chars = 0
        self._pending_events: deque[dict[str, Any]] = deque()
        self._stdout_thread: threading.Thread | None = None
        self._stderr_thread: threading.Thread | None = None
        self._fault_thread: threading.Thread | None = None
        self._fault_error: BaseException | None = None
        self._terminal: dict[str, Any] | None = None
        self._connected: dict[str, Any] | None = None
        self._peer_seen = False
        self.generation: int | None = None
        self.handles: dict[str, int] | None = None
        self.resolve_ack: dict[str, Any] | None = None
        self._started_at: float | None = None
        self._next_seq = 1
        self._closed = False
        self._closed_event = threading.Event()
        self._state_lock = threading.RLock()
        self._lines_lock = threading.Lock()
        self._stdin_lock = threading.Lock()
        self._stderr: deque[str] = deque(maxlen=5)

    @property
    def terminal(self) -> dict[str, Any] | None:
        return self._terminal

    @property
    def conn_id(self) -> int:
        if self._connected is not None:
            conn_id = self._connected.get("conn_id")
            if type(conn_id) is not int or not 0 < conn_id <= 0xFF:
                raise NativeFixtureError("invalid native GATT peer conn_id")
            return conn_id
        return 1

    @property
    def raw_lines(self) -> tuple[tuple[str, str], ...]:
        with self._lines_lock:
            return tuple(self._drained_lines)

    @property
    def events(self) -> tuple[dict[str, Any], ...]:
        parsed: list[dict[str, Any]] = []
        for kind, line in self.raw_lines:
            if kind != "stdout" or not line:
                continue
            try:
                doc = json.loads(line)
            except (TypeError, ValueError):
                continue
            if isinstance(doc, dict):
                parsed.append(doc)
        return tuple(parsed)

    def _check_reader(self) -> None:
        if self._reader_failure is not None:
            raise NativeFixtureError(self._reader_failure)

    def _fail_reader(self, reason: str) -> None:
        # Failure is out of band: a full queue cannot reliably carry its own error.
        with self._lines_lock:
            if self._reader_failure is not None:
                return
            self._reader_failure = f"native GATT {reason}"
        try:
            self._events.put_nowait(("stdout", None))
        except queue.Full:
            pass  # A receiver already has a wakeup and checks failure before delivery.

    def _enqueue(self, kind: str, line: str | None) -> None:
        try:
            self._events.put_nowait((kind, line))
        except queue.Full:
            self._fail_reader("reader queue overflow")

    def _remember(self, kind: str, line: str) -> None:
        with self._lines_lock:
            if (
                len(self._drained_lines) < MAX_RAW_LINES
                and self._raw_chars + len(line) <= MAX_RAW_CHARS
            ):
                self._drained_lines.append((kind, line))
                self._raw_chars += len(line)
                return
        self._fail_reader("raw capture overflow")

    def _argv(self) -> list[str]:
        argv = [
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
        if not self.spec.persistent:
            argv.extend(("--persistent", "false"))
        return argv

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
        self._started_at = time.monotonic()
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
            while self._reader_failure is None:
                line = stream.readline(MAX_LINE_CHARS + 1)
                if not line:
                    return
                if len(line) > MAX_LINE_CHARS:
                    self._fail_reader(f"{kind} line overflow")
                    break
                line = line.rstrip("\r\n")
                self._remember(kind, line)
                self._enqueue(kind, line)
            # Never block the child on a full pipe while finish/close waits for its exit.
            while stream.read(MAX_LINE_CHARS):
                pass
        except (OSError, ValueError):
            if not self._closed_event.is_set():
                self._fail_reader(f"{kind} reader failed")
        finally:
            if kind == "stdout" and self._reader_failure is None:
                self._enqueue(kind, None)

    def _send(self, document: dict[str, Any]) -> None:
        self._check_reader()
        with self._stdin_lock:
            process = self.process
            if process is None or process.stdin is None or process.poll() is not None:
                raise NativeFixtureError("native GATT owner is not writable")
            try:
                process.stdin.write(json.dumps(document, separators=(",", ":")) + "\n")
                process.stdin.flush()
            except (OSError, ValueError) as error:
                raise NativeFixtureError(
                    "native GATT command could not be sent"
                ) from error

    def _decode_document(self, line: str) -> dict[str, Any]:
        try:
            document = json.loads(line)
        except (TypeError, ValueError) as error:
            raise NativeFixtureError(
                "native GATT emitted a non-JSON document"
            ) from error
        if not isinstance(document, dict):
            raise NativeFixtureError("native GATT emitted a non-object document")
        # Count at wire ingress, not when a caller picks a match out of pending events.
        # A reconnect can reuse both the DK's connection slot and its lease generation.
        if self.spec.persistent is False and document.get("event") == "peer-connected":
            if self._peer_seen:
                self._fail_reader("unexpected reconnect in non-persistent session")
                self._check_reader()
            self._peer_seen = True
        return document

    def _next_document(self, deadline: float) -> dict[str, Any]:
        while True:
            self._check_reader()
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise NativeFixtureError("native GATT event deadline")
            try:
                kind, line = self._events.get(timeout=remaining)
                self._check_reader()
            except queue.Empty as error:
                raise NativeFixtureError("native GATT event deadline") from error
            if kind == "stderr":
                if line:
                    with self._state_lock:
                        self._stderr.append(line)
                continue
            if line is None:
                with self._state_lock:
                    detail = "; ".join(self._stderr)
                suffix = f" (stderr: {detail})" if detail else ""
                raise NativeFixtureError(
                    f"native GATT owner exited before its event{suffix}"
                )
            if not line:
                continue
            return self._decode_document(line)

    def _next(self, deadline: float) -> dict[str, Any]:
        document = self._next_document(deadline)
        if not isinstance(document.get("event"), str):
            raise NativeFixtureError("native GATT emitted an invalid event")
        return document

    def _pop_pending(
        self, predicate: Callable[[dict[str, Any]], bool]
    ) -> dict[str, Any] | None:
        self._check_reader()
        with self._state_lock:
            for index, queued in enumerate(self._pending_events):
                if predicate(queued):
                    del self._pending_events[index]
                    return queued
            return None

    def _buffer_unmatched(self, event: dict[str, Any]) -> None:
        with self._state_lock:
            if event.get("event") == "fault-completed":
                self._terminal = event
            if len(self._pending_events) >= MAX_PENDING_EVENTS:
                self._fail_reader(
                    f"unmatched event queue overflow: exceeded {MAX_PENDING_EVENTS} events"
                )
                self._check_reader()
            self._pending_events.append(event)

    def _drain_unread_into_pending(self) -> None:
        """Move any already-queued wire events into `_pending_events` before sending a command.

        Prevents stale unread events from a prior operation from being mistaken for the fresh
        reply to the command about to be sent.
        """
        with self._state_lock:
            while True:
                self._check_reader()
                try:
                    kind, line = self._events.get_nowait()
                except queue.Empty:
                    return
                if kind == "stderr":
                    if line:
                        self._stderr.append(line)
                    continue
                if line is None:
                    raise NativeFixtureError("native GATT owner exited before command")
                if not line:
                    continue
                document = self._decode_document(line)
                if not isinstance(document.get("event"), str):
                    raise NativeFixtureError("native GATT emitted an invalid event")
                self._buffer_unmatched(document)

    def _wait_fresh_event(
        self,
        predicate: Callable[[dict[str, Any]], bool],
        *,
        label: str,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        deadline = time.monotonic() + (
            timeout if timeout is not None else self.spec.seconds
        )
        while True:
            event = self._next(deadline)
            if predicate(event):
                return event
            if event.get("event") == "finished":
                raise NativeFixtureError(
                    f"native GATT finished before {label} completed"
                )
            self._buffer_unmatched(event)

    def wait_event(self, name: str, *, timeout: float | None = None) -> dict[str, Any]:
        buffered = self._pop_pending(lambda e: e.get("event") == name)
        if buffered is not None:
            return buffered
        deadline = time.monotonic() + (
            timeout if timeout is not None else self.spec.seconds
        )
        while True:
            event = self._next(deadline)
            if event["event"] == name:
                return event
            if name != "finished" and event["event"] == "finished":
                raise NativeFixtureError(f"native GATT finished before {name} arrived")
            self._buffer_unmatched(event)

    def wait_advertising(self, *, timeout: float | None = None) -> dict[str, Any]:
        event = self.wait_event("advertising", timeout=timeout)
        self.generation = event.get("generation")
        return event

    def wait_connected(self, *, timeout: float | None = None) -> dict[str, Any]:
        self._connected = self.wait_event("peer-connected", timeout=timeout)
        return self._connected

    def wait_disconnected(self, *, timeout: float | None = None) -> dict[str, Any]:
        return self.wait_event("peer-disconnected", timeout=timeout)

    def query_state(self, *, timeout: float | None = None) -> dict[str, Any]:
        self._drain_unread_into_pending()
        self._send({"op": "query-state"})
        return self._wait_fresh_event(
            lambda e: e.get("event") == "state", label="query-state", timeout=timeout
        )

    def renew_lease(
        self, lease_seconds: int = 120, *, timeout: float | None = None
    ) -> dict[str, Any]:
        self._drain_unread_into_pending()
        self._send({"op": "renew-lease", "lease_seconds": lease_seconds})
        return self._wait_fresh_event(
            lambda e: e.get("event") == "ack" and e.get("op") == "renew-lease",
            label="renew-lease",
            timeout=timeout,
        )

    def _send_and_wait_ack_and_event(
        self,
        command: dict[str, Any],
        *,
        ack_predicate: Callable[[dict[str, Any]], bool],
        event_predicate: Callable[[dict[str, Any]], bool],
        timeout: float | None = None,
        drain: bool = True,
    ) -> dict[str, Any]:
        """Send one command and wait for its fresh ack + pushed radio event in either order.

        Unlike ``wait_event()``, never consumes stale events buffered before ``command`` was sent,
        and preserves unrelated concurrent events in ``_pending_events``.
        """
        if drain:
            self._drain_unread_into_pending()
        self._send(command)
        deadline = time.monotonic() + (
            timeout if timeout is not None else self.spec.seconds
        )
        got_ack = False
        matched_event: dict[str, Any] | None = None
        while not (got_ack and matched_event is not None):
            event = self._next(deadline)
            if not got_ack and ack_predicate(event):
                got_ack = True
                continue
            if matched_event is None and event_predicate(event):
                matched_event = event
                continue
            if event.get("event") == "finished":
                raise NativeFixtureError(
                    f"native GATT finished before command {command.get('op')!r} completed"
                )
            self._buffer_unmatched(event)
        return matched_event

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
        return self._send_and_wait_ack_and_event(
            {
                "op": "update-advertising",
                "local_name": local_name,
                "mfg_company_id": mfg_company_id,
                "mfg_payload_hex": mfg_payload_hex,
                "connectable": connectable,
                "tx_power_dbm": tx_power_dbm,
            },
            ack_predicate=lambda e: (
                e.get("event") == "ack" and e.get("op") == "update-advertising"
            ),
            event_predicate=lambda e: e.get("event") == "advertising-updated",
            timeout=timeout,
        )

    def mutate_gatt(
        self,
        mutation: str,
        service_uuid_hex: str,
        *,
        service_changed_handle: int = 0,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        return self._send_and_wait_ack_and_event(
            {
                "op": "mutate-gatt",
                "mutation": mutation,
                "service_uuid_hex": service_uuid_hex,
                "service_changed_handle": service_changed_handle,
            },
            ack_predicate=lambda e: e.get("event") == "gatt-mutated",
            event_predicate=lambda e: e.get("event") == "gatt-changed",
            timeout=timeout,
        )

    def publish(
        self,
        role: str,
        value: bytes,
        *,
        mode: str = "notify",
        conn_id: int | None = None,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        self._drain_unread_into_pending()
        self._send(
            {
                "op": "publish",
                "conn_id": self.conn_id if conn_id is None else conn_id,
                "role": role,
                "mode": mode,
                "value_hex": value.hex(),
            }
        )
        return self._wait_fresh_event(
            lambda e: e.get("event") == "ack" and e.get("op") == "publish",
            label="publish",
            timeout=timeout,
        )

    def end_link(
        self,
        *,
        conn_id: int | None = None,
        reason: int = 0x13,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        """Request a board-initiated GAP disconnect and wait for fresh ``peer-disconnected``."""
        target_conn = self.conn_id if conn_id is None else conn_id

        def _matches_disconnect(event: dict[str, Any]) -> bool:
            if event.get("event") != "peer-disconnected":
                return False
            ev_conn = event.get("conn_id")
            return ev_conn is None or ev_conn == target_conn

        event = self._send_and_wait_ack_and_event(
            {
                "op": "end-link",
                "conn_id": target_conn,
                "reason": reason,
            },
            ack_predicate=lambda e: (
                e.get("event") == "ack" and e.get("op") == "end-link"
            ),
            event_predicate=_matches_disconnect,
            timeout=timeout,
        )
        with self._state_lock:
            self._connected = None
        return event

    def arm_fault(
        self,
        request: FaultRequest,
        *,
        conn_id: int | None = None,
        timeout: float | None = None,
    ) -> tuple[int, dict[str, Any]]:
        """Send ``arm-fault`` and wait for fresh ``ack``; return ``(seq, ack_event)``."""
        self.resolve_ack = None
        target_conn = self.conn_id if conn_id is None else conn_id
        with self._state_lock:
            seq = self._next_seq
            self._next_seq += 1
        self._drain_unread_into_pending()
        if any(
            event.get("event") in ("fault-held", "fault-completed")
            and event.get("seq") == seq
            for event in self._pending_events
        ):
            raise NativeFixtureError("native GATT stale fault event before arm-fault")
        self._send(request.document(conn_id=target_conn, seq=seq))
        ack = self._wait_fresh_event(
            lambda e: e.get("event") == "ack" and e.get("op") == "arm-fault",
            label="arm-fault",
            timeout=timeout,
        )
        return seq, ack

    def wait_fault_held(
        self, seq: int, *, timeout: float | None = None
    ) -> dict[str, Any]:
        """Wait for the board's ``fault-held`` confirmation for ``seq``."""
        buffered_held = self._pop_pending(
            lambda e: e.get("event") == "fault-held" and e.get("seq") == seq
        )
        if buffered_held is not None:
            return buffered_held
        buffered_done = self._pop_pending(
            lambda e: e.get("event") == "fault-completed" and e.get("seq") == seq
        )
        if buffered_done is not None:
            self._terminal = buffered_done
            raise NativeFixtureError(
                "native GATT fault completed before fault-held confirmation"
            )
        deadline = time.monotonic() + (
            timeout if timeout is not None else self.spec.seconds
        )
        while True:
            event = self._next(deadline)
            name = event["event"]
            if name == "fault-held" and event.get("seq") == seq:
                return event
            if name == "fault-completed":
                if event.get("seq") == seq:
                    with self._state_lock:
                        self._terminal = event
                    raise NativeFixtureError(
                        "native GATT fault completed before fault-held confirmation"
                    )
                self._buffer_unmatched(event)
                continue
            if name == "finished":
                raise NativeFixtureError("native GATT finished before fault-held")
            self._buffer_unmatched(event)

    def resolve_fault(
        self,
        seq: int,
        *,
        decision: str,
        att_error_code: int = 0,
        conn_id: int | None = None,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        """Send ``resolve-fault`` for a held request and consume both its ``ack`` and ``fault-completed``."""
        self.resolve_ack = None
        if decision not in {"commit", "reject"}:
            raise NativeFixtureError(f"unsupported resolve decision: {decision!r}")
        if decision == "reject" and att_error_code not in VALID_ATT_ERRORS:
            raise NativeFixtureError("native GATT ATT error code is not supported")
        target_conn = self.conn_id if conn_id is None else conn_id
        self._drain_unread_into_pending()
        buffered_done = self._pop_pending(
            lambda e: e.get("event") == "fault-completed" and e.get("seq") == seq
        )
        if buffered_done is not None:
            self._terminal = buffered_done
            raise NativeFixtureError(
                f"native GATT fault {seq} already completed before resolve-fault: {buffered_done}"
            )
        command = {
            "op": "resolve-fault",
            "conn_id": target_conn,
            "seq": seq,
            "decision": decision,
            "att_error_code": att_error_code if decision == "reject" else 0,
        }

        def matches_ack(event: dict[str, Any]) -> bool:
            if event.get("event") != "ack" or event.get("op") != "resolve-fault":
                return False
            self.resolve_ack = event
            return True

        completed = self._send_and_wait_ack_and_event(
            command,
            ack_predicate=matches_ack,
            event_predicate=lambda e: (
                e.get("event") == "fault-completed"
                and type(e.get("seq")) is int
                and e["seq"] == seq
            ),
            timeout=timeout,
            drain=False,
        )
        self._terminal = completed
        return completed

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
        deadline = time.monotonic() + (
            timeout if timeout is not None else self.spec.seconds
        )

        def remaining() -> float:
            budget = deadline - time.monotonic()
            if budget <= 0:
                raise NativeFixtureError("native GATT fault deadline")
            return budget

        def mark(path: Path | None) -> None:
            if path is not None:
                temporary = path.with_name(path.name + ".tmp")
                temporary.write_text("ready\n", encoding="ascii")
                temporary.replace(path)

        seq, _ = self.arm_fault(request, conn_id=target_conn, timeout=remaining())
        mark(ack_marker)
        if request.defer:
            self.wait_fault_held(seq, timeout=remaining())
            terminal = self.resolve_fault(
                seq,
                conn_id=target_conn,
                decision=request.decision,
                att_error_code=request.att_error_code,
                timeout=remaining(),
            )
        else:
            # Immediate faults can complete before the arm ACK is read.
            def matches(event: dict[str, Any]) -> bool:
                return (
                    event.get("event") == "fault-completed"
                    and type(event.get("seq")) is int
                    and event["seq"] == seq
                )

            terminal = self._pop_pending(matches) or self._wait_fresh_event(
                matches, label="fault-completed", timeout=remaining()
            )
            self._terminal = terminal
        self._check_reader()
        mark(terminal_ack_marker)
        return terminal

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
                        if self._closed_event.is_set():
                            return
                        if time.monotonic() >= deadline:
                            raise NativeFixtureError(
                                "native GATT handoff marker deadline"
                            )
                        self._closed_event.wait(0.05)
                if self._closed_event.is_set():
                    return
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
        self._check_reader()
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
        rem = deadline - time.monotonic()
        if rem <= 0:
            raise NativeFixtureError("native GATT finish deadline exceeded")
        self.wait_event("finished", timeout=rem)
        # Skip any trailing async wire events emitted concurrently with shutdown and read
        # the closing WireInspection document (which carries `mode` and no `event` field).
        while True:
            doc = self._next_document(deadline)
            if isinstance(doc.get("event"), str):
                self._buffer_unmatched(doc)
                continue
            final = doc
            break
        rem = deadline - time.monotonic()
        if rem <= 0:
            raise NativeFixtureError("native GATT finish exit deadline exceeded")
        self._wait_exit(timeout=rem)
        # Child exit can precede the last stdout/stderr pump iteration.
        for thread in (self._stdout_thread, self._stderr_thread):
            if thread is not None:
                thread.join(timeout=max(0.0, deadline - time.monotonic()))
                if thread.is_alive():
                    raise NativeFixtureError(
                        "native GATT finish reader deadline exceeded"
                    )
        self._check_reader()
        return final

    def close(self) -> None:
        self._closed_event.set()
        process, self.process = self.process, None
        if process is None:
            return
        try:
            if process.poll() is None:
                try:
                    with self._stdin_lock:
                        if process.stdin is not None:
                            try:
                                process.stdin.write('{"op":"finish"}\n')
                                process.stdin.flush()
                                process.stdin.close()
                            except (OSError, ValueError):
                                pass
                    process.wait(timeout=10.0)
                except subprocess.TimeoutExpired:
                    stop(process, grace=3)
                except BaseException:
                    stop(process, grace=3)
                    raise
        finally:
            with self._stdin_lock:
                if process.stdin is not None:
                    try:
                        process.stdin.close()
                    except (OSError, ValueError):
                        pass
            for thread in (
                self._stdout_thread,
                self._stderr_thread,
                self._fault_thread,
            ):
                if thread is not None and thread.is_alive():
                    thread.join(timeout=1.0)
            for stream in (process.stdout, process.stderr):
                if stream is not None:
                    try:
                        stream.close()
                    except (OSError, ValueError, RuntimeError):
                        pass
            self._closed = True

    def __enter__(self) -> Self:
        self.start()
        return self

    def __exit__(self, _type: object, error: object, _tb: object) -> None:
        self.close()
        if error is None:
            self._check_reader()


NativeGattOwner = NrfixGattController

__all__ = [
    "FaultRequest",
    "GattOwnerSpec",
    "NativeFixtureError",
    "NativeGattOwner",
    "NrfixGattController",
    "require_clean_close",
]
