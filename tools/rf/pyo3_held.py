"""Verify a deferred operation before or after release across SDK, board and Central."""

import os
import re
import select
import time
from dataclasses import dataclass
from types import SimpleNamespace

from tools.io.evidence_io import require, strict_json
from tools.rf import candidate_apple
from tools.rf import native_apple as native
from tools.rf.candidate_compare import _checked, _initial_read
from tools.rf.candidate_replay import _hex, _match
from tools.rf.pyo3_worker import admission_fields

LEGACY_SCOPE = "nrfix-pyo3-held-read-v1"
READ_SCOPE = "nrfix-pyo3-held-read-v2"
SCOPE = "nrfix-pyo3-held-v3"
TARGETS = ("read", "write", "enable", "disable")
CCC_VALUES = {"updates": b"\x01\x00", "indications": b"\x02\x00"}
EXPIRY_SCENES = ("held-cancel", "held-timeout")
RESOLVE = "resolve-timeout"
BASELINE_RESOLVE_SCOPE = "nrfix-pyo3-resolve-timeout-v1"
RESOLVE_SCOPE = "nrfix-pyo3-resolve-timeout-v2"
RESOLVE_SCOPES = (BASELINE_RESOLVE_SCOPE, RESOLVE_SCOPE)
RESOLVE_HOLD_MS = 5000
SCENES = (*EXPIRY_SCENES, RESOLVE)
TEST = "held_read_expires_without_release"

_CENTRAL_STAGES = {
    "discovered": "held-central-discovered",
    "armed": "held-central-armed",
    "held": "held-central-held",
    "stopped": "held-central-stopped",
    "expired": "held-central-expired",
    "release-ready": "held-central-release-ready",
    "cancelled": "held-central-cancelled",
    "read-verified": "held-central-read-verified",
    "state-verified": "held-central-state-verified",
    "disposed": "held-central-disposed",
}

HOLD_MS = 2000
# Begin the wait after Apple disposal. Keep the original lock without polling UART.
QUIET_SECONDS = 122


@dataclass(frozen=True)
class Target:
    name: str
    operation: str
    role: str
    before: bytes
    requested: bytes
    resolving: bool = False

    @property
    def markers(self):
        if self.resolving:
            result = (
                ("cancelled",)
                if self.name == "read"
                else ("release-ready", "state-verified")
            )
            return ("discovered", "armed", "held", *result, "disposed")
        checked = "read-verified" if self.name == "read" else "state-verified"
        return ("discovered", "armed", "held", "expired", checked, "disposed")

    @property
    def apple_target(self):
        if self.resolving and self.name == "write":
            return "commit-write"
        return f"{self.name}-indication" if self.role == "indications" else self.name

    @property
    def test(self):
        if self.name == "read":
            return candidate_apple.TESTS["cancellation"][1] if self.resolving else TEST
        return candidate_apple.TESTS["gatt"][1]

    @property
    def handoffs(self):
        if self.name != "write":
            return {}
        files = {"expected-before": self.before}
        if self.resolving:
            files["requested-write"] = self.requested
        return files

    def fields(self):
        return {
            "operation": self.operation,
            "role": self.role,
            "before": self.before.hex(),
            "requested": self.requested.hex(),
        }

    def log(self, lines, runtime):
        if self.resolving:
            if self.name == "read":
                return [b"connected", b"discovered the hold target"]
            return [b"committed-write=verified", b"disconnected", b"disposed"]
        elapsed = elapsed_line(lines, runtime)
        if self.name == "read":
            return [b"connected", b"discovered the hold target", elapsed]
        return [
            f"held_target={self.apple_target}".encode(),
            elapsed,
            b"held_state=verified",
            b"disconnected",
            b"disposed",
        ]


def target(inputs, profile):
    name = inputs.get("target", "read")
    require(name in TARGETS, "unknown held target")
    resolving = inputs.get("scene") == RESOLVE
    if name == "read":
        return Target(
            name,
            "read",
            "read-only",
            bytes.fromhex(_initial_read(profile)),
            b"",
            resolving,
        )
    if name == "write":
        initial = bytes.fromhex(_initial_read(profile, "read-write"))
        require(initial != candidate_apple.REJECT_WRITE, "write would be a no-op")
        return Target(
            name,
            "write",
            "read-write",
            initial,
            candidate_apple.REJECT_WRITE,
            resolving,
        )
    require(not resolving, "unsupported RESOLVE target")
    role = inputs.get("ccc_role", "updates")
    disabled, enabled = b"\0\0", CCC_VALUES[role]
    before, requested = (disabled, enabled) if name == "enable" else (enabled, disabled)
    return Target(name, "ccc", role, before, requested)


