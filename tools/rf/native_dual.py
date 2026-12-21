"""Dual-link App probes with a native DK A and a Zephyr or native DK B."""

from __future__ import annotations

import math
import time

from nrfix import resource_lease
from nrfix.profile import ProfilePlan

from tools.io.evidence_io import (
    EvidenceError,
    check_deadline,
    read_small,
    require,
    strict_json,
)
from tools.rf import native_apple as native
from tools.rf import probe, probe_fixture
from tools.rf.candidate_replay import _hex, _match
from tools.rf.inproc_driver import ANDROID_SURFACE_SPECS, IOS_SURFACE_SPECS
from tools.scenes import receipts

SCOPE = "nrfix-native-dual-probe-v1"
MATRIX = "nrfix-native-dual-matrix-v1"
LEGACY_RUST_SCOPE = "nrfix-native-dual-probe-v2"
LEGACY_RUST_MATRIX = "nrfix-native-dual-matrix-v2"
RUST_SCOPE = "nrfix-native-dual-probe-v3"
RUST_MATRIX = "nrfix-native-dual-matrix-v3"
RUST_MATRICES = {LEGACY_RUST_MATRIX: LEGACY_RUST_SCOPE, RUST_MATRIX: RUST_SCOPE}
_READ = "read-only"


def prepare(stack, args, board):
    from tests.peripherals.nrf52840 import multi_fixture

    a, b = multi_fixture.load_devices(names=("dk_a", "dk_b"))
    multi_fixture.validate_device_mappings((a, b))
    require(
        a == board
        and b.name == "dk_b"
        and a.port != b.port
        and args.dk_b_identity != args.dk_a_identity
        and resource_lease.canonical_identity("jlink", b.probe_serial)
        == args.dk_b_identity,
        "unauthorized or duplicate reference board",
    )
    target, lease = probe_fixture.prepare_peers(
        stack, args.output, {"b": args.dk_b_identity}
    )["b"]
    require(target.port == b.port, "reference port changed")
    probe_fixture._require_reference_plan(target)
    return target, lease


class DualPlan:
    # A serves one unmodified connection. All fault operations belong to B.
    cycles = None
    peer_free = reconnect = False
    operation = None

    def __init__(self, inputs, profile: ProfilePlan, profile_b: ProfilePlan):
        self.scope = inputs["scope"]
        require(
            self.scope in (SCOPE, *RUST_MATRICES.values()), "unknown dual probe scope"
        )
        self.name = inputs["scene"]
        require(self.name in probe.NATIVE_DUAL.values(), "unknown dual probe")
        self.host = probe.HOSTS[inputs["surface"]]
        self.profiles = {"a": profile, "b": profile_b}
        self.document = self.host.build_plan(self.name, inputs["run_id"], self.profiles)
        self.read_value = profile_b.characteristic_for_role(_READ).initial_value
        self.actions = [
            s["action"] for s in self.document["steps"] if s["op"] == "handoff"
        ]
        self.overlap = self.name == "overlap"
        _match(
            self.actions,
            ["hold-arm", "hold-verify", "hold-release"] if self.overlap else [],
        )
        require(inputs["platform"] in ("ios", "android"), "unknown mobile platform")
        specs = (
            IOS_SURFACE_SPECS if inputs["platform"] == "ios" else ANDROID_SURFACE_SPECS
        )
        self.executor = specs[inputs["surface"]][2]

    def bind_closes(self, a, b):
        """Freeze both openings and the phone session before either CLI starts."""
        require(self.scope == RUST_SCOPE, "only v3 can start a native pair")
        _rust_inputs(self, a, "a")
        _rust_inputs(self, b, "b")
        require(
            a.get("session_id")
            and a["session_id"] == b.get("session_id")
            and a["session_id"] != a["run_id"],
            "foreign dual phone session",
        )
        self._context = {
            "scope": self.scope,
            "run_id": self.document["run_id"],
            "session_id": a["session_id"],
        }
        self._openings = {
            "a": a["opening_snapshot_sha256"],
            "b": b["opening_snapshot_sha256"],
        }

    def close_context(self, inputs, slot):
        if self.scope != RUST_SCOPE:
            return {}
        require(hasattr(self, "_context"), "unbound native dual close")
        _rust_inputs(self, inputs, slot)
        _match(inputs["session_id"], self._context["session_id"])
        _match(inputs["opening_snapshot_sha256"], self._openings[slot])
        return {
            "context": {
                **self._context,
                "slot": slot,
                "opening_snapshot_sha256": self._openings.copy(),
            }
        }

    def verify_app(self, receipt):
        self.host.verify_pair(self.document, receipt, self.executor, self.profiles)
        verified = "reference_verified" if self.scope == SCOPE else "native_b_verified"
        return [step.get("phase", step["op"]) for step in self.document["steps"]], {
            verified: True,
            "held_read": self.overlap,
        }


