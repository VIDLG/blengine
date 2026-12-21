"""Direct, separately leased DKs shared by mobile probes."""

from __future__ import annotations

import hashlib
import math
import os
import time
from collections.abc import Callable, Mapping
from contextlib import ExitStack
from dataclasses import asdict, dataclass, field
from pathlib import Path

from nrfix import profile, resource_lease
from nrfix.btp import fault
from nrfix.btp.fault import ArmedHold, Decision, Phase
from nrfix.fixture import session as fixture_session
from nrfix.fixture.direct import DirectFixture

from tests.peripherals.nrf52840 import desktop_session
from tools.io.capture import publish_new_json
from tools.io.evidence_io import require, strict_json
from tools.rf import evidence, peer_hold, targets
from tools.rf.check_profiles import NRF_MULTIFUNCTION_PATH, PROJECT_ROOT
from tools.rf.fixture import preflight_fixture
from tools.rf.receipt import require_same_json

_READ = "read-only"
_HANDOFFS = ("hold-arm", "hold-verify", "hold-release")


@dataclass
class Peer:
    target: fixture_session.FixtureSession
    lease: resource_lease.DeviceLease
    fixture: DirectFixture
    role_handles: Mapping[str, int] = field(default_factory=dict)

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
    stack: ExitStack,
    output: Path,
    identities: dict[str, str],
    *,
    persistent: bool = False,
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
            advertising_policy="persistent"
            if persistent or len(identities) == 2
            else "one-shot",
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

    handles = direct.start(deadline=deadline, before_mutations=before_mutations)
    return Peer(target, lease, direct, handles)


class ReadHandoffs:
    """One ordered ticket. Only an independently completed A read allows B to commit."""

    def __init__(
        self,
        peers: dict[str, Peer],
        output: Path,
        deadline: float,
        guard: Callable[[], None],
        revoke: Callable[[], None] | None,
        *,
        check_a: Callable[[], None] | None = None,
    ) -> None:
        if check_a is not None and (peers.keys() != {"b"} or revoke is not None):
            raise ValueError("native A requires a single reference DK B")
        self._check_a = check_a
        self._blocked = False
        self._binding: dict | None = None
        self.peers = peers
        self.output = output
        self.deadline = deadline
        self.guard = guard
        self.revoke = revoke
        self.ticket: ArmedHold | None = None
        self.expected = list(_HANDOFFS if revoke is None else _HANDOFFS[:2])

    def __call__(self, action: str) -> None:
        if self._blocked:
            raise RuntimeError("reference handoff already attempted")
        # A failed guard, lost wire reply or failed publication consumes the attempt.
        self._blocked = self._check_a is not None
        if not self.expected or self.expected[0] != action:
            raise RuntimeError(f"unexpected probe handoff {action}")
        if self._check_a is not None:
            self._reference_handoff(action, self._check_a)
            self.expected.pop(0)
            self._blocked = False
            return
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

    def _reference_handoff(self, action: str, check_a: Callable[[], None]) -> None:
        peer = self.peers["b"]
        plan, fixture = peer.target, peer.fixture
        self.guard()
        peer.check()
        if plan.root.resolve() != (self.output / "b").resolve():
            raise RuntimeError("reference DK B belongs to another probe")
        _require_handoff_files(self.output, _HANDOFFS[: _HANDOFFS.index(action)])
        check_a()
        self.guard()
        deadline = min(self.deadline, time.monotonic() + 4)
        boot = fixture.require_attested_boot(plan, peer.lease)
        handle = peer.role_handles.get(_READ)
        if type(handle) is not int or not 0 < handle <= 0xFFFF:
            raise RuntimeError("missing provisioned DK B read handle")
        if action == "hold-arm":
            _require_reference_plan(plan)
        with fixture.command_budget(deadline, before_request=self.guard):
            # GET_LIMITS also works while the ticket owns the fault controller.
            link = fixture.fault_limits(deadline=deadline)
            if not link.peer_present or link.boot_nonce != boot:
                raise RuntimeError("reference DK B lost its attested link")
            if action == "hold-arm":
                # Let the fixture read the actual server value before ARM.
                self.ticket = fixture.arm_read_hold(_READ, deadline=deadline)
            armed = self.ticket
            if armed is None:
                raise RuntimeError("missing reference read hold")
            binding = _read_binding(
                plan,
                armed,
                handle=handle,
                boot=boot.hex(),
                lease_identity=peer.lease.identity,
                receipt=fixture_session.read_regular_bytes(plan.receipt_path),
            )
            if (
                armed.peer != link.peer
                or armed.ticket.connection_epoch != link.connection_epoch
                or armed.ticket.bearer_epoch != link.bearer_epoch
                or armed.ticket.database_epoch != link.database_epoch
            ):
                raise RuntimeError("reference read ticket changed peer or epoch")
            if action == "hold-arm":
                self._binding = binding
            else:
                require_same_json(binding, self._binding, "reference read ARM")
            if action == "hold-verify":
                fixture.require_hold_held(armed, deadline=deadline)
            status = fixture.hold_status(armed, deadline=deadline)
            entry = _pending_read(action, armed, status, time.monotonic())
            if action == "hold-arm":
                entry.update(binding)
            if action == "hold-release":
                self.guard()
                peer.check()
                final = fixture.release_hold(armed, Decision.COMMIT, deadline=deadline)
                entry.update(_completed_read(armed, final))
        peer.check()
        self.guard()
        publish_new_json(self.output / f"{action}.json", entry)