def _stopped(row, scene, ticket, *, baseline=False):
    cancel = scene == "held-cancel"
    kind = "Cancelled" if cancel else "Timeout"
    limits = (0, 1500) if cancel else (HOLD_MS - 200, 5000)
    extra = {}
    if scene == RESOLVE:
        kind = "Unconfirmed"
        extra = {"operation": "RESOLVE", "cause": "Timeout"}
        if baseline:
            # The original wheel reused the HELD deadline while reading the ACK.
            limits = (RESOLVE_HOLD_MS - 500, RESOLVE_HOLD_MS + 3000)
        else:
            # Allow for Python scheduling and endpoint checks around the 2 s UART budget.
            elapsed = native._uint(row["release_elapsed_ms"], 1800, 3500)
            extra["release_elapsed_ms"] = elapsed
            limits = (elapsed, RESOLVE_HOLD_MS + elapsed)
    _match(
        row,
        {
            "event": "stopped",
            "ticket_sha256": ticket,
            "exception": kind + "Error",
            "kind": kind,
            "busy_close_refused": True,
            "elapsed_ms": native._uint(row["elapsed_ms"], *limits),
            **extra,
        },
    )
    return kind


def admission(peer, deadline, failure, *, child=None):
    from tools.rf.apple_watchdog import _remaining

    # Before launch only inspect an already available reply. Once Apple is
    # scanning, monitor the pipe even while the discovery marker is absent.
    while not peer.pending:
        delay = 0 if child is None else min(0.05, _remaining(deadline))
        if select.select([peer.child.stdout], [], [], delay)[0]:
            break
        if child is None:
            return
        require(child.poll() is None, "held Central exited before connection")

    failure["stage"] = "held-admission"
    # Leave Connected for arm_operation's normal, single-consumption handshake.
    row = peer._receive(deadline, peek=True)
    if row.get("event") == "admission-failed":
        failure.update(admission_fields(row.get("diagnostic"), row.get("status")))
        require(False, "held admission failed")
    native.expect_connected(row)
    failure["stage"] = "held-central"


def drive(peer, root, child, deadline, plan, failure):
    from tools.rf.apple_watchdog import _signal, _wait_marker

    session = peer.session_id
    markers = plan.markers

    def waiting_for(signal):
        require(child.poll() is None, "held Central already exited")
        pending = markers[markers.index(signal) :]
        require(
            not any(os.path.lexists(root / name) for name in pending),
            "premature held handoff",
        )

    def verified(marker):
        _wait_marker(root, marker, session, child, deadline)
        failure["stage"] = _CENTRAL_STAGES[marker]

    admission(peer, deadline, failure, child=child)
    verified("discovered")
    waiting_for("armed")
    ticket = peer.arm_operation(
        plan.operation, plan.role, plan.before, plan.requested, deadline
    )
    failure["stage"] = _CENTRAL_STAGES["armed"]
    waiting_for("armed")
    _signal(root, "armed", session)
    peer.held(ticket, deadline)
    failure["stage"] = _CENTRAL_STAGES["held"]
    waiting_for("held")
    _signal(root, "held", session)
    if plan.resolving:
        verified(markers[3])
        waiting_for(markers[4])
        require(
            peer.child.poll() is None and not peer.pending, "premature SDK completion"
        )
        peer._send(
            {"op": "release", "ticket_sha256": ticket["ticket_sha256"]}, deadline
        )
    stopped = peer._receive(deadline)
    kind = _stopped(stopped, peer.scene, ticket["ticket_sha256"])
    failure.update(stage=_CENTRAL_STAGES["stopped"], primary=kind)
    for marker in markers[4 if plan.resolving else 3 :]:
        verified(marker)
    ticket["before"] = ticket.pop("after")
    ticket["requested"] = plan.requested.hex()
    return {"ticket": ticket, "stopped": stopped}


def wait_for_idle(peer, deadline):
    session = peer.session_id
    _match(peer._receive(deadline), {"pending": session, "kind": "NotIdle"})
    # Expiry of the ticket does not establish that the board is idle.
    time.sleep(QUIET_SECONDS)
    end = time.monotonic() + 24
    peer._send({"inspect": session}, end)
    return peer._receive(end)