def run(
    stack,
    target,
    args,
    program,
    board,
    manifest,
    inputs,
    plan,
    guard,
    checkpoint,
    end,
    execute,
):
    root = args.output
    checkpoint()
    b = probe_fixture.start_peer(*target, end, guard)
    stack.callback(b.close, root / "b-close.json")
    b.check()
    inputs["reference"] = {
        "resource_identity": b.target.resource_identity,
        "session_id": b.target.session_id,
        "boot": b.fixture.require_attested_boot(b.target, b.lease).hex(),
    }
    guard()
    child = stack.enter_context(
        native._native(
            program,
            board,
            manifest,
            inputs["candidate_manifest_sha256"],
            snapshot=args.snapshot,
        )
    )
    a = native.NativePeer(child, plan.profiles["a"], inputs["run_id"], plan.name)
    connected = False

    def check_owner():
        guard()
        require(child.poll() is None, "DK A owner exited during dual probe")
        check_deadline(end)

    def check_a():
        nonlocal connected
        checkpoint()
        check_owner()
        if not connected:
            native.expect_connected(a._receive(end))
            connected = True
        check_owner()

    # Use local checks for each BTP request. The process challenge belongs to the handoff.
    holds = probe_fixture.ReadHandoffs(
        {"b": b}, root, end, check_owner, None, check_a=check_a
    )
    receipt = execute(holds if plan.overlap else probe._unexpected)
    # A failed App open may never connect to A. Preserve its verdict before waiting on the CLI.
    require(receipts.verdict(receipt) == "passed", "dual App probe failed")
    if plan.overlap:
        require(not holds.expected and connected, "incomplete dual read handoffs")
    guard()
    b.check()
    check_a()
    close = a.finish_session(inputs)
    return receipt, {
        "handoffs": plan.actions,
        "ticket": None,
        "terminals": [],
        "publications": [],
        "close": close,
    }


def _rust_inputs(plan, inputs, slot):
    require(
        plan.scope in RUST_MATRICES.values()
        and inputs["slot"] == slot
        and inputs["run_id"] == plan.document["run_id"]
        and inputs.get("scene", plan.name) == plan.name
        and inputs.get("scope", plan.scope) == plan.scope,
        "foreign native dual peer",
    )
    # Both optional projections of the original CLI inspection are mandatory here.
    _hex(inputs.get("opening_snapshot_sha256"), "opening snapshot")
    _hex(inputs.get("profile_bin_sha256"), "profile projection")


def _start_rust(stack, owner, plan, scene):
    inputs = owner.inputs
    child = stack.enter_context(
        native._native(
            owner.program,
            owner.board,
            owner.manifest,
            inputs["candidate_manifest_sha256"],
            snapshot=inputs["opening_snapshot_sha256"],
        )
    )
    return native.NativePeer(
        child, plan.profiles[inputs["slot"]], inputs["run_id"], scene, read_role=_READ
    )


def check_devices(a, b):
    require(
        a.name == "dk_a"
        and b.name == "dk_b"
        and a.port != b.port
        and resource_lease.canonical_identity("jlink", a.probe_serial)
        != resource_lease.canonical_identity("jlink", b.probe_serial),
        "wrong or duplicate native dual board",
    )


def run_rust(stack, a, b, plan, guard, checkpoint, end, execute, *, on_close=None):
    """Drive the two admitted CLI owners on the caller's cleanup stack."""
    plan.bind_closes(a.inputs, b.inputs)
    check_devices(a.board, b.board)
    check_deadline(end)
    end = min(end, time.monotonic() + native._SECONDS)

    def check(*peers):
        guard()
        require(
            all(peer.child.poll() is None for peer in peers),
            "native owner exited during dual probe",
        )
        check_deadline(end)

    a.inputs["pending_stage"] = "start-a"
    checkpoint()
    check()
    first = _start_rust(stack, a, plan, plan.name)
    check(first)
    a.inputs["pending_stage"] = "start-b"
    second = _start_rust(stack, b, plan, "cancellation" if plan.overlap else plan.name)
    check(first, second)
    handoffs = []
    b_facts = {
        **plan.close_context(b.inputs, "b"),
        "handoffs": handoffs,
        "ticket": None,
        "terminals": second.terminals,
        "publications": second.publications,
        "close": None,
    }
    blocked = False

    def check_pair():
        check(first, second)
        checkpoint()
        check(first, second)

    def handoff(action):
        nonlocal blocked
        require(not blocked, "failed native dual handoff cannot be resumed")
        blocked = True
        index = len(handoffs)
        require(
            index < len(plan.actions) and action == plan.actions[index],
            "unexpected native dual handoff",
        )
        a.inputs["pending_stage"] = action
        check_pair()
        entry = {"action": action}
        if action == "hold-arm":
            native.expect_connected(first._receive(end))
            check(first, second)
            # arm_operation consumes B's single Connected before sending ARM.
            b_facts["ticket"] = second.arm_operation(
                "read", _READ, plan.read_value, b"", end
            )
        elif action == "hold-verify":
            second.held(b_facts["ticket"], end)
            entry["ticket_sha256"] = b_facts["ticket"]["ticket_sha256"]
        elif action == "hold-release":
            # The CLI reports the COMMIT terminal here. HELD is observed only once.
            entry["ticket_sha256"] = second.finish(b_facts["ticket"], False, end)
        else:
            raise EvidenceError("unsupported native dual handoff")
        entry["monotonic"] = time.monotonic()
        handoffs.append(entry)
        check(first, second)
        blocked = False
        a.inputs["pending_stage"] = "app"

    a.inputs["pending_stage"] = "app"
    try:
        receipt = execute(handoff)
        require(receipts.verdict(receipt) == "passed", "dual App probe failed")
        completed = [entry["action"] for entry in handoffs]
        require(
            not blocked and completed == plan.actions, "incomplete dual read handoffs"
        )
        plan.verify_app(receipt)
        check_pair()
        if not plan.overlap:
            for peer in (first, second):
                native.expect_connected(peer._receive(end))
                check(first, second)

        a.inputs["pending_stage"] = "close-a"
        a_facts = {
            **plan.close_context(a.inputs, "a"),
            "handoffs": completed,
            "ticket": None,
            "terminals": first.terminals,
            "publications": first.publications,
            "close": first.finish_session(a.inputs),
        }
        if on_close:
            on_close("a", a_facts)
        a.inputs["pending_stage"] = "close-b"
        check(second)
        _match(b_facts["context"], plan.close_context(b.inputs, "b")["context"])
        b_facts["close"] = second.finish_session(b.inputs)
        verify_rust_b(plan, b.inputs, b_facts)
        check()
    finally:
        blocked = True
        # Preserve the single attempt, including a captured ticket or terminal
        # when EOF, timeout or lost authority prevents a verified B close.
        if on_close:
            on_close("b", b_facts)
    del a.inputs["pending_stage"]
    return receipt, a_facts, b_facts


