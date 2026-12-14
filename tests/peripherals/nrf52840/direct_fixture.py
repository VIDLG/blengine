"""BLEngine scene coordination over an nrftest-owned BTP session."""

from __future__ import annotations

import signal
import time
from collections.abc import Callable
from pathlib import Path
from typing import TYPE_CHECKING

#: How long one coordinated fixture step may wait for the host before it gives up. Generous on
#: purpose: the host is a scene driving a real phone, not a race against the radio.
COORDINATION_BUDGET_SECONDS = 240
from tests.peripherals.nrftest_fixture.btp_commands import GAP, BtpCommandError
from tests.peripherals.nrftest_fixture.btp_protocol import BtpFrame
from tests.peripherals.nrftest_fixture.gap_commands import (
    GAP_DEVICE_CONNECTED,
    GAP_DEVICE_DISCONNECTED,
)
from tests.peripherals.nrftest_fixture.gatt_commands import (
    tester_characteristic_native_permissions,
)

from tools.scenes import handoffs

if TYPE_CHECKING:
    from tests.peripherals.nrftest_fixture.fixture_session import FixtureSession


from tests.peripherals.nrftest_fixture.direct_fixture import COORDINATION_POLL_INTERVAL
from tests.peripherals.nrftest_fixture.direct_fixture import (
    DirectFixture as FixtureSessionDriver,
)

COORDINATION_MODES = (
    "notification",
    "indication",
    "passive-disconnect",
    "auto-connect",
    "host-close",
    "recovery",
    "recovery-ten",
    "desktop-write-reject",
    "desktop-ccc-enable-reject",
    "desktop-ccc-disable-reject",
)


def require_v2_coordination(mode: str, directory: str | Path | None) -> None:
    """Reject an unsupported or incomplete handoff before opening the fixture."""
    if mode not in COORDINATION_MODES:
        raise ValueError(f"unsupported direct RF coordination mode: {mode}")
    if mode != "notification" and not directory:
        raise ValueError(f"{mode} requires --coordination-path")
    if directory and mode.startswith("desktop-ccc-"):
        from . import desktop_ccc_fault

        desktop_ccc_fault.load_control(Path(directory), expected_mode=mode)


