"""BLEngine scene coordination over an nrfix-owned BTP session."""

from __future__ import annotations

import signal
import time
from pathlib import Path
from typing import TYPE_CHECKING

from nrfix.btp.commands import GAP, BtpCommandError
from nrfix.btp.gap import (
    GAP_DEVICE_CONNECTED,
    GAP_DEVICE_DISCONNECTED,
)
from nrfix.btp.protocol import BtpFrame
from nrfix.fixture.direct import COORDINATION_POLL_INTERVAL
from nrfix.fixture.direct import (
    DirectFixture as FixtureSessionDriver,
)

from tools.scenes import handoffs

if TYPE_CHECKING:
    from nrfix.fixture.session import FixtureSession

#: How long one coordinated fixture step may wait for the host before it gives up. Generous on
#: purpose: the host is a scene driving a real phone, not a race against the radio.
COORDINATION_BUDGET_SECONDS = 240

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

    def _guard_coordination(self, deadline: float | None = None) -> None:
        if self.stop_requested:
            raise RuntimeError("fixture coordination stopped by owner")
        if deadline is not None and time.monotonic() >= deadline:
            raise TimeoutError("fixture coordination deadline exceeded")

    def _wait_for_marker(self, path: Path, deadline: float, label: str) -> None:
        while not path.is_file():
            if self.stop_requested or time.monotonic() >= deadline:
                raise TimeoutError(f"timed out waiting for {label}")
            time.sleep(COORDINATION_POLL_INTERVAL)
        # A stop can race the marker, including one already present on entry.
        self._guard_coordination(deadline)

    def _ack(self, path: Path, deadline: float | None = None) -> None:
        self._guard_coordination(deadline)
        path.write_text("ready\n", encoding="ascii")

    def run_subscription_coordination(
        self,
        coordination_path: Path,
        value_role: str = "updates",
    ) -> None:
        enabled = coordination_path / handoffs.Marker.SUBSCRIPTION_ENABLED
        disabled = coordination_path / handoffs.Marker.SUBSCRIPTION_DISABLED
        applied = coordination_path / "value-applied"
        post_disable = coordination_path / "post-disable-triggered"
        deadline = time.monotonic() + COORDINATION_BUDGET_SECONDS
        self._wait_for_marker(enabled, deadline, "host subscription enable")
        self.publish_notification(value_role, deadline=deadline)
        self._ack(applied, deadline)
        self._wait_for_marker(disabled, deadline, "host subscription disable")
        self._ack(post_disable, deadline)

    @staticmethod
    def _is_gap_event(event: BtpFrame, opcode: int) -> bool:
        return event.service == GAP and event.opcode == opcode

    def run_host_close_coordination(self, coordination_path: Path) -> None:
        generation_0 = coordination_path / "generation-0"
        generation_1 = coordination_path / "generation-1"
        generation_0.mkdir(parents=True, exist_ok=True)
        generation_1.mkdir(parents=True, exist_ok=True)
        subscription_enabled = generation_0 / handoffs.Marker.SUBSCRIPTION_ENABLED
        value_applied = generation_0 / "value-applied"
        active = generation_0 / "active"
        armed = generation_0 / "armed"
        host_disconnected = generation_0 / "host-disconnected"
        deadline = time.monotonic() + COORDINATION_BUDGET_SECONDS

        # Establish an event boundary before the RN runner can create the first
        # connection. Events already buffered by an earlier fixture generation
        # must not satisfy this generation's connection/disconnect checks.
        self._guard_coordination(deadline)
        self.synchronize_events(deadline=deadline)
        while self.poll_event(0) is not None:
            pass

        connected = False
        while not connected or not subscription_enabled.is_file():
            if self.stop_requested or time.monotonic() >= deadline:
                raise TimeoutError("timed out waiting for RN host-close connection")
            event = self.poll_event()
            if event is None:
                continue
            if self._is_gap_event(event, GAP_DEVICE_DISCONNECTED):
                raise BtpCommandError(
                    "nRF host-close observed GAP disconnect before first connection"
                )
            if self._is_gap_event(event, GAP_DEVICE_CONNECTED):
                connected = True

        self._guard_coordination(deadline)
        self.publish_notification("updates", deadline=deadline)
        self._ack(value_applied, deadline)

        while not active.is_file():
            if self.stop_requested or time.monotonic() >= deadline:
                raise TimeoutError("timed out waiting for RN host-close active marker")
            event = self.poll_event()
            if event is not None and self._is_gap_event(event, GAP_DEVICE_DISCONNECTED):
                raise BtpCommandError(
                    "nRF host-close observed GAP disconnect before armed ACK"
                )

        # Flush and inspect queued events before arming the runner. The host
        # schedules native reload with a short grace period after the active
        # marker; events queued across that boundary must not be lost.
        self._guard_coordination(deadline)
        self.synchronize_events(deadline=deadline)
        while (event := self.poll_event(0)) is not None:
            if self._is_gap_event(event, GAP_DEVICE_DISCONNECTED):
                raise BtpCommandError(
                    "nRF host-close observed GAP disconnect before armed ACK"
                )
        self._ack(armed, deadline)

        self._guard_coordination(deadline)
        self.synchronize_events(deadline=deadline)
        disconnected = False
        while (event := self.poll_event(0)) is not None:
            if self._is_gap_event(event, GAP_DEVICE_DISCONNECTED):
                disconnected = True
                break
        while not disconnected:
            if self.stop_requested or time.monotonic() >= deadline:
                raise TimeoutError("timed out waiting for host GAP disconnect")
            event = self.poll_event()
            disconnected = event is not None and self._is_gap_event(
                event, GAP_DEVICE_DISCONNECTED
            )
        self._ack(host_disconnected, deadline)
        self._guard_coordination(deadline)
        self.resume_advertising(deadline=deadline, expect_adoption=True)

        subscription_enabled = generation_1 / handoffs.Marker.SUBSCRIPTION_ENABLED
        value_applied = generation_1 / "value-applied"
        self._wait_for_marker(
            subscription_enabled, deadline, "RN second-generation subscription"
        )
        self.publish_notification("updates", deadline=deadline)
        self._ack(value_applied, deadline)

    def run_passive_disconnect_coordination(self, coordination_path: Path) -> None:
        subscription_enabled = coordination_path / handoffs.Marker.SUBSCRIPTION_ENABLED
        value_applied = coordination_path / "value-applied"
        connected = coordination_path / handoffs.Marker.CONNECTED
        triggered = coordination_path / "fault-triggered"
        deadline = time.monotonic() + COORDINATION_BUDGET_SECONDS
        self._wait_for_marker(
            subscription_enabled, deadline, "host notification enable"
        )
        self.publish_notification("updates", deadline=deadline)
        self._ack(value_applied, deadline)
        self._wait_for_marker(connected, deadline, "host connection")

        self.drop_peer(deadline=min(deadline, time.monotonic() + 30))
        self._ack(triggered, deadline)
        # The host must observe the unrequested end before asking us to resume.
        # Hold the next connect until the controller readback has completed.
        resume = coordination_path / handoffs.Marker.RESUME
        self._wait_for_marker(resume, deadline, "recovery resume")
        if resume.read_bytes() != connected.read_bytes():
            raise RuntimeError("resume belongs to a different recovery run")
        self._guard_coordination(deadline)
        self.resume_advertising(deadline=deadline)
        self._ack(coordination_path / "recovery-ready", deadline)
        self._ack(
            coordination_path / handoffs.applied(handoffs.Marker.RESUME), deadline
        )

    def run_auto_connect_coordination(self, coordination_path: Path) -> None:
        """Withdraw the peer, then bring it back, on the host's cue.

        A *standing* connect can only be proven this way: the App asks for a link while nothing is
        advertising, so a link that comes up afterwards can only have come from the platform
        watching for the peer. Each step is acknowledged with its own marker, so a plan never has
        to guess how long the radio took.
        """
        deadline = time.monotonic() + COORDINATION_BUDGET_SECONDS
        self._wait_for_marker(
            coordination_path / handoffs.Marker.PEER_WITHDRAW,
            deadline,
            "the host to withdraw the peer",
        )
        self.withdraw_advertising(deadline=deadline)
        self._ack(
            coordination_path / handoffs.applied(handoffs.Marker.PEER_WITHDRAW),
            deadline,
        )
        self._wait_for_marker(
            coordination_path / handoffs.Marker.PEER_RETURN,
            deadline,
            "the host to return the peer",
        )
        self.resume_advertising(deadline=deadline, expect_adoption=True)
        self._ack(
            coordination_path / handoffs.applied(handoffs.Marker.PEER_RETURN), deadline
        )

    def run_recovery_coordination(
        self,
        coordination_path: Path,
        cycles: int = 3,
        first_cycle: int = 0,
        wait_for_next_disconnect: bool = True,
    ) -> None:
        if cycles < 1:
            raise ValueError("recovery coordination requires at least one cycle")

        def wait_for(path: Path, label: str) -> None:
            self._wait_for_marker(path, time.monotonic() + 90, f"RN recovery {label}")

        if first_cycle < 0:
            raise ValueError("recovery first cycle must not be negative")

        for cycle in range(first_cycle, first_cycle + cycles):
            directory = coordination_path / f"cycle-{cycle}"
            directory.mkdir(parents=True, exist_ok=True)
            self._ack(directory / handoffs.Marker.FIXTURE_READY)
            wait_for(
                directory / handoffs.Marker.SUBSCRIPTION_ENABLED, "subscription enable"
            )
            self.publish_notification("updates", deadline=time.monotonic() + 90)
            self._ack(directory / "value-applied")
            wait_for(directory / handoffs.Marker.CONNECTED, "value observation")
            self.drop_peer(deadline=time.monotonic() + 30)
            self._ack(directory / "fault-triggered")
            wait_for(directory / "passive-disconnected", "passive disconnect ACK")
            self.resume_advertising(
                deadline=time.monotonic() + 30, expect_adoption=True
            )
            self._ack(directory / "recovery-ready")
            wait_for(directory / "cycle-passed", "cycle completion ACK")
            if wait_for_next_disconnect and cycle < first_cycle + cycles - 1:
                deadline = time.monotonic() + 30
                while True:
                    self._guard_coordination(deadline)
                    event = self.poll_event()
                    if event is not None and self._is_gap_event(
                        event, GAP_DEVICE_DISCONNECTED
                    ):
                        break
                self.prepare_next_cycle(deadline=deadline)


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
        fixture.require_transport()

        def ready() -> None:
            state = fixture.last_advertising_state
            policy = state.policy if state is not None else "one-shot"
            print(
                "NRF52840_DIRECT_READY "
                f"profile={fixture.profile.profile_id} handles={handles} "
                f"advertising={policy}",
                flush=True,
            )

        idle = False
        shutdown_requested = False

        def stop(*_: object) -> None:
            nonlocal shutdown_requested
            shutdown_requested = True
            # An idle poll is read-only and bounded. Let it finish so its final
            # ownership check distinguishes a transport failure from normal exit.
            if not idle:
                fixture.request_stop()

        signal.signal(signal.SIGTERM, stop)
        signal.signal(signal.SIGINT, stop)
        fixture._guard_coordination()
        ready()
        if coordination_path is not None:
            fixture._guard_coordination()
            coordination_path.mkdir(parents=True, exist_ok=True)
            if coordination_mode == "notification":
                fixture.run_subscription_coordination(coordination_path)
            elif coordination_mode == "indication":
                fixture.run_subscription_coordination(
                    coordination_path, value_role="indications"
                )
            elif coordination_mode == "passive-disconnect":
                fixture.run_passive_disconnect_coordination(coordination_path)
            elif coordination_mode == "auto-connect":
                fixture.run_auto_connect_coordination(coordination_path)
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
                fixture.run_host_close_coordination(coordination_path)
            elif coordination_mode == "recovery":
                fixture.run_recovery_coordination(coordination_path)
            elif coordination_mode == "recovery-ten":
                fixture.run_recovery_coordination(coordination_path, cycles=10)
            else:
                raise ValueError(
                    f"unsupported direct RF coordination mode: {coordination_mode}"
                )
        idle = True
        while not shutdown_requested and not fixture.stop_requested:
            fixture.poll_event(0.2)
        # advertising_state() writes the policy. Shutdown diagnostics must use the cache.
        state = fixture.last_advertising_state
        if state is not None:
            print(
                "NRF52840_DIRECT_STATE "
                f"advertising={state.advertising} armed={state.armed} "
                f"restarts={state.restarts} failures={state.restart_failures} "
                f"last_error={state.last_resume_error} cached=true",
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