def verify_rust_b(plan, inputs, facts):
    """Replay DK B's CLI observations independently of the App receipt."""
    _rust_inputs(plan, inputs, "b")
    try:
        return _rust_close(plan, inputs, facts)
    except (KeyError, TypeError) as error:
        raise EvidenceError("malformed native DK B evidence") from error


def _rust_close(plan, inputs, facts):
    close = facts["close"]
    link = close["advertising"]["connection"]
    generation = native._uint(link["generation"], 1, 0xFFFFFFFF - 2)
    handoffs = facts["handoffs"]
    terms = facts["terminals"]
    require(
        type(handoffs) is list
        and len(handoffs) == len(plan.actions)
        and type(terms) is list
        and len(terms) == int(plan.overlap),
        "wrong native dual operation count",
    )
    ticket = None
    if plan.overlap:
        require(type(facts["ticket"]) is dict, "missing held read ticket")
        pin = _hex(facts["ticket"]["ticket_sha256"], "held ticket")
        ticket = {
            "sequence": 1,
            "operation": "read",
            "role": _READ,
            "after": plan.read_value.hex(),
            "ticket_sha256": pin,
        }
        native._terminal(terms[0], ticket, generation, generation, False)
        native._distinct(terms)
        previous = -1.0
        for action, entry in zip(plan.actions, handoffs, strict=True):
            at = entry["monotonic"]
            require(
                type(at) is float and math.isfinite(at) and at >= 0 and at > previous,
                "unordered native dual handoffs",
            )
            previous = at
            expected = {"action": action, "monotonic": at}
            if action != "hold-arm":
                expected["ticket_sha256"] = pin
            _match(entry, expected)
        require(
            previous - handoffs[0]["monotonic"] < native._SECONDS,
            "native dual handoffs exceed the session budget",
        )
    _match(
        facts,
        {
            **plan.close_context(inputs, "b"),
            "handoffs": handoffs,
            "ticket": ticket,
            "terminals": terms,
            "publications": [],
            "close": native._inspection(close, inputs, generation, []),
        },
    )
    require(
        close["snapshot_sha256"] != inputs["opening_snapshot_sha256"],
        "unchanged idle snapshot",
    )
    return link


def reference(root, inputs):
    data = inputs["reference"]
    ref = probe_fixture.verify_reference_peer(
        root,
        identity=data["resource_identity"],
        session_id=data["session_id"],
        overlap=inputs["scene"] == "overlap",
    )
    close = strict_json(read_small(root / "b-close.json"))
    _match(
        data,
        {
            "resource_identity": ref.resource_identity,
            "session_id": ref.session_id,
            "boot": close["boot_nonce"],
        },
    )
    require(
        ref.session_id not in (inputs["session_id"], inputs["run_id"]),
        "reused reference session",
    )
    return ref


def check_binding(inputs, binding):
    check_bindings(inputs["reference"], binding)


def check_bindings(ref, binding):
    require(
        ref["resource_identity"] != binding["resource_identity"]
        and ref["boot"] != binding["boot"]
        and ref["session_id"] != binding["session_id"],
        "dual boards share an identity, boot or session",
    )