def _require_handoff_files(root: Path, actions: tuple[str, ...]) -> None:
    expected = {f"{action}.json" for action in actions}
    require(
        {p.name for p in root.iterdir() if p.name.startswith("hold-")} == expected
        and not any(p.name.startswith("hold-") for p in (root / "b").iterdir()),
        "missing or unexpected reference read evidence",
    )


def _require_reference_plan(plan: fixture_session.FixtureSession) -> None:
    fixture_session.require_multifunction(plan)
    contract = PROJECT_ROOT / desktop_session.CONTRACT_TEMPLATE.format(slot="b")
    require(
        plan.advertising_policy == "one-shot"
        and plan.service_uuid == plan.contract.service_uuid
        and plan.contract_sha256 == hashlib.sha256(contract.read_bytes()).hexdigest()
        and plan.profile_sha256
        == hashlib.sha256(NRF_MULTIFUNCTION_PATH.read_bytes()).hexdigest()
        and plan.profile_plan == profile.multifunction_profile("b"),
        "reference session differs from the reviewed DK B inputs",
    )
    # The dual-link App uses one read selector and expected value for both links.
    targets.probe_target(profile.multifunction_profile("a"), plan.profile_plan)


def _read_binding(
    plan: fixture_session.FixtureSession,
    armed: ArmedHold,
    *,
    handle: int,
    boot: str,
    lease_identity: str,
    receipt: bytes,
) -> dict:
    uuid, before = targets.read_only_target(plan, _READ)
    if (
        type(armed) is not ArmedHold
        or type(armed.ticket) is not fault.Ticket
        or armed.operation is not fault.Operation.READ
        or armed.ticket.operation is not armed.operation
        or type(handle) is not int
        or type(armed.handle) is not int
        or armed.ticket.handle != handle
        or armed.handle != handle
        or armed.before != before
        or armed.requested != b""
        or armed.ticket.owner_nonce != fault.owner_nonce(plan.session_id)
        or armed.ticket.boot_nonce.hex() != boot
        or lease_identity != plan.resource_identity
    ):
        raise RuntimeError("reference ARM differs from the attested DK B read target")
    return {
        "start": {
            "receipt_sha256": hashlib.sha256(receipt).hexdigest(),
            "lease_identity": lease_identity,
            "boot_nonce": boot,
            "read_handle": handle,
        },
        "arm": peer_hold.arm_document(plan, _READ, uuid, armed),
    }


def _pending_read(
    action: str, armed: ArmedHold, status: fault.Status, observed_at: float
) -> dict:
    captured = action != "hold-arm"
    phase = Phase.HELD if captured else Phase.ARMED
    if (
        status.ticket != armed.ticket
        or status.peer != armed.peer
        or status.phase is not phase
        or status.winner is not fault.Winner.NONE
        or status.outcome is not fault.Outcome.PENDING
        or status.infrastructure_error is not fault.InfrastructureError.NONE
        or status.flags != (fault.StatusFlags.REQUEST_CAPTURED if captured else 0)
        or status.normal_att_result != 0
        or status.callback_result != 0
        or status.before != armed.before
        or status.after != armed.before
        or status.observed != armed.requested
        or status.refs.conn_refs != 1
        or status.refs.bearer_pins != 1
        or status.refs.response_buffers != 1
        or status.refs.tx_pending != 0
        or (status.remaining.hold_ms if captured else status.remaining.arm_ms) <= 0
    ):
        raise RuntimeError(f"reference read is not {phase.name} at {action}")
    return {
        "action": action,
        "slot": "b",
        "phase": phase.name,
        "ticket": repr(armed.ticket),
        "monotonic": observed_at,
        "status": fault.status_document(status),
    }