class DirectFixture(FixtureSessionDriver):
    """Add only the file handoffs used by BLEngine test hosts."""

    def run_subscription_coordination(
        self,
        coordination_path: Path,
        handles: dict[str, int],
        value_role: str = "updates",
    ) -> None:
        enabled = coordination_path / handoffs.Marker.SUBSCRIPTION_ENABLED
        disabled = coordination_path / handoffs.Marker.SUBSCRIPTION_DISABLED
        applied = coordination_path / "value-applied"
        post_disable = coordination_path / "post-disable-triggered"
        deadline = time.monotonic() + 240
        while not enabled.is_file():
            if self._stop_requested or time.monotonic() >= deadline:
                raise TimeoutError("timed out waiting for host subscription enable")
            time.sleep(COORDINATION_POLL_INTERVAL)
        self._gatt.set_value(handles[value_role], self._profile.notification_value)
        applied.write_text("ready\n", encoding="ascii")
        while not disabled.is_file():
            if self._stop_requested or time.monotonic() >= deadline:
                raise TimeoutError("timed out waiting for host subscription disable")
            time.sleep(COORDINATION_POLL_INTERVAL)
        post_disable.write_text("ready\n", encoding="ascii")

    def run_subscription_soak_coordination(
        self,
        coordination_path: Path,
        handles: dict[str, int],
        value_role: str,
        cycles: int,
    ) -> None:
        """Coordinate repeated subscriptions while keeping this fixture alive."""
        if cycles < 1:
            raise ValueError("subscription soak requires at least one cycle")
        for cycle in range(1, cycles + 1):
            self._gatt.set_value(handles["read-write"], b"\x00")
            cycle_path = coordination_path / f"cycle-{cycle}"
            cycle_path.mkdir(parents=True, exist_ok=True)
            enabled = cycle_path / handoffs.Marker.SUBSCRIPTION_ENABLED
            disabled = cycle_path / handoffs.Marker.SUBSCRIPTION_DISABLED
            applied = cycle_path / "value-applied"
            post_disable = cycle_path / "post-disable-triggered"
            deadline = time.monotonic() + 240
            while not enabled.is_file():
                if self._stop_requested or time.monotonic() >= deadline:
                    raise TimeoutError(
                        f"timed out waiting for host subscription enable in cycle {cycle}"
                    )
                time.sleep(COORDINATION_POLL_INTERVAL)
            self._gatt.set_value(handles[value_role], self._profile.notification_value)
            applied.write_text("ready\\n", encoding="ascii")
            while not disabled.is_file():
                if self._stop_requested or time.monotonic() >= deadline:
                    raise TimeoutError(
                        f"timed out waiting for host subscription disable in cycle {cycle}"
                    )
                time.sleep(COORDINATION_POLL_INTERVAL)
            post_disable.write_text("ready\\n", encoding="ascii")
            while True:
                if self._stop_requested or time.monotonic() >= deadline:
                    raise TimeoutError(
                        f"timed out waiting for host disconnect in cycle {cycle}"
                    )
                event = self._next_coordination_event()
                if event is not None and self._is_gap_event(
                    event, GAP_DEVICE_DISCONNECTED
                ):
                    break
            self._start_advertising()

    @staticmethod
    def _is_gap_event(event: BtpFrame, opcode: int) -> bool:
        return event.service == 1 and event.opcode == opcode

    def _next_coordination_event(self) -> BtpFrame | None:
        return self._session.pop_event() or self._session.poll_event(
            COORDINATION_POLL_INTERVAL
        )

    def run_host_close_coordination(
        self, coordination_path: Path, handles: dict[str, int]
    ) -> None:
        generation_0 = coordination_path / "generation-0"
        generation_1 = coordination_path / "generation-1"
        generation_0.mkdir(parents=True, exist_ok=True)
        generation_1.mkdir(parents=True, exist_ok=True)
        subscription_enabled = generation_0 / handoffs.Marker.SUBSCRIPTION_ENABLED
        value_applied = generation_0 / "value-applied"
        active = generation_0 / "active"
        armed = generation_0 / "armed"
        host_disconnected = generation_0 / "host-disconnected"
        deadline = time.monotonic() + 240

        # Establish an event boundary before the RN runner can create the first
        # connection. Events already buffered by an earlier fixture generation
        # must not satisfy this generation's connection/disconnect checks.
        self._gatt.get_attributes()
        while self._session.pop_event() is not None:
            pass

        connected = False
        while not connected or not subscription_enabled.is_file():
            if self._stop_requested or time.monotonic() >= deadline:
                raise TimeoutError("timed out waiting for RN host-close connection")
            event = self._next_coordination_event()
            if event is None:
                continue
            if self._is_gap_event(event, GAP_DEVICE_DISCONNECTED):
                raise BtpCommandError(
                    "nRF host-close observed GAP disconnect before first connection"
                )
            if self._is_gap_event(event, GAP_DEVICE_CONNECTED):
                if len(event.payload) < 7:
                    raise BtpCommandError(
                        "nRF host-close received malformed GAP connected event"
                    )
                connected = True

        self._gatt.set_value(handles["updates"], self._profile.notification_value)
        value_applied.write_text("ready\n", encoding="ascii")

        while not active.is_file():
            if self._stop_requested or time.monotonic() >= deadline:
                raise TimeoutError("timed out waiting for RN host-close active marker")
            event = self._next_coordination_event()
            if event is not None and self._is_gap_event(event, GAP_DEVICE_DISCONNECTED):
                raise BtpCommandError(
                    "nRF host-close observed GAP disconnect before armed ACK"
                )

        # Flush and inspect queued events before arming the runner. The host
        # schedules native reload with a short grace period after the active
        # marker; events queued across that boundary must not be lost.
        self._gatt.get_attributes()
        while (event := self._session.pop_event()) is not None:
            if self._is_gap_event(event, GAP_DEVICE_DISCONNECTED):
                raise BtpCommandError(
                    "nRF host-close observed GAP disconnect before armed ACK"
                )
        armed.write_text("ready\n", encoding="ascii")

        self._gatt.get_attributes()
        disconnected = False
        while (event := self._session.pop_event()) is not None:
            if self._is_gap_event(event, GAP_DEVICE_DISCONNECTED):
                disconnected = True
                break
        while not disconnected:
            if self._stop_requested or time.monotonic() >= deadline:
                raise TimeoutError("timed out waiting for host GAP disconnect")
            event = self._next_coordination_event()
            disconnected = event is not None and self._is_gap_event(
                event, GAP_DEVICE_DISCONNECTED
            )
        host_disconnected.write_text("ready\n", encoding="ascii")
        self._start_advertising()

        subscription_enabled = generation_1 / handoffs.Marker.SUBSCRIPTION_ENABLED
        value_applied = generation_1 / "value-applied"
        while not subscription_enabled.is_file():
            if self._stop_requested or time.monotonic() >= deadline:
                raise TimeoutError(
                    "timed out waiting for RN second-generation subscription"
                )
            time.sleep(COORDINATION_POLL_INTERVAL)
        self._gatt.set_value(handles["updates"], self._profile.notification_value)
        value_applied.write_text("ready\n", encoding="ascii")

    def run_passive_disconnect_coordination(
        self, coordination_path: Path, handles: dict[str, int]
    ) -> None:
        subscription_enabled = coordination_path / handoffs.Marker.SUBSCRIPTION_ENABLED
        value_applied = coordination_path / "value-applied"
        connected = coordination_path / handoffs.Marker.CONNECTED
        triggered = coordination_path / "fault-triggered"
        deadline = time.monotonic() + 240
        while not subscription_enabled.is_file():
            if self._stop_requested or time.monotonic() >= deadline:
                raise TimeoutError("timed out waiting for host notification enable")
            time.sleep(COORDINATION_POLL_INTERVAL)
        self._gatt.set_value(handles["updates"], self._profile.notification_value)
        value_applied.write_text("ready\n", encoding="ascii")
        while not connected.is_file():
            if self._stop_requested or time.monotonic() >= deadline:
                raise TimeoutError("timed out waiting for host connection")
            time.sleep(COORDINATION_POLL_INTERVAL)

        self.drop_peer(deadline=min(deadline, time.monotonic() + 30))
        triggered.write_text("ready\n", encoding="ascii")
        # The host must observe the unrequested end before asking us to resume.
        # Hold the next connect until the controller readback has completed.
        resume = coordination_path / handoffs.Marker.RESUME
        while not resume.is_file():
            if self._stop_requested or time.monotonic() >= deadline:
                raise TimeoutError("timed out waiting for recovery resume")
            time.sleep(COORDINATION_POLL_INTERVAL)
        if resume.read_bytes() != connected.read_bytes():
            raise RuntimeError("resume belongs to a different recovery run")
        self.resume_advertising(deadline=deadline)
        (coordination_path / "recovery-ready").write_text("ready\n", encoding="ascii")
        (coordination_path / handoffs.applied(handoffs.Marker.RESUME)).write_text(
            "ready\n", encoding="ascii"
        )

    def run_auto_connect_coordination(
        self, coordination_path: Path, handles: dict[str, int]
    ) -> None:
        """Withdraw the peer, then bring it back, on the host's cue.

        A *standing* connect can only be proven this way: the App asks for a link while nothing is
        advertising, so a link that comes up afterwards can only have come from the platform
        watching for the peer. Each step is acknowledged with its own marker, so a plan never has
        to guess how long the radio took.
        """
        _ = handles
        deadline = time.monotonic() + COORDINATION_BUDGET_SECONDS
        while not (coordination_path / handoffs.Marker.PEER_WITHDRAW).is_file():
            if self._stop_requested or time.monotonic() >= deadline:
                raise TimeoutError(
                    "timed out waiting for the host to withdraw the peer"
                )
            time.sleep(COORDINATION_POLL_INTERVAL)
        self._gap.stop_advertising()
        (
            coordination_path / handoffs.applied(handoffs.Marker.PEER_WITHDRAW)
        ).write_text("ready\n", encoding="ascii")
        while not (coordination_path / handoffs.Marker.PEER_RETURN).is_file():
            if self._stop_requested or time.monotonic() >= deadline:
                raise TimeoutError("timed out waiting for the host to return the peer")
            time.sleep(COORDINATION_POLL_INTERVAL)
        self._start_advertising()
        (coordination_path / handoffs.applied(handoffs.Marker.PEER_RETURN)).write_text(
            "ready\n", encoding="ascii"
        )

    def run_cancellation_coordination(
        self,
        root: Path,
        handles: dict[str, int],
        *,
        parent_guard: Callable[[], None] = lambda: None,
        preparation: dict[str, object] | None = None,
    ) -> None:
        """Capture one remote read on the existing leased session, never prelaunch ARM."""
        import os
        from dataclasses import asdict

        from tests.peripherals.nrftest_fixture.fault_control import (
            Decision,
            FaultController,
            Phase,
            cleanup_ready,
            encode_status,
            read_completed,
            ticket_document,
        )

        from .cancellation_control import (
            POLL_SECONDS,
            RELEASE_BUDGET,
            read_document,
            require_multifunction,
            validate_preparation,
            verify_control,
            write_document,
        )

        plan = require_multifunction(self._fixture_session)
        control = verify_control(root, plan, (os.getpid(), os.getpgid(0)))
        directory = root / control.directory
        directory.mkdir(exist_ok=True)
        rw = next(c for c in self._profile.characteristics if c.role == "read-write")
        if rw.initial_value != b"\x00" or rw.permissions != 0x03:
            raise ValueError("cancellation requires ordinary RW with initial 00")
        target = handles["read-write"]
        evidence = {
            "schema_version": 2,
            "control": asdict(control),
            "session_id": plan.session_id,
            "contract_sha256": plan.contract_sha256,
            "profile_sha256": plan.profile_sha256,
            "resource_identity": plan.resource_identity,
            "fixture_pid": os.getpid(),
            "fixture_pgid": os.getpgid(0),
            "target_uuid": rw.uuid,
            "target_handle": target,
            "release_budget_seconds": RELEASE_BUDGET,
            "status": "running",
            "boundaries": [],
            "cleanup_errors": [],
        }
        if preparation is not None:
            evidence["preparation"] = preparation
        fault = FaultController(self._session, plan.session_id)
        ticket = None
        armed_at = 0.0
        peer = None
        closing = disconnected = False

        def record(boundary: str, status=None, **fields: object) -> None:
            if ticket is not None:
                fields["ticket"] = ticket_document(ticket)
            if status is not None:
                fields["status_wire"] = encode_status(status).hex()
            evidence["boundaries"].append(
                {"boundary": boundary, "monotonic": time.monotonic(), **fields}
            )
            write_document(directory / "physical-evidence.json", evidence)

        def guard(*, active: bool = False) -> None:
            parent_guard()
            self._transport.require()
            if self._stop_requested or (directory / "abort").exists():
                raise RuntimeError("cancellation barrier aborted by owner")
            if active and time.monotonic() >= armed_at + RELEASE_BUDGET:
                raise TimeoutError(
                    "cancellation missed pre-native-watchdog resolution budget"
                )

        def drain() -> None:
            nonlocal disconnected
            for _ in range(256):
                event = self._session.pop_event()
                if event is None:
                    break
                if event.service != GAP or event.opcode not in (
                    GAP_DEVICE_CONNECTED,
                    GAP_DEVICE_DISCONNECTED,
                ):
                    continue
                if (
                    type(event.service) is not int
                    or type(event.opcode) is not int
                    or type(event.index) is not int
                    or event.index != 0
                    or type(event.payload) is not bytes
                    or len(event.payload)
                    != (13 if event.opcode == GAP_DEVICE_CONNECTED else 7)
                    or event.payload[0] not in range(4)
                ):
                    raise RuntimeError("malformed cancellation GAP peer event")
                observed = (event.payload[1:7][::-1].hex(), event.payload[0])
                if event.opcode == GAP_DEVICE_CONNECTED:
                    if peer is not None or self._connected_peers:
                        raise RuntimeError(
                            "foreign or duplicate cancellation GAP connection"
                        )
                    self._connected_peers.add(observed)
                else:
                    if observed not in self._connected_peers or (
                        peer is not None and observed != peer
                    ):
                        raise RuntimeError(
                            "foreign or duplicate cancellation GAP disconnect"
                        )
                    if peer is not None and not closing:
                        raise RuntimeError("cancellation peer disconnected during hold")
                    self._connected_peers.remove(observed)
                    disconnected = peer is not None
            else:
                raise RuntimeError("cancellation GAP backlog did not reach idle")
            if peer is not None and self._connected_peers != (
                set() if disconnected else {peer}
            ):
                raise RuntimeError("cancellation GAP peer changed during hold/close")

        def request(phase: str, deadline: float, *, active: bool = False) -> None:
            path = directory / f"request-{phase}.json"
            while True:
                guard(active=active)
                if time.monotonic() >= deadline:
                    raise TimeoutError(f"missing cancellation request: {phase}")
                if path.exists():
                    if read_document(path) != asdict(control):
                        raise ValueError("cancellation request generation/token drift")
                    return
                time.sleep(POLL_SECONDS)

        def status(*, active: bool = True):
            guard(active=active)
            snapshot = fault.status(ticket)
            guard(active=active)
            drain()
            return snapshot

        def signal(phase: str) -> None:
            write_document(directory / f"signal-{phase}.json", asdict(control))

        try:
            request("arm", time.monotonic() + 300)
            attributes = self._gatt.get_attributes(attribute_uuid=rw.uuid)
            if (
                len(attributes) != 1
                or attributes[0].handle != target
                or attributes[0].uuid != rw.uuid
                or attributes[0].permissions
                != tester_characteristic_native_permissions(rw.permissions)
            ):
                raise RuntimeError(
                    "cancellation target does not match provider profile/ATT handle"
                )
            drain()
            if len(self._connected_peers) != 1:
                raise RuntimeError("cancellation requires exactly one GAP peer")
            peer = next(iter(self._connected_peers))
            before = self._gatt.get_attribute_value(target)
            if before.att_response != 0 or before.value != rw.initial_value:
                raise RuntimeError("cancellation before value mismatch")
            if preparation is not None:
                limits = fault.require_idle()
                guard()
                drain()
                validate_preparation(
                    preparation,
                    evidence,
                    boot_nonce=limits.boot_nonce,
                    armed_at=time.monotonic(),
                )
            armed_at = time.monotonic()
            peer_wire = bytes([peer[1]]) + bytes.fromhex(peer[0])[::-1]
            ticket = fault.arm_read(target, before.value, peer_wire).ticket
            snapshot = status()
            if snapshot.phase is not Phase.ARMED:
                raise RuntimeError("cancellation ARM did not reach exact ARMED")
            record("armed", snapshot, monotonic=armed_at, peer=list(peer))
            signal("armed")
            request("read-dispatched", armed_at + RELEASE_BUDGET, active=True)
            while True:
                snapshot = status()
                if snapshot.phase is Phase.HELD:
                    break
                if snapshot.phase is not Phase.ARMED:
                    raise RuntimeError("read never reached HELD")
                time.sleep(POLL_SECONDS)
            record("held", snapshot, peer=list(peer))
            signal("held")
            request("release", armed_at + RELEASE_BUDGET, active=True)
            snapshot = status()
            if snapshot.phase is not Phase.HELD:
                raise RuntimeError("read no longer HELD before RESOLVE")
            record("still-held", snapshot, peer=list(peer))
            fault.resolve(ticket, Decision.COMMIT)
            guard(active=True)
            record("resolve-dispatched")
            resolution_deadline = min(armed_at + RELEASE_BUDGET, time.monotonic() + 2)
            while True:
                snapshot = status()
                if time.monotonic() >= resolution_deadline:
                    raise TimeoutError("cancellation normal read resolution deadline")
                if read_completed(snapshot):
                    break
                if snapshot.phase is Phase.RETIRED:
                    raise RuntimeError(
                        "cancellation read did not complete NORMAL_NO_COMMIT"
                    )
                time.sleep(POLL_SECONDS)
            record("read-completed", snapshot, peer=list(peer))
            signal("released")
            deadline = time.monotonic() + 60
            while not (directory / "done").exists():
                guard()
                if time.monotonic() >= deadline:
                    raise TimeoutError("cancellation ledger/close did not finish")
                time.sleep(POLL_SECONDS)
            closing = True
            deadline = time.monotonic() + 3
            while True:
                snapshot = status(active=False)
                if time.monotonic() >= deadline:
                    raise TimeoutError("cancellation peer did not disconnect on close")
                if not read_completed(snapshot):
                    raise RuntimeError("cancellation retained read receipt drift")
                if disconnected:
                    break
                time.sleep(POLL_SECONDS)
            limits = fault.require_idle()
            guard()
            drain()
            verify_control(root, plan, (os.getpid(), os.getpgid(0)))
            if (
                limits.peer_present
                or limits.boot_nonce != ticket.boot_nonce
                or time.monotonic() >= deadline
            ):
                raise RuntimeError("cancellation final live idle/boot/deadline drift")
            evidence["status"] = "passed"
            record("closed", snapshot, hold_inactive=True, peer_count=0)
        except BaseException as error:
            evidence["status"] = "failed"
            evidence["primary_error"] = str(error)
            try:
                if ticket is not None:
                    # Cleanup never renews the fault deadline and never mutates a
                    # disconnected owner. A stale receipt blocks further mutation.
                    deadline = time.monotonic() + 7
                    snapshot = fault.status(ticket)
                    limits = fault.get_limits()
                    if time.monotonic() >= deadline:
                        raise TimeoutError("fault cleanup inspection deadline")
                    if (
                        snapshot.phase in (Phase.ARMED, Phase.HELD)
                        and limits.peer_present
                    ):
                        if (
                            limits.boot_nonce != ticket.boot_nonce
                            or limits.peer != snapshot.peer
                            or (
                                limits.connection_epoch,
                                limits.bearer_epoch,
                                limits.database_epoch,
                            )
                            != (
                                ticket.connection_epoch,
                                ticket.bearer_epoch,
                                ticket.database_epoch,
                            )
                        ):
                            raise RuntimeError(
                                "refusing cleanup of a foreign fault owner"
                            )
                        fault.abort(ticket)
                    while True:
                        snapshot = fault.status(ticket)
                        if time.monotonic() >= deadline:
                            raise TimeoutError("fault cleanup did not retire")
                        if cleanup_ready(snapshot):
                            break
                        time.sleep(POLL_SECONDS)
                    record("cleanup", snapshot, hold_inactive=True)
            except (
                OSError,
                ValueError,
                RuntimeError,
                EOFError,
                TimeoutError,
            ) as cleanup_error:
                evidence["cleanup_errors"] = [str(cleanup_error)]
                error.add_note(f"fault cleanup failed: {cleanup_error}")
            try:
                write_document(directory / "physical-evidence.json", evidence)
                write_document(
                    directory / "failure.json",
                    {"control": asdict(control), "error": str(error)},
                )
            except (OSError, ValueError, RuntimeError) as publication_error:
                error.add_note(
                    f"physical failure evidence publication failed: {publication_error}"
                )
            raise

    def run_recovery_coordination(
        self,
        coordination_path: Path,
        handles: dict[str, int],
        cycles: int = 3,
        first_cycle: int = 0,
        wait_for_next_disconnect: bool = True,
    ) -> None:
        if cycles < 1:
            raise ValueError("recovery coordination requires at least one cycle")

        def wait_for(path: Path, label: str) -> None:
            deadline = time.monotonic() + 90
            while not path.is_file():
                if self._stop_requested or time.monotonic() >= deadline:
                    raise TimeoutError(f"timed out waiting for RN recovery {label}")
                time.sleep(COORDINATION_POLL_INTERVAL)

        if first_cycle < 0:
            raise ValueError("recovery first cycle must not be negative")

        for cycle in range(first_cycle, first_cycle + cycles):
            directory = coordination_path / f"cycle-{cycle}"
            directory.mkdir(parents=True, exist_ok=True)
            (directory / "fixture-ready").write_text("ready\n", encoding="ascii")
            wait_for(
                directory / handoffs.Marker.SUBSCRIPTION_ENABLED, "subscription enable"
            )
            self._gatt.set_value(handles["updates"], self._profile.notification_value)
            (directory / "value-applied").write_text("ready\n", encoding="ascii")
            wait_for(directory / handoffs.Marker.CONNECTED, "value observation")
            self._gatt.get_attributes()
            peer: tuple[str, int] | None = None
            while (event := self._session.pop_event()) is not None:
                if (
                    event.service == GAP
                    and event.opcode == GAP_DEVICE_CONNECTED
                    and len(event.payload) >= 7
                ):
                    peer = (event.payload[1:7][::-1].hex(), event.payload[0])
            if peer is None:
                raise BtpCommandError(
                    f"cycle {cycle} GAP connected event did not expose a peer"
                )
            self._gap.disconnect(*peer)
            (directory / "fault-triggered").write_text("ready\n", encoding="ascii")
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline and not self._stop_requested:
                event = self._session.pop_event() or self._session.poll_event(0.2)
                if (
                    event is not None
                    and event.service == 1
                    and event.opcode == GAP_DEVICE_DISCONNECTED
                ):
                    break
            else:
                raise TimeoutError(
                    f"cycle {cycle} fixture did not observe GAP disconnect"
                )
            wait_for(directory / "passive-disconnected", "passive disconnect ACK")
            self._start_advertising()
            (directory / "recovery-ready").write_text("ready\n", encoding="ascii")
            wait_for(directory / "cycle-passed", "cycle completion ACK")
            if wait_for_next_disconnect and cycle < first_cycle + cycles - 1:
                deadline = time.monotonic() + 30
                while time.monotonic() < deadline and not self._stop_requested:
                    event = self._session.pop_event() or self._session.poll_event(0.2)
                    if (
                        event is not None
                        and event.service == 1
                        and event.opcode == GAP_DEVICE_DISCONNECTED
                    ):
                        break
                else:
                    raise TimeoutError(
                        f"cycle {cycle} recovery disconnect was not observed by fixture"
                    )
                self._start_advertising()


