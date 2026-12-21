"""One leased, explicitly selected peer for the Apple firmware comparison."""

from __future__ import annotations

import hashlib
import time
import uuid
from builtins import BaseExceptionGroup
from contextlib import ExitStack, contextmanager
from pathlib import Path
from types import ModuleType

from nrfix import resource_lease
from nrfix.btp import fault
from nrfix.profile import ProfileSnapshot

from tests.peripherals.nrf52840 import multi_fixture
from tools.io.capture import publish_new_json
from tools.io.evidence_io import read_small, require
from tools.rf.peer_hold import require_terminal
from tools.rf.probe_fixture import prepare_peers, start_peer


def _poll(read, done, deadline):
    while time.monotonic() < deadline:
        value = read()
        if done(value) and time.monotonic() < deadline:
            return value
        time.sleep(0.02)
    raise TimeoutError("fixture state did not settle")


class CandidatePeer:
    def __init__(self, api, host, profile, session_id, *, evidence: Path | None = None):
        self.evidence = evidence
        self.api = api
        self.host = host
        self.profile = profile
        self.session_id = session_id
        self._owner: bytes | None = None
        self.link = None

    def start(self, *, expected_boot=None, expected_generation=None):
        capabilities = self.host.capabilities
        self.boot = capabilities.boot
        if expected_boot is not None:
            require(
                self.boot.hex() == expected_boot
                and self.host.state().generation == expected_generation,
                "candidate boot or generation changed before OPEN",
            )
        entropy = uuid.UUID(self.session_id).bytes
        # Schema 8 includes the old host without this negotiated capability.
        ordered = getattr(capabilities, "generation_owner", False)
        require(type(ordered) is bool, "invalid owner capability")
        if "open_fresh" in dir(self.host):
            open_fresh = self.host.open_fresh
            require(callable(open_fresh), "invalid candidate open_fresh")
            owner = open_fresh(entropy, persistent=True)
            require(
                type(owner) is bytes and len(owner) == 16 and any(owner),
                "invalid candidate OPEN owner",
            )
        else:
            require(not ordered, "candidate GAP requires open_fresh")
            self.host.open(entropy, persistent=True)
            owner = entropy
        if ordered:
            opening = int.from_bytes(owner[:4], "little")
            require(
                0 < opening < 0xFFFFFFFF
                and owner[4:] == entropy[4:]
                and any(owner[4:])
                and (expected_generation is None or opening == expected_generation),
                "invalid candidate OPEN owner",
            )
        else:
            require(owner == entropy, "invalid legacy OPEN owner")
        self._owner = owner

    def advertising(self, *, opening=False):
        state = _poll(
            self.host.state,
            lambda s: s.mode == self.api.Mode.ADVERTISING,
            time.monotonic() + 5,
        )
        # A persistent owner keeps the OPEN prefix across later connections.
        if opening and getattr(self.host.capabilities, "generation_owner", False):
            require(
                self._owner is not None
                and state.boot == self.boot
                and int.from_bytes(self._owner[:4], "little") == state.generation,
                "candidate OPEN owner differs from first advertisement",
            )
        return state

    def connected(self):
        state = self.host.state()
        require(state.mode == self.api.Mode.CONNECTED, "expected a connected candidate")
        link = (state.boot, state.generation, state.peer, state.handles)
        if self.link is None:
            self.link = link
        require(self.link == link, "candidate link changed")
        return state

    def arm(self, operation, role, before, requested, deadline):
        state = self.connected()
        key = role.replace("-", "_") + (
            "_ccc" if operation == fault.Operation.CCC_WRITE else ""
        )
        return self.host.arm(
            operation,
            getattr(state.handles, key),
            before,
            requested,
            peer=state.peer,
            arm_ms=8000,
            hold_ms=15000,
            target=state,
        )

    def held(self, ticket, deadline):
        _poll(
            lambda: self.host.status(ticket),
            lambda s: s.phase == self.api.Phase.HELD,
            deadline,
        )

    def finish(self, ticket, reject, deadline):
        if reject:
            self.host.resolve(ticket)
        else:
            self.host.release_read(ticket)
        status = _poll(
            lambda: self.host.status(ticket),
            lambda s: s.rejected or s.read_completed,
            deadline,
        )
        if reject:
            require(
                status.rejected and status.rejection is not None,
                "missing candidate rejection",
            )
            return status.rejection.status_sha256
        require(status.read_completed, "missing candidate read completion")
        return hashlib.sha256(ticket.encode()).hexdigest()

    def publish(self, role, deadline, *, value=None, submitted=None, store_only=False):
        state = self.connected()
        require(role in ("updates", "indications"), "unknown publication role")
        require(time.monotonic() < deadline, "publication deadline elapsed")
        value = self.profile.notification_value if value is None else value
        handle = getattr(state.handles, role)
        self.host.publish(handle, value, target=state)
        if submitted is not None:
            submitted()
        status = _poll(
            self.host.publication_status, lambda s: s.stage not in (0, 3), deadline
        )
        if status.stage in (5, 6):
            # Quarantine can also prevent the normal advertising close proof.
            # Preserve the original terminal before cleanup, without another request.
            if self.evidence is not None:
                publish_new_json(
                    self.evidence / "failed-publication.json",
                    {
                        "session_id": self.session_id,
                        "generation": state.generation,
                        "database_before": state.database_epoch,
                        "handle": handle,
                        "role": role,
                        "value": value.hex(),
                        "status": list(status),
                    },
                )
            raise RuntimeError(
                f"candidate {role} publication stopped at stage {status.stage}"
            )
        expected = (1, 2) if role == "updates" else (2, 4)
        if store_only:
            expected = (0, 1)
        require(
            status.successful
            and status[:2] == expected
            and status.database_epoch == state.database_epoch + 1,
            "missing bound publication completion",
        )
        return list(status)

    def begin_observation(self):
        current = self.host.observation_snapshot()
        require(not current.enabled, "observation already active")
        if current.owner_generation:
            self.host.configure_observation(False, target=self.connected())
        before = self.host.configure_observation(True, target=self.connected())
        require(
            self._owner is not None
            and before.enabled
            and before.owner == self._owner.hex(),
            "foreign candidate observation",
        )
        return before

    def notification_proof(self, sequence, value, database):
        record, completed = self.host.notification_trace(sequence)
        boot, generation, peer, handles = self.link
        flags = type(record.flags)
        require(
            record.boot == boot
            and self._owner is not None
            and record.owner == self._owner
            and record.connection_epoch == record.bearer_epoch == generation
            and record.database_epoch == database
            and record.peer == record.selected_peer == peer
            and record.handle == handles.updates
            and record.sequence == sequence
            and record.value == value
            and record.flags
            == (
                flags.UPDATED
                | flags.API_CALLED
                | flags.API_RETURNED
                | flags.BOUND
                | flags.PDU_SEEN
            )
            and record.api_errno == 0
            and record.ccc == record.aggregate_ccc == record.per_peer_ccc == 1
            and record.subscriber_count == 1
            and record.pdu_opcode == 0x1B
            and record.pdu_sequence
            and record.times.pdu is not None
            and completed is not None
            and completed >= record.times.pdu,
            "incomplete or foreign notification record",
        )
        return [sequence, record.pdu_sequence, record.times.pdu, completed]

    def finish_observation(self, before, count):
        after = self.host.configure_observation(False, target=self.connected())
        require(
            before.enabled
            and not after.enabled
            and self._owner is not None
            and after.owner == before.owner == self._owner.hex()
            and after.owner_generation == before.owner_generation
            and after.newest_sequence == before.newest_sequence + count,
            "observation history changed",
        )
        for name in ("records", "updates", "calls", "api_ok", "bindings", "pdus"):
            require(
                after.counters[name] - before.counters[name] == count,
                f"wrong {name} count",
            )
        for name in ("unmatched", "omitted", "api_errors", "trace_losses"):
            require(after.counters[name] == before.counters[name], f"unexpected {name}")

    def resumed(self):
        self.advertising()
        report = self.host.advertising_state()
        require(
            report.advertising
            and report.armed
            and report.restarts == 1
            and not report.restart_failures,
            "expected one candidate resume",
        )
        return {"before": 0, "after": report.restarts}

    def close(self, root):
        self.advertising()
        report = self.host.advertising_state()
        self.host.close()
        final = _poll(self.host.state, lambda s: self.host.closed, time.monotonic() + 4)
        after = self.host.advertising_state()
        require(
            final.mode == self.api.Mode.IDLE
            and not self.host.lease_expired
            and not after.armed
            and not after.advertising
            and not after.restart_failures
            and report.restarts == after.restarts,
            "unverified candidate shutdown",
        )
        publish_new_json(
            root / "close.json",
            {
                "generation": final.generation,
                "restarts": after.restarts,
                "idle": True,
                "session_id": self.session_id,
            },
        )