def _completed_read(armed: ArmedHold, status: fault.Status) -> dict:
    peer_hold.require_terminal(armed, status, Decision.COMMIT)
    response = (
        fault.StatusFlags.CALLBACK_INVOKED
        | fault.StatusFlags.RESPONSE_QUEUED
        | fault.StatusFlags.TX_COMPLETED
    )
    if status.flags & response != response or status.callback_result != len(
        armed.before
    ):
        raise RuntimeError("incomplete reference read response")
    return {
        "resolved": status.phase.name,
        "decision": Decision.COMMIT.name,
        "firmware": fault.status_document(status),
    }


def _verify_reference_read(
    root: Path, plan: fixture_session.FixtureSession, receipt: bytes, boot: str
) -> None:
    previous = -1.0
    armed = None
    for action in _HANDOFFS:
        entry = strict_json(fixture_session.read_regular_bytes(root / f"{action}.json"))
        at = entry["monotonic"]
        require(
            type(at) is float and math.isfinite(at) and at >= 0 and at > previous,
            "unordered reference read handoffs",
        )
        previous = at
        status = fault.status_from_document(entry["status"])
        if armed is None:
            arm = entry["arm"]
            armed = ArmedHold(
                ticket=fault.ticket_from_document(arm["ticket"]),
                operation=fault.Operation.READ,
                handle=arm["target_handle"],
                before=bytes.fromhex(arm["before_hex"]),
                requested=bytes.fromhex(arm["requested_hex"]),
                peer=bytes.fromhex(arm["peer"]),
            )
            expected = _read_binding(
                plan,
                armed,
                handle=entry["start"]["read_handle"],
                boot=boot,
                lease_identity=plan.resource_identity,
                receipt=receipt,
            )
        else:
            expected = {}
        expected.update(_pending_read(action, armed, status, at))
        if action == "hold-release":
            final = fault.status_from_document(entry["firmware"])
            expected.update(_completed_read(armed, final))
        require_same_json(entry, expected, action)


def verify_reference_peer(
    root: Path, *, identity: str, session_id: str, overlap: bool
) -> fixture_session.FixtureSession:
    """Replay the closed Zephyr side and return the verified profile for App replay."""
    plan = fixture_session.load_session(root / "b" / fixture_session.REQUEST_NAME)
    require(
        plan.session_id == session_id
        and plan.resource_identity == identity
        and identity.startswith("jlink:")
        and type(overlap) is bool,
        "foreign reference DK B session",
    )
    _require_reference_plan(plan)
    receipt = fixture_session.read_regular_bytes(plan.receipt_path)
    start = strict_json(receipt)
    owner = (start.get("fixture_pid"), start.get("fixture_pgid"))
    require(
        start.get("schema_version") == fixture_session.RECEIPT_SCHEMA_VERSION
        and all(type(pid) is int and pid > 0 for pid in owner),
        "invalid reference fixture process or startup schema",
    )
    # A replay may be in another process or a moved directory. The original live
    # check in Peer.check() owns freshness and the current-process requirement.
    fixture_session.verify_receipt_contents(plan, start, fixture_identity=owner)
    close = strict_json(fixture_session.read_regular_bytes(root / "b-close.json"))
    evidence._close_receipt(close, run_id=session_id, resource_identity=identity)
    require(
        close["boot_nonce"] != "00" * 16
        and max(close["supported_settings"], close["current_settings"]) < 1 << 32,
        "invalid reference boot or controller settings",
    )
    _require_handoff_files(root, _HANDOFFS if overlap else ())
    if overlap:
        try:
            _verify_reference_read(root, plan, receipt, close["boot_nonce"])
        except (KeyError, TypeError) as error:
            raise ValueError("malformed reference read evidence") from error
    return plan
