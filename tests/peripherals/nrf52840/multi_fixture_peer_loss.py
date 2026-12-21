"""One coordinated peer in a persistent multi-DK session."""

from __future__ import annotations

import json
import signal
import time
from builtins import BaseExceptionGroup
from dataclasses import asdict
from pathlib import Path
from types import FrameType

from nrfix.fixture.direct import DirectFixture
from nrfix.fixture.session import FixtureSession

from tools.scenes import handoffs


def drop_and_confirm_resume(
    fixture: DirectFixture, directory: Path, *, expected_peer: bytes
) -> None:
    """Leave the restart to the tester's delayed work and require a fresh success."""
    fixture.drain_events()
    before = fixture.advertising_state()
    if (
        before.policy != "persistent"
        or not before.armed
        or before.advertising
        or len(fixture.observed_peers()) != 1
    ):
        raise RuntimeError(f"expected one connected persistent peer: {before}")
    if fixture.single_observed_peer() != expected_peer:
        raise RuntimeError("persistent peer changed since subscription")
    if fixture.drop_peer(expected_peer=expected_peer) != expected_peer:
        raise RuntimeError("fixture dropped a different persistent peer")
    (directory / "fault-triggered").write_text("ready\n", encoding="ascii")

    after = confirm_resume(fixture, before)
    (directory / "resume.json").write_text(
        json.dumps({"before": asdict(before), "after": asdict(after)}) + "\n",
        encoding="utf-8",
    )
    (directory / "recovery-ready").write_text("ready\n", encoding="ascii")


def confirm_resume(fixture: DirectFixture, before):
    """Require exactly one firmware restart after the last observed connection."""
    # The GAP disconnect event precedes the firmware's deferred resume. A host
    # GAP start here races the same legacy advertiser on the single-slot DK.
    deadline = time.monotonic() + 3
    while True:
        after = fixture.advertising_state()
        if after.restart_failures != before.restart_failures:
            raise RuntimeError(f"firmware advertising resume failed: {after}")
        if after.restarts != before.restarts or time.monotonic() >= deadline:
            break
        time.sleep(0.02)
    if not (
        after.armed
        and after.advertising
        and after.restarts == before.restarts + 1
        and after.last_resume_error == 0
    ):
        raise RuntimeError(
            f"persistent advertising resume unconfirmed: {before} -> {after}"
        )
    fixture.settle_no_peer(deadline=time.monotonic() + 8)
    return after


def serve(session: FixtureSession, directory: Path, ready_marker: str) -> None:
    """Serve one attested fault peer until its owning controller stops the child."""
    if session.advertising_policy != "persistent":
        raise ValueError("peer loss requires a persistent session")
    directory.mkdir(parents=True, exist_ok=False)
    stopping = False

    def stop(_signum: int, _frame: FrameType | None) -> None:
        nonlocal stopping
        stopping = True

    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    fixture = DirectFixture(session.port, session.profile_path, fixture_session=session)
    fixture.start(deadline=time.monotonic() + 40)
    primary: BaseException | None = None
    try:
        print(f"{ready_marker} session={session.session_id}", flush=True)
        deadline = time.monotonic() + 240

        def wait_for(action: handoffs.Marker) -> None:
            while not (directory / action).is_file():
                if stopping or time.monotonic() >= deadline:
                    raise TimeoutError(f"waiting for {action}")
                fixture.drain_events()
                time.sleep(0.05)
            if stopping:
                raise InterruptedError("fixture stopped during handoff")
            fixture.require_active_session(session)

        wait_for(handoffs.Marker.SUBSCRIPTION_ENABLED)
        fixture.drain_events()
        expected_peer = fixture.single_observed_peer()
        fixture.publish_notification("updates")
        (directory / "value-applied").write_text("ready\n", encoding="ascii")
        wait_for(handoffs.Marker.CONNECTED)
        drop_and_confirm_resume(fixture, directory, expected_peer=expected_peer)
        while not stopping:
            fixture.require_active_session(session)
            fixture.drain_events()
            time.sleep(0.1)
    except BaseException as error:
        primary = error
        raise
    finally:
        try:
            # An interrupted handoff can leave the central's disconnect in flight.
            # Share one budget so teardown fits the controller's stop grace period.
            close_by = time.monotonic() + 10
            fixture.settle_no_peer(deadline=close_by)
            close = fixture.stop_advertising_and_close(deadline=close_by)
            (directory / "close.json").write_text(
                json.dumps(asdict(close)) + "\n", encoding="utf-8"
            )
        except BaseException as cleanup:
            failures = [cleanup] if primary is None else [primary, cleanup]
            try:
                # Settling can fail before passive close takes ownership of release.
                fixture.close_resources()
            except BaseException as release:
                raise BaseExceptionGroup(
                    "peer-loss resource release failed", [*failures, release]
                ) from release
            if primary is None:
                raise
            raise BaseExceptionGroup("peer loss and cleanup failed", failures) from None