def elapsed_line(lines, runtime):
    lines = [line for line in lines if line.startswith(b"held_elapsed_ms=")]
    require(len(lines) == 1, "missing or duplicate Apple hold duration")
    match = re.fullmatch(rb"held_elapsed_ms=([1-9][0-9]{3})", lines[0])
    require(
        match and HOLD_MS - 200 <= int(match[1]) <= 5000,
        "unexpected Apple hold duration",
    )
    duration = re.fullmatch(rb"([0-9]+)\.([0-9]{2})", runtime)
    require(duration, "invalid Apple test duration")
    # libtest rounds the duration of the entire test to hundredths of a second.
    total_ms = int(duration[1]) * 1000 + int(duration[2]) * 10
    require(int(match[1]) <= total_ms + 10, "Apple hold exceeds test duration")
    return lines[0]


MATRIX_SCOPE = "nrfix-pyo3-held-matrix-v1"


def verify_matrix(args, verify_report):
    """Replay pinned v3 runs in acquisition order with shared SWD boundaries."""
    index = strict_json(_checked(args.index, _hex(args.pin, "matrix")))
    require(
        index.keys() == {"scope", "first_generation", "worker_sha256", "runs", "swd"}
        and index["scope"] == MATRIX_SCOPE,
        "wrong matrix inventory",
    )
    missing = {
        (scene, target_name, role)
        for scene in EXPIRY_SCENES
        for target_name in TARGETS
        for role in (CCC_VALUES if target_name in ("enable", "disable") else (None,))
    }
    size = len(missing)
    first = native._uint(index["first_generation"], 1, 0xFFFFFFFF - 2 * size)
    worker = _hex(index["worker_sha256"], "SWD worker")
    runs, swd = index["runs"], index["swd"]
    require(
        type(runs) is list
        and len(runs) == size
        and type(swd) is list
        and len(swd) == size + 1,
        "incomplete hold matrix",
    )
    boundaries = [
        (args.directory / f"swd-{first + i * 2}.json", _hex(pin, "SWD receipt"))
        for i, pin in enumerate(swd)
    ]
    sessions, history, previous = set(), [], None
    for i, entry in enumerate(runs):
        require(type(entry) is list and len(entry) == 2, "invalid matrix entry")
        name, pin = entry
        require(
            type(name) is str and re.fullmatch(r"[a-z0-9][a-z0-9_-]{0,79}", name),
            "invalid run directory",
        )
        root = args.directory / name
        require(not root.is_symlink(), "linked run directory")
        report = strict_json(_checked(root / "passed.json", _hex(pin, "scene pass")))
        require(report["scope"] == SCOPE, "matrix requires v3 receipts")
        read = report["target"] == "read"
        result, receipt = verify_report(
            SimpleNamespace(
                directory=root,
                source=args.source,
                image=args.image,
                wheel=args.wheel,
                central=args.read_central if read else args.gatt_central,
                binding=args.binding,
                swd=(*boundaries[i], *boundaries[i + 1], worker),
            ),
            report,
        )
        require(
            result["binding_scope"] == "operation+idle-boundaries"
            and result["binding_verified"] is True,
            "missing matrix binding",
        )
        case = (result["scene"], result["target"], result.get("ccc_role"))
        require(case in missing, "duplicate or unexpected matrix case")
        missing.remove(case)
        require(report["session_id"] not in sessions, "reused matrix session")
        sessions.add(report["session_id"])
        history.append(receipt["expiry"])
        require(
            receipt["before"]["generation"] == first + 2 * i, "out-of-order generation"
        )
        if previous is not None:
            _match(receipt["before"], previous)
        previous = receipt["after"]
    native._distinct(history)
    return {
        "scope": MATRIX_SCOPE,
        "sha256": args.pin,
        "runs": size,
        "boundaries": len(boundaries),
        "generation": first,
        "closed": previous["generation"],
        "snapshot_sha256": previous["snapshot_sha256"],
        "binding_scope": "operation+idle-boundaries",
        "binding_verified": True,
    }


def committed_proof(row, before, ticket, plan, *, hold_ms):
    require(
        type(row) is dict and plan.name in ("read", "write"),
        "missing or invalid resolution",
    )
    read = plan.name == "read"
    return {
        "scope": "nrfix-resolve-observation-v1",
        "manifest_sha256": before["manifest_sha256"],
        "opening_snapshot_sha256": before["snapshot_sha256"],
        "binding_sha256": _hex(row["binding_sha256"], "operation binding"),
        "generation": before["generation"],
        "database_epoch": before["generation"],
        "sequence": 1,
        "ticket_sha256": ticket,
        "status_sha256": _hex(row["status_sha256"], "terminal"),
        "arm_ms": 5000,
        "hold_ms": hold_ms,
        **plan.fields(),
        "after": (plan.before if read else plan.requested).hex(),
        "decision": "commit",
        "winner": "commit",
        "outcome": "read-completed" if read else "committed",
        "captured": True,
        "callback": "returned",
        "att_code": 0,
        "response": "tx-completed",
        "infrastructure": "none",
        "retired": True,
        "rearmable": True,
        "references_zero": True,
        "restarts": 1,
    }