def serve(
    port: str,
    profile_path: Path,
    coordination_path: Path | None = None,
    coordination_mode: str = "notification",
    *,
    fixture_session: FixtureSession | None = None,
) -> None:
    require_v2_coordination(coordination_mode, coordination_path)
    fixture = DirectFixture(port, profile_path, fixture_session=fixture_session)
    primary: BaseException | None = None
    try:
        handles = fixture.start()
        fixture._transport.require()

        def ready() -> None:
            state = fixture._advertising_state
            policy = state.policy if state is not None else "one-shot"
            print(
                "NRF52840_DIRECT_READY "
                f"profile={fixture._profile.profile_id} handles={handles} "
                f"advertising={policy}",
                flush=True,
            )

        signal.signal(
            signal.SIGTERM, lambda *_: setattr(fixture, "_stop_requested", True)
        )
        signal.signal(
            signal.SIGINT, lambda *_: setattr(fixture, "_stop_requested", True)
        )
        ready()
        if coordination_path is not None:
            coordination_path.mkdir(parents=True, exist_ok=True)
            if coordination_mode == "notification":
                fixture.run_subscription_coordination(coordination_path, handles)
            elif coordination_mode == "indication":
                fixture.run_subscription_coordination(
                    coordination_path, handles, value_role="indications"
                )
            elif coordination_mode == "passive-disconnect":
                fixture.run_passive_disconnect_coordination(coordination_path, handles)
            elif coordination_mode == "auto-connect":
                fixture.run_auto_connect_coordination(coordination_path, handles)
            elif coordination_mode == "desktop-write-reject":
                from . import desktop_fault

                desktop_fault.run(fixture, coordination_path, handles)
            elif coordination_mode in (
                "desktop-ccc-enable-reject",
                "desktop-ccc-disable-reject",
            ):
                from . import desktop_ccc_fault

                desktop_ccc_fault.run(
                    fixture, coordination_path, handles, mode=coordination_mode
                )
            elif coordination_mode == "host-close":
                fixture.run_host_close_coordination(coordination_path, handles)
            elif coordination_mode == "recovery":
                fixture.run_recovery_coordination(coordination_path, handles)
            elif coordination_mode == "recovery-ten":
                fixture.run_recovery_coordination(coordination_path, handles, cycles=10)
            else:
                raise ValueError(
                    f"unsupported direct RF coordination mode: {coordination_mode}"
                )
        fixture._transport.require()
        while not fixture._stop_requested:
            fixture._transport.require()
            event = fixture._session.pop_event() or fixture._session.poll_event(0.2)
            if event is not None:
                fixture._observe_gap_event(event)
        if fixture._fixture_session is not None:
            # Best-effort diagnostics, never evidence: report what the image itself says about
            # the declared advertising policy and how many disconnects it resumed.
            try:
                state = fixture.advertising_state()
            except BaseException as error:  # noqa: BLE001 - diagnostics must not mask exit
                print(f"NRF52840_DIRECT_STATE unavailable: {error}", flush=True)
            else:
                print(
                    "NRF52840_DIRECT_STATE "
                    f"advertising={state.advertising} armed={state.armed} "
                    f"restarts={state.restarts} failures={state.restart_failures} "
                    f"last_error={state.last_resume_error}",
                    flush=True,
                )
    except BaseException as error:
        primary = error
        raise
    finally:
        try:
            fixture.stop()
        except BaseException as cleanup_error:
            if primary is None:
                raise
            primary.add_note(f"direct fixture cleanup failed: {cleanup_error}")
