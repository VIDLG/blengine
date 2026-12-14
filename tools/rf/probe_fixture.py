"""Direct, separately leased DKs shared by mobile probes."""

from __future__ import annotations

import os
import time
from collections.abc import Callable
from contextlib import ExitStack
from dataclasses import asdict, dataclass
from pathlib import Path

from tests.peripherals.nrftest_fixture import fixture_session, resource_lease
from tests.peripherals.nrftest_fixture.direct_fixture import DirectFixture
from tests.peripherals.nrftest_fixture.fault_control import ArmedHold, Decision, Phase

from tests.peripherals.nrf52840 import desktop_session
from tools.io.capture import publish_new_json
from tools.rf.fixture import preflight_fixture


@dataclass
class Peer:
    target: fixture_session.FixtureSession
    lease: resource_lease.DeviceLease
    fixture: DirectFixture

    def check(self) -> None:
        self.lease.require(*self.target.resource_identity.split(":", 1))
        self.fixture.require_active_session(self.target)
        fixture_session.verify_receipt(
            self.target, fixture_identity=(os.getpid(), os.getpgid(0))
        )

    def close(self, path: Path) -> None:
        deadline = time.monotonic() + 30
        try:
            self.fixture.settle_no_peer(deadline=deadline)
            closed = self.fixture.stop_advertising_and_close(deadline=deadline)
        except BaseException:
            self.fixture.close_resources()
            raise
        publish_new_json(path, asdict(closed))
        if (
            closed.session_id != self.target.session_id
            or closed.resource_identity != self.target.resource_identity
            or closed.advertising_inactive is not True
            or closed.resources_closed is not True
        ):
            raise RuntimeError("invalid passive fixture close proof")


def prepare_peers(
    stack: ExitStack, output: Path, identities: dict[str, str]
) -> dict[str, tuple[fixture_session.FixtureSession, resource_lease.DeviceLease]]:
    """Pin both slots before installing the candidate or starting either fixture."""
    for identity in identities.values():
        kind, serial = identity.split(":", 1)
        if resource_lease.canonical_identity(kind, serial) != identity:
            raise ValueError("canonical DK resource identity required")
    if len(set(identities.values())) != len(identities):
        raise ValueError("distinct authorized DK identities required")
    config = desktop_session.LOCAL_CONFIG_PATH
    targets = {}
    ports = set()
    for slot, identity in identities.items():
        inputs = desktop_session.resolve_inputs(config, slot)
        if (
            inputs.port in ports
            or resource_lease.identity_for_port(inputs.port) != identity
        ):
            raise RuntimeError(
                f"dk_{slot} port differs from authorization or is shared"
            )
        ports.add(inputs.port)
        preflight_fixture(
            fixture_contract=inputs.contract,
            fixture_profile=inputs.profile,
            service_uuid=inputs.service_uuid,
        )
        lease = stack.enter_context(
            resource_lease.port_lease(
                inputs.port, purpose=f"managed RF probe dk_{slot}"
            )
        )
        lease.require(*identity.split(":", 1))
        target = fixture_session.prepare_session(
            inputs.contract,
            inputs.profile,
            output / slot,
            port=inputs.port,
            service_uuid=inputs.service_uuid,
            advertising_policy="persistent" if len(identities) == 2 else "one-shot",
        )
        if target.resource_identity != identity or lease.identity != identity:
            raise RuntimeError(f"dk_{slot} USB identity drift")
        targets[slot] = (target, lease)
    return targets


def start_peer(
    target: fixture_session.FixtureSession,
    lease: resource_lease.DeviceLease,
    deadline: float,
    guard: Callable[[], None],
    *,
    preflight: Callable[[DirectFixture], None] | None = None,
) -> Peer:
    guard()
    lease.require(*target.resource_identity.split(":", 1))
    if resource_lease.identity_for_port(target.port) != target.resource_identity:
        raise RuntimeError("fixture port changed before start")
    direct = DirectFixture(
        target.port, target.profile_path, lease=lease, fixture_session=target
    )

    def before_mutations() -> None:
        guard()
        if preflight is not None:
            preflight(direct)
            guard()

    direct.start(deadline=deadline, before_mutations=before_mutations)
    return Peer(target, lease, direct)


class ReadHandoffs:
    """One ordered ticket. Only an independently completed A read allows B to commit."""

    def __init__(
        self,
        peers: dict[str, Peer],
        output: Path,
        deadline: float,
        guard: Callable[[], None],
        revoke: Callable[[], None] | None,
    ) -> None:
        self.peers = peers
        self.output = output
        self.deadline = deadline
        self.guard = guard
        self.revoke = revoke
        self.ticket: ArmedHold | None = None
        self.expected = ["hold-arm", "hold-verify"]
        if revoke is None:
            self.expected.append("hold-release")

    def __call__(self, action: str) -> None:
        if not self.expected or self.expected[0] != action:
            raise RuntimeError(f"unexpected probe handoff {action}")
        self.guard()
        for peer in self.peers.values():
            peer.check()
        deadline = min(self.deadline, time.monotonic() + 4)
        slot = "a" if self.revoke else "b"
        fixture = self.peers[slot].fixture
        # peer_present requires an idle fault controller. Once armed, use the
        # bound ticket for this peer and independently poll the other DK.
        for name, peer in self.peers.items():
            if (name != slot or action == "hold-arm") and not peer.fixture.peer_present(
                deadline=deadline
            ):
                raise RuntimeError(f"dk_{name} is not connected")
        if action == "hold-arm":
            self.ticket = fixture.arm_read_hold("read-only", deadline=deadline)
        if self.ticket is None:
            raise RuntimeError("missing read hold")
        if action == "hold-verify":
            fixture.require_hold_held(self.ticket, deadline=deadline)
        phase = fixture.hold_phase(self.ticket, deadline=deadline)
        if phase is not (Phase.ARMED if action == "hold-arm" else Phase.HELD):
            raise RuntimeError(f"unexpected ticket phase {phase.name} at {action}")
        entry = {
            "action": action,
            "slot": slot,
            "phase": phase.name,
            "ticket": repr(self.ticket.ticket),
            "monotonic": time.monotonic(),
        }
        if action == "hold-release":
            status = fixture.release_hold(
                self.ticket, Decision.COMMIT, deadline=deadline
            )
            entry["resolved"] = status.phase.name
            if status.phase is not Phase.RETIRED:
                raise RuntimeError("read ticket did not retire")
        publish_new_json(self.output / f"{action}.json", entry)
        self.expected.pop(0)
        if action == "hold-verify" and self.revoke is not None:
            self.revoke()