def _expiry(row, before, ticket, plan, scope):
    require(type(row) is dict, "missing or invalid hold expiry receipt")
    return {
        "scope": "nrfix-held-expiry-v2"
        if scope == SCOPE
        else "nrfix-held-read-expiry-v1",
        "manifest_sha256": before["manifest_sha256"],
        "opening_snapshot_sha256": before["snapshot_sha256"],
        "binding_sha256": _hex(row.get("binding_sha256"), "expiry binding"),
        "generation": before["generation"],
        "database_epoch": before["generation"],
        "sequence": 1,
        "ticket_sha256": ticket,
        "status_sha256": _hex(row.get("status_sha256"), "expiry status"),
        "arm_ms": 5000,
        "hold_ms": HOLD_MS,
        "role": plan.role,
        "operation": plan.operation,
        **(
            {"before": plan.before.hex(), "requested": plan.requested.hex()}
            if scope == SCOPE
            else {}
        ),
        "winner": "hold-expiry",
        "outcome": "hold-expired",
        "captured": True,
        "callback": "not-invoked",
        "att_code": 14,
        "response": "tx-completed",
        "infrastructure": "none",
        "after": plan.before.hex(),
        "retired": True,
        "rearmable": True,
        "references_zero": True,
        "restarts": 1,
    }


def validate(receipt, report, profile, reference):
    require(
        reference is None,
        "legacy held read has no successful connection receipt to bind",
    )
    plan = target(report, profile)
    scope = report["scope"]
    before = receipt["before"]
    snapshot = _hex(receipt["after"]["snapshot_sha256"], "final snapshot")
    require(snapshot != before["snapshot_sha256"], "unchanged snapshot")
    after = before | {
        "generation": before["generation"] + 2,
        "disconnects": before["disconnects"] + 1,
        "snapshot_sha256": snapshot,
    }
    ticket = _hex(receipt["ticket"]["ticket_sha256"], "held ticket")
    _stopped(
        receipt["stopped"],
        report["scene"],
        ticket,
        baseline=scope == BASELINE_RESOLVE_SCOPE,
    )
    extra = {}
    if scope in RESOLVE_SCOPES:
        require(plan.resolving, "missing resolution scene")
        extra["resolution"] = committed_proof(
            receipt.get("resolution"), before, ticket, plan, hold_ms=RESOLVE_HOLD_MS
        )
        extra["consumed"] = True
    elif scope in (SCOPE, READ_SCOPE):
        extra["expiry"] = _expiry(receipt.get("expiry"), before, ticket, plan, scope)
    else:
        _match(scope, LEGACY_SCOPE)
    fields = (
        plan.fields()
        if scope in (SCOPE, *RESOLVE_SCOPES)
        else {
            "operation": "read",
            "role": "read-only",
            "expected_read": plan.before.hex(),
        }
    )
    _match(
        receipt,
        {
            "session_id": report["session_id"],
            "before": before,
            "ticket": {
                "sequence": 1,
                **fields,
                "ticket_sha256": ticket,
            },
            "stopped": receipt["stopped"],
            **extra,
            "pending": "NotIdle",
            "after": after,
            "reacquired": after,
        },
    )
    if scope != LEGACY_SCOPE:
        native._distinct([receipt["resolution" if plan.resolving else "expiry"]])
    return {
        "scope": report["scope"],
        "scene": report["scene"],
        **({"target": plan.name} if scope in (SCOPE, *RESOLVE_SCOPES) else {}),
        **(
            {"release_elapsed_ms": receipt["stopped"]["release_elapsed_ms"]}
            if scope == RESOLVE_SCOPE
            else {}
        ),
        **({"outcome": receipt["resolution"]["outcome"]} if plan.resolving else {}),
        **({"ccc_role": plan.role} if plan.operation == "ccc" else {}),
        "generation": before["generation"],
        "closed": after["generation"],
        "snapshot_sha256": snapshot,
        "exception": receipt["stopped"]["exception"],
        "elapsed_ms": receipt["stopped"]["elapsed_ms"],
        "binding_verified": False,
    }