class ZephyrPeer:
    def __init__(self, peer):
        self.peer = peer
        self.profile = peer.target.profile_plan
        self.session_id = peer.target.session_id
        self.fixture = peer.fixture
        self.boot = peer.fixture.require_attested_boot(peer.target, peer.lease)
        self.initial = self.fixture.last_advertising_state

    def arm(self, operation, role, before, requested, deadline):
        self.peer.check()
        hold = self.fixture.arm_hold(
            operation, role, requested, before=before, deadline=deadline
        )
        require(
            hold.before == before and hold.requested == requested, "unexpected v2 ARM"
        )
        return hold

    def held(self, hold, deadline):
        self.fixture.require_hold_held(hold, deadline=deadline)

    def finish(self, hold, reject, deadline):
        decision = fault.Decision.REJECT if reject else fault.Decision.COMMIT
        status = self.fixture.release_hold(hold, decision, deadline=deadline)
        require_terminal(hold, status, decision)
        if not reject:
            return hashlib.sha256(hold.ticket.encode()).hexdigest()
        return hashlib.sha256(
            bytes.fromhex(fault.status_document(status)["status_wire"])
        ).hexdigest()

    def publish(self, role, deadline):
        self.peer.check()
        applied = self.fixture.publish_notification(role, deadline=deadline)
        require(applied == self.profile.notification_value, "v2 payload mismatch")
        return applied.hex()

    def resumed(self):
        from .multi_fixture_peer_loss import confirm_resume

        require(
            self.initial is not None and self.initial.policy == "persistent",
            "missing persistent baseline",
        )
        after = confirm_resume(self.fixture, self.initial)
        return {"before": self.initial.restarts, "after": after.restarts}

    def close(self, root):
        self.peer.close(root / "close.json")


