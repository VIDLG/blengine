"""Bounded Rust ``nrfix gatt`` owner for desktop RF scenes.

This module is intentionally narrower than the legacy DirectFixture provider. It owns one
already-reviewed Rust CLI process and its JSON coordination stream; it does not own the phone,
Desktop Central, evidence policy, or a second transport. A caller must provide a frozen manifest,
profile projection, opening snapshot and explicit physical endpoint.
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


class NativeFixtureError(RuntimeError):
    """The Rust fixture owner did not produce the required bounded event sequence."""


@dataclass(frozen=True)
class GattOwnerSpec:
    """Pinned inputs for one native Rust fixture owner."""

    cli: Path
    cli_sha256: str
    manifest: Path
    manifest_sha256: str
    profile: Path
    port: str
    probe_serial: str
    opening_snapshot: str
    seconds: int = 60
    command: str = "gatt"

    def validate(self) -> None:
        if self.command not in {"gatt", "end-link", "serve-once"}:
            raise NativeFixtureError("unsupported native fixture command")
        if not 1 <= self.seconds <= 60:
            raise NativeFixtureError(
                "native GATT window must be between 1 and 60 seconds"
            )
        if not self.port or not self.probe_serial:
            raise NativeFixtureError(
                "native GATT requires an explicit port and probe serial"
            )
        if len(self.opening_snapshot) != 64:
            raise NativeFixtureError(
                "native GATT requires a canonical opening snapshot"
            )
        for path, label in (
            (self.cli, "CLI"),
            (self.manifest, "manifest"),
            (self.profile, "profile"),
        ):
            if not path.is_file() or path.is_symlink():
                raise NativeFixtureError(f"native GATT {label} is not a regular file")
        if sha256_file(self.cli) != self.cli_sha256:
            raise NativeFixtureError("native GATT CLI digest mismatch")
        if sha256_file(self.manifest) != self.manifest_sha256:
            raise NativeFixtureError("native GATT manifest digest mismatch")


@dataclass(frozen=True)
class FaultRequest:
    """Exact fault declaration sent after the Central link is observed."""

    operation: str
    role: str
    before: bytes
    requested: bytes
    decision: str = "reject"
    arm_ms: int = 5_000
    hold_ms: int = 30_000
    defer: bool = False
    att_error_code: int = 0x0E

    def document(self) -> dict[str, Any]:
        if self.operation not in {"write", "ccc", "read"}:
            raise NativeFixtureError("unsupported native GATT fault operation")
        if self.role not in {
            "read-write",
            "updates",
            "indications",
            "read-only",
            "write-only",
            "description",
        }:
            raise NativeFixtureError("unsupported native GATT fault role")
        if self.decision not in {"reject", "commit"}:
            raise NativeFixtureError("unsupported native GATT fault decision")
        if not 0x01 <= self.att_error_code <= 0xFF:
            raise NativeFixtureError("native GATT ATT error code is outside u8")
        if self.att_error_code not in (
            *range(0x01, 0x14),
            *range(0x80, 0xA0),
            *range(0xE0, 0x100),
        ):
            raise NativeFixtureError("native GATT ATT error code is not supported")
        if self.decision != "reject" and self.att_error_code != 0x0E:
            raise NativeFixtureError("custom ATT error code requires reject decision")
        if self.operation == "read" and self.requested:
            raise NativeFixtureError("a read fault cannot carry a requested value")
        if self.operation == "ccc" and (
            len(self.before) != 2 or len(self.requested) != 2
        ):
            raise NativeFixtureError(
                "a CCC fault requires two-byte before/requested values"
            )
        if self.arm_ms <= 0 or self.hold_ms <= 0:
            raise NativeFixtureError("native GATT fault windows must be positive")
        return {
            "op": "fault",
            "operation": self.operation,
            "role": self.role,
            "decision": self.decision,
            **(
                {"att_error_code": self.att_error_code}
                if self.att_error_code != 0x0E
                else {}
            ),
            "before": self.before.hex(),
            "requested": self.requested.hex(),
            "arm_ms": self.arm_ms,
            "hold_ms": self.hold_ms,
            "defer": self.defer,
        }


class NativeGattOwner:
    """Own one Rust GATT process and serialize its JSON event/command protocol."""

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
        self._closed = False
        self._stderr: list[str] = []

    @property
    def terminal(self) -> dict[str, Any] | None:
        return self._terminal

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
        # Tests and diagnostics may inspect only already-seen lines; event parsing remains
        # single-consumer and does not remove anything from the event queue.
        return getattr(self, "__lines", [])

    def _remember(self, kind: str, line: str) -> None:
        lines = getattr(self, "__lines", None)
        if lines is None:
            lines = []
            setattr(self, "__lines", lines)
        lines.append((kind, line))

    def _argv(self) -> list[str]:
        argv = [
            str(self.spec.cli),
            self.spec.command,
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
        if self.spec.command in {"gatt", "end-link"}:
            argv.extend(("--profile", str(self.spec.profile)))
        argv.extend(("--expect-snapshot", self.spec.opening_snapshot))
        if self.spec.command == "serve-once":
            argv.append("--events")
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
                raise NativeFixtureError("native GATT owner exited before its event")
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
            if event["event"] == "terminal":
                self._terminal = event

    def wait_connected(self, *, timeout: float | None = None) -> dict[str, Any]:
        self._connected = self.wait_event("connected", timeout=timeout)
        return self._connected

    def publish(
        self,
        role: str,
        value: bytes,
        *,
        expect: str = "notify",
        timeout: float | None = None,
    ) -> dict[str, Any]:
        self._send(
            {
                "op": "publish",
                "role": role,
                "expect": expect,
                "value": value.hex(),
            }
        )
        deadline = time.monotonic() + (
            timeout if timeout is not None else self.spec.seconds
        )
        while True:
            event = self._next(deadline)
            if event["event"] == "publication":
                return event
            if event["event"] == "terminal":
                self._terminal = event

    def end_link_stream(
        self,
        *,
        approval_marker: Path,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        connected = self._connected or self.wait_connected(timeout=timeout)
        binding = connected.get("binding_sha256")
        if not isinstance(binding, str):
            link = connected.get("connection")
            binding = link.get("binding_sha256") if isinstance(link, dict) else None
        if not isinstance(binding, str):
            raise NativeFixtureError("native END_LINK connected event has no binding")
        deadline = time.monotonic() + (
            timeout if timeout is not None else self.spec.seconds
        )
        while not approval_marker.is_file():
            if time.monotonic() >= deadline:
                raise NativeFixtureError("native END_LINK approval marker deadline")
            time.sleep(0.05)
        self._send({"op": "end-link", "binding_sha256": binding})
        self.wait_event("link-ended", timeout=timeout)
        self._send({"op": "finish"})
        self.wait_event("finished", timeout=timeout)
        final = self._next_document(deadline)
        self._wait_exit(timeout=timeout)
        return final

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

    def end_link(
        self,
        *,
        approval_marker: Path | None = None,
        timeout: float | None = None,
    ) -> tuple[dict[str, Any], dict[str, Any]]:
        connected = self.wait_connected(timeout=timeout)
        if approval_marker is not None:
            deadline = time.monotonic() + (
                timeout if timeout is not None else self.spec.seconds
            )
            while not approval_marker.is_file():
                if time.monotonic() >= deadline:
                    raise NativeFixtureError("native END_LINK approval marker deadline")
                time.sleep(0.05)
        link = connected.get("connection")
        if not isinstance(link, dict) or not isinstance(
            link.get("binding_sha256"), str
        ):
            raise NativeFixtureError("native END_LINK connected event has no binding")
        self._send({"op": "end-link", "binding_sha256": link["binding_sha256"]})
        final = self._next_document(
            time.monotonic() + (timeout if timeout is not None else self.spec.seconds)
        )
        self._wait_exit(timeout=timeout)
        return connected, final

    def drop_peer(
        self, binding_sha256: str, *, timeout: float | None = None
    ) -> dict[str, Any]:
        """Ask the peripheral to drop the exact observed peer and confirm its restart."""
        self._send({"op": "drop-peer", "binding_sha256": binding_sha256})
        deadline = time.monotonic() + (
            timeout if timeout is not None else self.spec.seconds
        )
        while True:
            event = self._next(deadline)
            if event["event"] == "peer-drop-requested":
                if event.get("binding_sha256") != binding_sha256:
                    raise NativeFixtureError("native peer drop binding mismatch")
                return event
            if event["event"] == "terminal":
                self._terminal = event

    def finish_observation(self, *, timeout: float | None = None) -> dict[str, Any]:
        final = self._next_document(
            time.monotonic() + (timeout if timeout is not None else self.spec.seconds)
        )
        self._wait_exit(timeout=timeout)
        return final

    def observe_once(self, *, timeout: float | None = None) -> dict[str, Any]:
        self.wait_event("advertising", timeout=timeout)
        return self.finish_observation(timeout=timeout)

    def fault(
        self,
        request: FaultRequest,
        *,
        timeout: float | None = None,
        ack_marker: Path | None = None,
        terminal_ack_marker: Path | None = None,
    ) -> dict[str, Any]:
        self._send(request.document())
        deadline = time.monotonic() + (
            timeout if timeout is not None else self.spec.seconds
        )
        while True:
            event = self._next(deadline)
            name = event["event"]
            if name == "armed" and ack_marker is not None:
                temporary = ack_marker.with_name(ack_marker.name + ".tmp")
                temporary.write_text("ready\n", encoding="ascii")
                temporary.replace(ack_marker)
            elif name == "held" and request.defer:
                ticket = event.get("ticket-sha256")
                if not isinstance(ticket, str):
                    raise NativeFixtureError("native GATT HELD event has no ticket")
                self._send({"op": "release", "ticket_sha256": ticket})
            elif name == "terminal":
                self._terminal = event
                if terminal_ack_marker is not None:
                    temporary = terminal_ack_marker.with_name(
                        terminal_ack_marker.name + ".tmp"
                    )
                    temporary.write_text("ready\n", encoding="ascii")
                    temporary.replace(terminal_ack_marker)
                return event
            elif name == "finished":
                raise NativeFixtureError("native GATT finished before fault terminal")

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
            target=worker, name="nrfix-desktop-fault", daemon=True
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
            raise NativeFixtureError("native GATT fault produced no terminal")

    def finish(self, *, timeout: float | None = None) -> dict[str, Any]:
        self._send({"op": "finish"})
        self.wait_event("finished", timeout=timeout)
        final = self._next_document(
            time.monotonic() + (timeout if timeout is not None else self.spec.seconds)
        )
        self._wait_exit(timeout=timeout)
        return final

    def finish_or_closed(self, *, timeout: float | None = None) -> dict[str, Any]:
        """Accept a zero-exit owner that already emitted its final idle inspection."""
        process = self.process
        if process is None:
            raise NativeFixtureError("native fixture owner is not started")
        if process.poll() is None:
            return self.finish(timeout=timeout)
        try:
            code = process.wait(
                timeout=timeout if timeout is not None else self.spec.seconds + 5
            )
        except subprocess.TimeoutExpired as error:
            raise NativeFixtureError("native fixture owner did not exit") from error
        if code != 0:
            raise NativeFixtureError("native fixture owner failed")
        if self._stdout_thread is not None:
            self._stdout_thread.join(timeout=1)
        self._closed = True
        for kind, line in reversed(self._drained_lines):
            if kind != "stdout":
                continue
            try:
                document = json.loads(line)
            except (TypeError, ValueError):
                continue
            if (
                isinstance(document, dict)
                and isinstance(document.get("idle"), bool)
                and isinstance(document.get("observation_enabled"), bool)
            ):
                return document
        raise NativeFixtureError(
            "native fixture owner exited without a final idle inspection"
        )

    def close(self) -> None:
        process, self.process = self.process, None
        if process is None:
            return
        try:
            if process.poll() is None:
                stop(process, grace=2)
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


__all__ = ["FaultRequest", "GattOwnerSpec", "NativeFixtureError", "NativeGattOwner"]