@contextmanager
def opened(
    root: Path,
    slot: str,
    profile_sha: str,
    image_sha: str,
    api: ModuleType | None,
    access: ModuleType,
    *,
    previous: tuple[str, str, int] | None = None,
):
    (board,) = multi_fixture.load_devices(names=(f"dk_{slot}",))
    multi_fixture.validate_device_mappings((board,))
    identity = resource_lease.canonical_identity("jlink", board.probe_serial)
    if previous is not None:
        require(
            api is not None and identity == previous[0],
            "candidate device changed before lease",
        )
    snapshot = ProfileSnapshot(read_small(board.profile))
    require(
        snapshot.source_sha256 == profile_sha, "configured profile differs from bundle"
    )
    with ExitStack() as stack:
        if api is None:
            target, lease = prepare_peers(
                stack, root, {slot: identity}, persistent=True
            )[slot]
            require(
                target.profile_sha256 == profile_sha and target.port == board.port,
                "reference target changed",
            )
            boot = access.reference_boot(target, lease)
            verify = lease.pin_port(board.port)

            def preflight(fixture):
                require(
                    fixture.require_attested_boot(target, lease) == boot,
                    "reference restarted",
                )

            peer = ZephyrPeer(
                start_peer(
                    target, lease, time.monotonic() + 20, verify, preflight=preflight
                )
            )
            image_sha = target.contract.image_sha256
        else:
            lease = stack.enter_context(
                resource_lease.port_lease(board.port, purpose="candidate Apple RF")
            )
            lease.require("jlink", board.probe_serial)
            verify = lease.pin_port(board.port)
            host = stack.enter_context(
                access.candidate_client(
                    board.port,
                    board.probe_serial,
                    lease,
                    bytes.fromhex(image_sha),
                    bytes.fromhex(profile_sha),
                )
            )
            peer = CandidatePeer(
                api, host, snapshot.plan, str(uuid.uuid4()), evidence=root
            )
            if previous is None:
                peer.start()
            else:
                peer.start(expected_boot=previous[1], expected_generation=previous[2])
        try:
            if api is not None:
                peer.advertising(opening=True)
            verify()
            # Correlate physical runs locally. Never include the serial or boot nonce in the summary.
            publish_new_json(
                root / "binding.json",
                {
                    "session_id": peer.session_id,
                    "boot": peer.boot.hex(),
                    "resource_identity": lease.identity,
                },
            )
            yield peer, image_sha
        except BaseException as primary:
            try:
                peer.close(root)
            except BaseException as cleanup:  # noqa: BLE001 - retain both failures
                raise BaseExceptionGroup(
                    "radio comparison and peer cleanup failed", [primary, cleanup]
                ) from None
            raise
        else:
            peer.close(root)
            verify()
