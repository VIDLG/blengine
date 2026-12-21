"""Mobile harness probes with one pinned nrfix CLI owner per native DK."""

from __future__ import annotations

import json
import sys
import tempfile
import time
import uuid
from builtins import BaseExceptionGroup
from contextlib import ExitStack
from pathlib import Path
from types import SimpleNamespace

from nrfix import resource_lease
from nrfix.btp.fault import Operation
from nrfix.profile import ProfileSnapshot

from tools.io import evidence_io
from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.io.evidence_io import check_deadline, read_small, require, strict_json
from tools.rf import (
    evidence,
    native_advertising,
    native_binding,
    native_compare,
    native_dual,
    native_reconnect,
    native_recovery,
    probe,
)
from tools.rf import native_apple as native
from tools.rf.candidate_compare import _checked
from tools.rf.candidate_replay import _PROFILES, _hex, _match
from tools.rf.driver import FAULT_KINDS, NativeSceneDriver, _peer_hold_spec
from tools.rf.inproc_driver import ANDROID_SURFACE_SPECS, IOS_SURFACE_SPECS
from tools.rf.plans import build_harness_plan
from tools.rf.receipt import (
    decode_projection,
    require_plan_receipt,
    require_shutdown_resources,
)
from tools.rf.targets import derive_profile_targets

SCOPE = "nrfix-native-mobile-probe-v1"
MANAGED_SCOPE = "nrfix-native-managed-scene-v1"
SCENES = probe.NATIVE_SCENES
MATRICES = {
    f"nrfix-native-mobile-matrix-v{version}": tuple(
        scene for group in probe.NATIVE_GROUPS[:version] for scene in group
    )
    for version in range(1, len(probe.NATIVE_GROUPS) + 1)
}
for _matrix in (native_dual.MATRIX, *native_dual.RUST_MATRICES):
    MATRICES[_matrix] = tuple(probe.NATIVE_DUAL.values())


def _managed_context(inputs):
    require(inputs["slot"] == "a", "expected managed DK A")
    return {
        "scope": MANAGED_SCOPE,
        **{k: inputs[k] for k in ("binding_kind", "binding_sha256") if k in inputs},
        "slot": "a",
        "scene": inputs["scene"],
        "run_id": inputs["run_id"],
        "session_id": inputs["session_id"],
        "opening_snapshot_sha256": inputs["opening_snapshot_sha256"],
    }


class MobilePlan(NativeSceneDriver):
    """Use the existing merged App plan and trace for both live and offline checks."""

    one_process = True

    def __init__(self, inputs, profile, root):
        name = inputs["scene"]
        require(name in SCENES, "unsupported native scene")
        self.context = (
            _managed_context(inputs) if inputs.get("scope") == MANAGED_SCOPE else None
        )
        scene = evidence.SCENES[name]
        self.platform_name = inputs["platform"]
        require(self.platform_name in ("ios", "android"), "unknown platform")
        specs = (
            IOS_SURFACE_SPECS if self.platform_name == "ios" else ANDROID_SURFACE_SPECS
        )
        self.kind, self.record_scope, self.executor = specs[inputs["surface"]]
        self.role = scene.characteristic_role
        self.cycles = scene.cycles if name in probe.NATIVE_RECOVERY else None
        self.reconnect = name in probe.NATIVE_RECONNECT
        self.peer_free = name in probe.NATIVE_ADVERTISING or name == "cancel-connect"
        sub, gatt, service_data, local_name = derive_profile_targets(profile, scene)
        self.reject = name in probe.NATIVE_REJECTIONS
        self.operation = None
        if scene.kind in FAULT_KINDS:
            self.operation, self.requested, before = _peer_hold_spec(
                scene.kind, gatt, sub
            )
            if before is None:
                before = (
                    bytes(2)
                    if self.operation is Operation.CCC_WRITE
                    else profile.characteristic_for_role(self.role).initial_value
                )
            self.before = before
        elif scene.kind == "subscription":
            require(sub["mode"] == name, "profile and delivery differ")
        elif name in probe.NATIVE_LIFECYCLE:
            require(sub["mode"] == "notification", "expected a notification target")
        if self.cycles or name in ("io", "disconnect"):
            self.before = profile.characteristic_for_role(self.role).initial_value
        super().__init__(
            scene=scene,
            device=inputs["device"],
            app_id=inputs["app_id"],
            output=root,
            cwd=probe.ios_runner.PROJECT_ROOT,
            fresh_install=False,
            expected_local_name=local_name,
            service_filter=profile.service_uuid,
            subscription=sub,
            gatt=gatt,
            expected_service_data=service_data,
            expected_manufacturer_data=profile.manufacturer_data,
        )
        self._run_id = inputs["run_id"]
        self.document = build_harness_plan(
            name,
            list(self._merged_steps()),
            run_id=self._run_id,
            sequenced_handoffs=True,
        )
        self.actions = [phase.host for phase in self._phases if phase.host]
        if self.cycles:
            _match(self.actions, ["drop", "resume"] * (self.cycles - 1) + ["drop"])
        elif self.reconnect:
            _match(self.actions, native_reconnect.actions(name))
        elif self.peer_free:
            _match(self.actions, ["withdraw"] if name == "connect-failure" else [])
        else:
            require(
                bool(self.actions) == (name not in probe.NATIVE_APP_IO),
                "changed fixture action plan",
            )

    def verify_app(self, receipt):
        require_plan_receipt(
            receipt,
            driver=self.executor,
            run_id=self._run_id,
            scene=self._scene.name,
            steps=tuple(self.document["steps"]),
        )
        require_shutdown_resources(receipt, self.executor)
        phases = self._split_phases(
            {
                "status": receipt["verdict"],
                "receipt": receipt,
                "projection": decode_projection(self.document, receipt),
            }
        )
        if self.operation is not None:
            self._require_fault_target(phases, self.operation, self.before)
        elif self._scene.kind == "subscription":
            first = phases["subscribe"]["projection"]
            self._assert_fact(
                first, "topology", "gattTarget", self._subscription["uuid"]
            )
            self._assert_fact(first, "subscribed", "notifyTotal", "0")
            self._assert_fact(
                phases["collect"]["projection"], "notified", "notifyTotal", "1"
            )
        trace = self._observations(phases)
        if self._scene.name in ("io", "disconnect"):
            phase, field = (
                ("io", "io-initial")
                if self._scene.name == "io"
                else ("open", "disconnect-initial")
            )
            require(
                self._value_read(phases[phase], field, self._gatt["uuid"])
                == evidence.render_gatt_value(self.before),
                "unexpected initial characteristic value",
            )
        if self.cycles:
            for cycle in range(self.cycles):
                scan = phases[f"scan:{cycle}"]
                self._assert_fact(
                    scan["projection"], "topology", "gattTarget", self._gatt["uuid"]
                )
                require(
                    self._value_read(scan, f"cycle-{cycle}-value", self._gatt["uuid"])
                    == evidence.render_gatt_value(self.before),
                    "wrong recovery readback",
                )
        if self._scene.name in probe.NATIVE_LIFECYCLE:
            self._assert_fact(
                phases["value"]["projection"], "notified", "notifyTotal", "1"
            )
        if self._scene.name == "background":
            self._assert_fact(
                phases["back"]["projection"], "drained", "notifyTotal", "2"
            )
        result = {}
        if self._scene.name == "ccc-disable-reject":
            # A completed peripheral transmission alone cannot attest App delivery.
            observed = phases["probe"]["projection"]
            branch = self._wait_any_branch(phases["probe"])
            self._assert_fact(
                observed, "probed", "notifyTotal", "2" if branch == 0 else "1"
            )
            result["after_rejected_disable"] = (
                "delivered" if branch == 0 else "unverified"
            )
        return trace, result


class Handoffs:
    def __init__(self, plan, peer, guard, end):
        self.plan = plan
        self.peer = peer
        self.guard = guard
        self.end = end
        self.completed = []
        self.ticket = None
        self.failed = False

    def __call__(self, action):
        require(not self.failed, "failed handoff cannot be resumed")
        self.failed = True
        index = len(self.completed)
        require(
            index < len(self.plan.actions) and action == self.plan.actions[index],
            "unexpected native handoff",
        )
        self.guard()
        check_deadline(self.end)
        if action == "publish":
            if index == 0:
                native.expect_connected(self.peer._receive(self.end))
            self.peer.publish(self.plan.role, self.end)
        elif action == "hold-arm":
            self.ticket = self.peer.arm_operation(
                native.operation_name(self.plan.operation),
                self.plan.role,
                self.plan.before,
                self.plan.requested,
                self.end,
            )
        elif action in ("hold-verify", "hold-reject"):
            self.peer.held(self.ticket, self.end)
            if action == "hold-reject":
                # The App must have observed its pending operation before we let
                # the CLI submit the already selected reject decision.
                self.guard()
                check_deadline(self.end)
                self.peer.finish(self.ticket, True, self.end)
        elif action == "hold-release":
            self.peer.finish(self.ticket, False, self.end)
        else:
            raise ValueError("unsupported native handoff")
        self.guard()
        check_deadline(self.end)
        self.completed.append(action)
        self.failed = False

    def finish(self, inputs):
        require(
            not self.failed and self.completed == self.plan.actions,
            "incomplete native handoffs",
        )
        self.guard()
        check_deadline(self.end)
        if not self.plan.actions:
            # The CLI emits Connected once even when the phone performs all ATT I/O.
            native.expect_connected(self.peer._receive(self.end))
            self.guard()
            check_deadline(self.end)
        return self.facts(self.peer.finish_session(inputs))

    def facts(self, close=None):
        ticket = self.ticket
        if self.plan.reject and ticket is not None:
            ticket = ticket | {
                "before": self.plan.before.hex(),
                "requested": self.plan.requested.hex(),
            }
        return {
            "handoffs": self.completed,
            "ticket": ticket,
            "terminals": self.peer.terminals,
            "publications": self.peer.publications,
            "close": close,
        }


def verify_fixture(plan, inputs, row):
    expected = (
        plan.name if isinstance(plan, native_dual.DualPlan) else plan.document["scene"]
    )
    require(inputs["scene"] == expected, "unexpected mobile scene")
    if inputs.get("scope") == MANAGED_SCOPE:
        require(isinstance(plan, MobilePlan), "expected managed single DK plan")
        _match(plan.context, _managed_context(inputs))
        row = row.copy()
        _match(row.pop("context", None), plan.context)
    if plan.cycles:
        return native_recovery.validate(plan, inputs, row)
    if plan.reconnect:
        return native_reconnect.validate(inputs, row)
    if plan.peer_free:
        return native_advertising.validate(inputs, row)
    pubs = row["publications"]
    terms = row["terminals"]
    close = row["close"]
    link = close["advertising"]["connection"]
    generation = native._uint(link["generation"], 1, 0xFFFFFFFF - 2)
    _match(row["handoffs"], plan.actions)
    require(
        type(pubs) is list and type(terms) is list, "bad native operation inventory"
    )
    require(
        len(pubs) == plan.actions.count("publish"), "wrong native publication count"
    )
    if plan.operation is not None:
        require(len(terms) == 1, "expected one native terminal")
        ticket = {
            "sequence": 1,
            "operation": native.operation_name(plan.operation),
            "role": plan.role,
            "after": plan.before.hex(),
            "ticket_sha256": _hex(row["ticket"]["ticket_sha256"], "held ticket"),
        }
        request = (
            {"before": plan.before.hex(), "requested": plan.requested.hex()}
            if plan.reject
            else {}
        )
        _match(row["ticket"], ticket | request)
        prior = plan.actions[: plan.actions.index("hold-arm")].count("publish")
        native._terminal(terms[0], ticket, generation, generation + prior, plan.reject)
    else:
        require(not terms and row["ticket"] is None, "unexpected native fault")
    for sequence, publication in enumerate(pubs, 1):
        native._publication(
            publication, generation, sequence, plan.role, plan._subscription["value"]
        )
        if sequence > 1:
            previous = pubs[sequence - 2]["transmission"]
            current = publication["transmission"]
            require(
                current["observation"] == previous["observation"] + 1
                and current["pdu_sequence"] > previous["pdu_sequence"]
                and current["pdu_ms"] >= previous["completed_ms"],
                "discontinuous native notifications",
            )
    native._distinct(terms + pubs)
    _match(close, native._inspection(close, inputs, generation, pubs))
    require(
        close["snapshot_sha256"] != inputs["opening_snapshot_sha256"],
        "unchanged idle snapshot",
    )
    expected = {
        k: row[k] for k in ("handoffs", "ticket", "terminals", "publications", "close")
    }
    if isinstance(plan, native_dual.DualPlan):
        expected.update(plan.close_context(inputs, "a"))
    _match(row, expected)
    return link


def _stage(source, host_pin, binary, native_pin, image, image_pin, temp, *, slot="a"):
    args = SimpleNamespace(
        source=Path(source),
        pin=host_pin,
        native=(binary, native_pin),
        candidate_manifest=(Path(image) / "manifest.json", image_pin),
        slot=slot,
    )
    program, manifest, inputs = native._stage_inputs(args, temp)
    candidate = strict_json(_checked(manifest, image_pin))
    require(
        "--cfg=nrfix_ack_lab" not in candidate["inputs"]["rustflags"],
        "lab image cannot serve ordinary mobile probes",
    )
    inputs["profile_bin_sha256"] = candidate["profile_bin_sha256"]
    for name, field in (
        ("image.bin", "bin"),
        ("image.elf", "elf"),
        ("profile.bin", "profile_bin"),
    ):
        _checked(Path(image) / name, candidate[field + "_sha256"])
    return program, manifest, inputs


def _peers(temp, binary, first, second=None):
    """Stage the same pinned CLI in isolated trees, for both admission and replay."""

    def stage(slot, spec):
        host, image, snapshot = spec
        folder = temp / slot
        folder.mkdir()
        program, manifest, pins = _stage(*host, *binary, *image, folder, slot=slot)
        pins["opening_snapshot_sha256"] = _hex(snapshot, "opening snapshot")
        return SimpleNamespace(program=program, manifest=manifest, inputs=pins)

    a = stage("a", first)
    if second is None:
        return a, None
    b = stage("b", second)
    left, right = (
        strict_json(_checked(p.manifest, p.inputs["candidate_manifest_sha256"]))
        for p in (a, b)
    )
    _match(left["inputs"], right["inputs"])
    _match(_hex(left["snapshot_sha256"], "source snapshot"), right["snapshot_sha256"])
    _match(a.inputs["sdk"], b.inputs["sdk"])
    require(
        a.inputs["native_sha256"] == b.inputs["native_sha256"]
        and left["bin_sha256"] != right["bin_sha256"]
        and all(
            a.inputs[key] != b.inputs[key]
            for key in (
                "host_manifest_sha256",
                "candidate_manifest_sha256",
                "image_sha256",
                "profile_sha256",
                "profile_bin_sha256",
                "opening_snapshot_sha256",
            )
        ),
        "inconsistent native pair or reused DK inputs",
    )
    return a, b


def _admit(peer, identity):
    board, _, profile = native._device(peer.inputs)
    require(
        resource_lease.canonical_identity("jlink", board.probe_serial) == identity
        and resource_lease.identity_for_port(board.port) == identity,
        "unauthorized native DK",
    )
    peer.board = board
    return profile


def _check_staged(*peers):
    for peer in peers:
        pins = peer.inputs
        require(
            sha256_file(peer.program) == pins["native_sha256"]
            and sha256_file(peer.manifest) == pins["candidate_manifest_sha256"]
            and sha256_file(peer.manifest.with_name("profile.bin"))
            == pins["profile_bin_sha256"],
            "native inputs changed",
        )


def _checked_session(root, inputs):
    session = inputs["session_id"]
    require(
        str(uuid.UUID(session)) == session and session != inputs["run_id"],
        "invalid phone session",
    )
    directory = root / "session" / session
    require(
        list((root / "session").iterdir()) == [directory], "unexpected phone session"
    )
    document = evidence.verify_bound_release(directory, inputs["platform"])
    key = "app_tree_sha256" if inputs["platform"] == "ios" else "apk_sha256"
    for name in ("session_id", "app_id", "device", key):
        _match(document[name], inputs[name])


class _ManagedPeer(native.NativePeer):
    """Cap the CLI's independent ten-second finish window at the scene deadline."""

    def __init__(self, *args, end, **kwargs):
        super().__init__(*args, **kwargs)
        self.end = end

    def finish_channel(self, deadline):
        super().finish_channel(min(self.end, deadline))

    def _receive(self, deadline, *, peek=False):
        return super()._receive(min(self.end, deadline), peek=peek)

    def require_exit(self, deadline):
        super().require_exit(min(self.end, deadline))


def _prepare_plan(args, plan, session, guard, deadline, *peers):
    publish_new_json(args.output / "plan.json", plan.document)
    _check_staged(*peers)
    budget = (
        native_recovery.BUDGET
        if plan.cycles
        else native_reconnect.BUDGET
        if plan.reconnect
        else native._SECONDS
    )
    end = min(deadline, session.deadline, time.monotonic() + budget)
    managed = isinstance(plan, MobilePlan) and plan.context is not None

    def check_handoff():
        # The full iOS challenge belongs at scene boundaries. During ATT
        # holds the platform owner checks the pinned process and receipts.
        guard()
        if managed:
            check_deadline(end)
        session.candidate.inspect_running_identity(deadline=end)
        guard()
        if managed:
            check_deadline(end)

    def execute(handoff):
        if managed:
            check_deadline(end)
        receipt = probe._ipc(args, session, plan.document, handoff, deadline=end)
        publish_new_json(args.output / "receipt.json", receipt)
        return receipt

    if managed:
        check_deadline(end)
        if args.platform == "android":
            probe.android_session.pace_android_scan_start(
                args.device, session.app_id, deadline=end, reserve=False
            )
        check_handoff()
    return end, check_handoff, execute


def _execute_single(args, inputs, a, profile, session, guard, checkpoint, deadline):
    root = args.output
    plan = MobilePlan(inputs, profile, root)
    end, check_handoff, execute = _prepare_plan(args, plan, session, guard, deadline, a)
    managed = plan.context is not None
    program, board, manifest = a.program, a.board, a.manifest
    if plan.cycles:
        receipt, facts = native_recovery.run(
            program, board, manifest, inputs, plan, profile, check_handoff, end, execute
        )
    elif plan.reconnect or plan.peer_free:
        run = native_reconnect.run if plan.reconnect else native_advertising.run
        # The sequence tree must never contain raw CLI streams or owner challenges.
        private = (
            getattr(
                args, "witness_dir", program.with_name(inputs["run_id"] + ".private")
            )
            if managed
            else root.with_name(root.name + ".private")
        )
        receipt, facts = run(
            program, board, manifest, inputs, private, check_handoff, end, execute
        )
    else:
        with native._native(
            program,
            board,
            manifest,
            inputs["candidate_manifest_sha256"],
            snapshot=args.snapshot,
        ) as child:
            peer_type = _ManagedPeer if managed else native.NativePeer
            peer = peer_type(
                child,
                profile,
                inputs["run_id"],
                "gatt" if plan.reject else args.scene,
                read_role=plan.role,
                deferred_ms=15000 if plan.reject else None,
                **({"end": end} if managed else {}),
            )
            handoff = Handoffs(plan, peer, check_handoff, end)
            try:
                receipt = execute(handoff)
                facts = handoff.finish(inputs)
            except BaseException as error:
                inputs["completed_handoffs"] = list(handoff.completed)
                inputs["native_exit"] = child.poll()
                if managed and (handoff.ticket or peer.terminals or peer.publications):
                    try:
                        publish_new_json(
                            root / "a-close.json",
                            handoff.facts() | {"context": plan.context},
                        )
                    except Exception as failure:  # noqa: BLE001 - retain the primary failure
                        error.add_note(f"partial close: {type(failure).__name__}")
                raise
    if managed:
        require("context" not in facts, "unexpected native close context")
        facts = facts | {"context": plan.context}
    publish_new_json(root / "a-close.json", facts)
    if managed:
        check_deadline(end)
        checkpoint(deadline=end)
        check_deadline(end)
    else:
        checkpoint()
    verify_fixture(plan, inputs, facts)
    trace, _ = plan.verify_app(receipt)
    _check_staged(a)
    if managed:
        check_deadline(end)
    final = facts["after"] if plan.cycles or plan.reconnect else facts["close"]
    return trace, final["snapshot_sha256"]


def execute_managed_child(
    args, inputs, a, profile, session, guard, checkpoint, deadline
):
    """Run one admitted DK A scene. The caller owns the phone and seals the child."""
    check_deadline(deadline)
    check_deadline(session.deadline)
    require(
        inputs["scope"] == MANAGED_SCOPE
        and inputs["host_gate_status"] == "pending"
        and inputs["scene"] == args.scene
        and inputs["platform"] == args.platform
        and inputs["surface"] == args.surface
        and inputs["session_id"] == session.session_id != inputs["run_id"]
        and inputs["app_id"] == session.app_id
        and inputs["device"] == args.device
        and inputs.get("binding_kind") == getattr(args, "binding_kind", None)
        and "native_b" not in inputs,
        "foreign managed scene or phone session",
    )
    if args.platform == "android":
        require(args.use_root, "Android probes require explicit --use-root")
    # Staging is shared. Only the opening snapshot advances from one scene to the next.
    pins = (
        a.inputs
        | native_binding.result(args)
        | {"opening_snapshot_sha256": _hex(args.snapshot, "opening snapshot")}
    )
    _match({key: inputs[key] for key in pins}, pins)
    evidence_io.no_links(args.output)
    require(not any(args.output.iterdir()), "expected empty managed child directory")
    return _execute_single(
        args, inputs, a, profile, session, guard, checkpoint, deadline
    )


def _execute(args, inputs):
    root = args.output
    mixed = inputs["scope"] == native_dual.SCOPE
    rust = inputs["scope"] == native_dual.RUST_SCOPE
    require(mixed or rust or inputs["scope"] == SCOPE, "foreign native probe scope")
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack:
        a, b = _peers(
            Path(tmp).resolve(),
            args.native,
            (args.frozen_host, args.image, args.snapshot),
            (args.b_frozen_host, args.b_image, args.b_snapshot) if rust else None,
        )
        inputs.update(a.inputs)
        profile = _admit(a, args.dk_a_identity)
        program, board, manifest = a.program, a.board, a.manifest
        peers = (a, b) if rust else (a,)
        if rust:
            other = _admit(b, args.dk_b_identity)
            native_dual.check_devices(board, b.board)
            a.inputs = inputs
            b.inputs["run_id"] = inputs["run_id"]
            inputs["native_b"] = b.inputs
            plan = native_dual.DualPlan(inputs, profile, other)
            inputs["pending_stage"] = "open-phone"
        elif mixed:
            target = native_dual.prepare(stack, args, board)
            plan = native_dual.DualPlan(inputs, profile, target[0].profile_plan)
        session = probe._open(args, probe.HOSTS[args.surface])
        try:
            inputs.update(
                session_id=session.session_id, app_id=session.app_id, device=args.device
            )
            key = "app_tree_sha256" if args.platform == "ios" else "apk_sha256"
            inputs[key] = _hex(getattr(args, key), "App digest")
            guard, checkpoint = probe.bind_session(session, inputs["run_id"])
            if rust:
                b.inputs["session_id"] = session.session_id
            if rust or mixed:
                end, check_handoff, execute = _prepare_plan(
                    args, plan, session, guard, session.deadline, *peers
                )
            if rust:

                def publish_close(slot, row):
                    if slot == "a":
                        verify_fixture(plan, inputs, row)
                    publish_new_json(root / f"{slot}-close.json", row)

                receipt, facts, b_facts = native_dual.run_rust(
                    stack,
                    a,
                    b,
                    plan,
                    guard,
                    check_handoff,
                    end,
                    execute,
                    on_close=publish_close,
                )
                inputs["pending_stage"] = "verify-probe"
            elif mixed:
                receipt, facts = native_dual.run(
                    stack,
                    target,
                    args,
                    program,
                    board,
                    manifest,
                    inputs,
                    plan,
                    guard,
                    check_handoff,
                    end,
                    execute,
                )
                publish_new_json(root / "a-close.json", facts)
            else:
                trace, snapshot = _execute_single(
                    args,
                    inputs,
                    a,
                    profile,
                    session,
                    guard,
                    checkpoint,
                    session.deadline,
                )
            if rust or mixed:
                checkpoint()
                if mixed:
                    verify_fixture(plan, inputs, facts)
                trace, _ = plan.verify_app(receipt)
                _check_staged(*peers)
        except BaseException as primary:
            try:
                probe._close(session, None)
            except BaseException as cleanup:  # noqa: BLE001 - preserve both failures
                raise BaseExceptionGroup(
                    "native probe and phone cleanup failed", [primary, cleanup]
                ) from None
            raise
        if rust:
            inputs["pending_stage"] = "release-phone"
        probe._close(session, None)
        if mixed:
            # Release the phone before settling B, then replay only closed witnesses.
            stack.close()
            native_dual.reference(root, inputs)
        _checked_session(root, inputs)
        if mixed or rust:
            snapshot = facts["close"]["snapshot_sha256"]
        snapshots = {"snapshot_sha256": snapshot}
        if rust:
            snapshots["b_snapshot_sha256"] = b_facts["close"]["snapshot_sha256"]
        return trace, snapshots


def run_cli(args):
    require(not native_binding.options(args), "managed binding on standalone probe")
    second = [
        getattr(args, key, None) for key in ("b_frozen_host", "b_image", "b_snapshot")
    ]
    scope = native_dual.SCOPE if args.scene in probe.NATIVE_DUAL.values() else SCOPE
    if any(value is not None for value in second):
        require(
            scope == native_dual.SCOPE and all(second), "invalid native DK B inputs"
        )
        scope = native_dual.RUST_SCOPE
    evidence_io.no_links(args.output)
    args.output.mkdir(mode=0o700, parents=True, exist_ok=False)
    result = {
        "scope": scope,
        "surface": args.surface,
        "platform": args.platform,
        "scene": args.scene,
        "run_id": str(uuid.uuid4()),
        "host_gate_status": "pending",
        "status": "failed",
    }
    if scope == native_dual.RUST_SCOPE:
        result["pending_stage"] = "admission"
    try:
        trace, snapshots = _execute(args, result)
        result.pop("pending_stage", None)
        result.update(trace=trace, status="passed")
    except BaseException as error:
        result["errors"] = native._errors(error)
        if not isinstance(error, Exception):
            raise
    finally:
        pin = probe._seal(args.output, result)
    if result["status"] != "passed":
        print("native mobile failed", result["errors"], file=sys.stderr)
        return 1
    print(
        json.dumps(
            {
                "manifest_sha256": pin,
                **snapshots,
                "binding_verified": False,
            }
        )
    )
    return 0


def _b_options(args, rust, *, matrix=False):
    for name in ("b_source", "b_image", "b_binding", "b_swd"):
        expected = rust and not (matrix and name == "b_swd")
        require(
            (getattr(args, name, None) is not None) == expected,
            "wrong native DK B options for scope",
        )


def _distinct_edges(edges):
    require(
        len({str(Path(path).absolute()).casefold() for path, _ in edges})
        == len(edges)
        == len({pin for _, pin in edges}),
        "reused boundary",
    )


def _bound(plan, inputs, raw, facts, reference, swd, image, *, binding_kind=None):
    verify = native_dual.verify_rust_b if inputs["slot"] == "b" else verify_fixture
    link = verify(plan, inputs, facts)
    if plan.cycles:
        after = facts["after"]
        owners = [c["connected"]["connection"] for c in facts["cycles"]]
        operations = []
        disconnects = plan.cycles
    elif plan.reconnect or plan.peer_free:
        # Manifest-only inspections omit the projection attested by the full SWD check.
        after = facts["after"] | {"profile_bin_sha256": inputs["profile_bin_sha256"]}
        owners = [w["owner"] for w in facts["windows"]] if plan.reconnect else [link]
        operations = owners
        disconnects = sum(owner["connected"] for owner in owners)
    else:
        after = {k: v for k, v in facts["close"].items() if k != "advertising"}
        owners = [link]
        operations = facts["terminals"] + facts["publications"]
        disconnects = 1
    before = strict_json(_checked(Path(swd[0]), swd[1]))["before"]
    _match(native_compare.opening(before, inputs), link["generation"])
    managed = inputs.get("scope") == MANAGED_SCOPE
    require(inputs.get("binding_kind") == binding_kind, "wrong binding kind")
    if binding_kind is not None:
        require(
            managed and binding_kind == native_binding.RUST_IDLE, "foreign binding kind"
        )
        binding = native_binding.idle(inputs, reference)
        native_binding.check_opening(binding["inspection"], before)
        native._distinct(operations)
    else:
        binding = native_compare.reference_binding(
            inputs,
            strict_json(raw),
            reference,
            completed=(after["generation"], operations),
            managed_opening=link["generation"] if managed else None,
        )
        require(inputs["run_id"] != binding["session_id"], "reused run")
    for owner in owners:
        native_compare.check_binding(binding, owner)
    require(
        after["disconnects"] == before["disconnects"] + disconnects
        and after["records"]
        == before["records"]
        + sum(p["delivery"] == "notify" for p in facts.get("publications", [])),
        "unexpected DK history",
    )
    native_compare.verify_boundaries(
        {"before": before, "after": after},
        binding,
        swd,
        image,
        inputs["candidate_manifest_sha256"],
    )
    return SimpleNamespace(
        link=link,
        after=after,
        binding=binding,
        operations=operations,
        disconnects=disconnects,
    )


def _verified(args, *, on_probe=None, matrix_scope=None, session_root=None):
    managed = session_root is not None
    options = native_binding.options(args)
    require(not options or managed, "managed binding on standalone probe")
    root = args.directory.absolute()
    sealed = strict_json(
        _checked(root / "manifest.json", _hex(args.pin, "mobile manifest"))
    )
    _match(probe.inventory(root), sealed)

    def read(name):
        return strict_json(read_small(root / name))

    inputs = read("result.json")
    scope = inputs["scope"]
    if managed:
        require(
            scope == MANAGED_SCOPE
            and matrix_scope is None
            and inputs["scene"] in SCENES,
            "foreign managed scene",
        )
    rust = scope in native_dual.RUST_MATRICES.values()
    mixed = scope == native_dual.SCOPE
    if rust or matrix_scope in native_dual.RUST_MATRICES:
        expected_scope = (
            native_dual.RUST_SCOPE
            if matrix_scope is None
            else native_dual.RUST_MATRICES.get(matrix_scope)
        )
        require(scope == expected_scope, "wrong native dual probe version")
    _b_options(args, rust)
    if rust:
        _distinct_edges(
            [(s[i], s[i + 1]) for s in (args.swd, args.b_swd) for i in (0, 2)]
        )
    require(
        inputs["status"] == "passed"
        and (managed or scope == SCOPE or mixed or rust)
        and (inputs["scene"] in probe.NATIVE_DUAL.values()) == (mixed or rust)
        and (type(inputs.get("native_b")) is dict) == rust
        and inputs["host_gate_status"] == "pending"
        and "errors" not in inputs
        and str(uuid.UUID(inputs["run_id"], version=4)) == inputs["run_id"],
        "failed or foreign probe",
    )
    expected = {
        "manifest.json",
        "result.json",
        "plan.json",
        "receipt.json",
        "a-close.json",
    }
    if not managed:
        expected.add("session")
    if mixed or rust:
        expected.add("b-close.json")
    if mixed:
        expected.add("b")
        if inputs["scene"] == "overlap":
            expected.update(("hold-arm.json", "hold-verify.json", "hold-release.json"))
    require(
        {p.name for p in root.iterdir()} == expected, "unexpected native probe evidence"
    )

    def spec(data, source, image):
        return (
            (source, data["host_manifest_sha256"]),
            (image, data["candidate_manifest_sha256"]),
            data["opening_snapshot_sha256"],
        )

    with tempfile.TemporaryDirectory() as tmp:
        a, b = _peers(
            Path(tmp).resolve(),
            (args.binary, inputs["native_sha256"]),
            spec(inputs, args.source, args.image),
            spec(inputs["native_b"], args.b_source, args.b_image) if rust else None,
        )
    digest = "app_tree_sha256" if inputs["platform"] == "ios" else "apk_sha256"
    fields = (
        "scope",
        "surface",
        "platform",
        "scene",
        "run_id",
        "host_gate_status",
        "status",
        "session_id",
        "device",
        "app_id",
        "trace",
        digest,
    )
    if mixed:
        fields += ("reference",)
    admitted = (
        a.inputs | {key: inputs[key] for key in fields} | native_binding.result(args)
    )
    if rust:
        b.inputs.update(run_id=inputs["run_id"], session_id=inputs["session_id"])
        admitted["native_b"] = b.inputs
    _match(inputs, admitted)
    profile_bytes = _checked(
        _PROFILES / "multifunction-rf-v2-a.json", inputs["profile_sha256"]
    )
    profile = ProfileSnapshot(profile_bytes).plan
    if rust:
        b_bytes = _checked(
            _PROFILES / "multifunction-rf-v2-b.json", b.inputs["profile_sha256"]
        )
        plan = native_dual.DualPlan(inputs, profile, ProfileSnapshot(b_bytes).plan)
        if scope == native_dual.RUST_SCOPE:
            plan.bind_closes(inputs, b.inputs)
    elif mixed:
        plan = native_dual.DualPlan(
            inputs, profile, native_dual.reference(root, inputs).profile_plan
        )
    else:
        plan = MobilePlan(inputs, profile, root)
    _match(read("plan.json"), plan.document)
    receipt = read("receipt.json")
    trace, delivery = plan.verify_app(receipt)
    _match(inputs["trace"], trace)
    _checked_session(session_root if managed else root, inputs)
    facts = read("a-close.json")
    first = _bound(
        plan,
        inputs,
        profile_bytes,
        facts,
        args.binding,
        args.swd,
        args.image,
        **options,
    )
    operations = first.operations
    if managed:
        delivery.update(
            native_binding.result(args), snapshot_sha256=first.after["snapshot_sha256"]
        )
    if mixed:
        native_dual.check_binding(inputs, first.binding)
    if rust:
        second = _bound(
            plan,
            b.inputs,
            b_bytes,
            read("b-close.json"),
            args.b_binding,
            args.b_swd,
            args.b_image,
        )
        native_dual.check_bindings(first.binding, second.binding)
        operations = operations + second.operations
        require(
            len(
                {
                    inputs["opening_snapshot_sha256"],
                    b.inputs["opening_snapshot_sha256"],
                    first.after["snapshot_sha256"],
                    second.after["snapshot_sha256"],
                }
            )
            == 4,
            "reused dual snapshot",
        )
        delivery.update(
            close_context_verified=scope == native_dual.RUST_SCOPE,
            b_generation=second.link["generation"],
            b_closed=second.after["generation"],
            b_mtu=second.link["mtu"],
            snapshot_sha256=first.after["snapshot_sha256"],
            b_snapshot_sha256=second.after["snapshot_sha256"],
        )
    _match(probe.inventory(root), sealed)
    summary = {
        "scope": scope,
        "surface": inputs["surface"],
        "platform": inputs["platform"],
        "scene": inputs["scene"],
        "generation": first.link["generation"],
        "closed": first.after["generation"],
        **(
            {"connections": first.disconnects}
            if plan.reconnect or plan.cycles
            else {"peer_free": True}
            if plan.peer_free
            else {"mtu": first.link["mtu"]}
        ),
        **delivery,
        "binding_verified": True,
        "host_gate_status": "pending",
    }
    if on_probe is not None:
        on_probe(inputs, first.binding, plan, receipt, facts)
    return summary, inputs, operations


def verify_managed_child(args, session_root, *, on_intermediate=None):
    """Replay one pinned child against the enclosing sequence's phone release."""

    def collect(_inputs, _binding, plan, _receipt, facts):
        if plan.cycles or plan.reconnect:
            # The final close is already in the summary shared with the next scene.
            windows = facts["cycles" if plan.cycles else "windows"]
            for window in windows[:-1]:
                on_intermediate(window["close"]["snapshot_sha256"])

    return _verified(
        args,
        session_root=Path(session_root),
        on_probe=collect if on_intermediate is not None else None,
    )


def verify(args):
    return _verified(args)[0]


def _child(root, name):
    require(
        type(name) is str
        and name not in ("", ".", "..")
        and Path(name).name == name
        and "\\" not in name,
        "expected a single local evidence name",
    )
    return root / name


def verify_matrix(args, *, on_probe=None):
    """Keep per-probe evidence private until the entire matrix has passed."""
    index = strict_json(_checked(args.index, _hex(args.pin, "matrix index")))
    scope = index["scope"]
    from tools.rf import managed_evidence

    if scope in (
        managed_evidence.MATRIX_SCOPE,
        managed_evidence.RUST_MATRIX_SCOPE,
        managed_evidence.QUICK_MATRIX_SCOPE,
    ):
        require(
            on_probe is None and not getattr(args, "zephyr", None),
            "managed sessions cannot be used as standalone probes",
        )
        _b_options(args, False, matrix=True)
        return managed_evidence.verify_matrix(index, args)
    require(not native_binding.options(args), "managed binding on standalone matrix")
    require(scope in MATRICES, "unknown native matrix")
    rust = scope in native_dual.RUST_MATRICES
    _b_options(args, rust, matrix=True)
    runs, boundaries = index["runs"], index["boundaries"]
    worker = _hex(index["worker_sha256"], "SWD worker")
    _match(
        index,
        {
            "scope": scope,
            "runs": runs,
            "boundaries": boundaries,
            **({"b_boundaries": index.get("b_boundaries")} if rust else {}),
            "worker_sha256": worker,
        },
    )
    missing = {
        (platform, surface, scene)
        for platform in ("ios", "android")
        for surface in probe.HOSTS
        for scene in MATRICES[scope]
    }
    require(
        type(runs) is list and len(runs) == len(missing),
        "incomplete native mobile matrix",
    )

    def read_edges(entries):
        require(
            type(entries) is list and len(entries) == len(runs) + 1,
            "incomplete native boundaries",
        )
        result = []
        for entry in entries:
            path = _child(args.directory, entry["file"])
            pin = _hex(entry["sha256"], "boundary")
            _match(entry, {"file": path.name, "sha256": pin})
            result.append((path, pin))
        return result

    edges = read_edges(boundaries)
    b_edges = read_edges(index["b_boundaries"]) if rust else []
    _distinct_edges(edges + b_edges)
    sessions = set()
    phones = {}
    apps = {}
    delivery = {}
    history = []
    reference = None
    previous = None
    previous_b = None
    closed_pins = None
    snapshots = set()
    for i, run in enumerate(runs):
        path = _child(args.directory, run["directory"])
        pin = _hex(run["manifest_sha256"], "probe manifest")
        item = SimpleNamespace(**vars(args))
        item.directory, item.pin = path, pin
        item.swd = [*edges[i], *edges[i + 1], worker]
        if rust:
            item.b_swd = [*b_edges[i], *b_edges[i + 1], worker]
            result, inputs, operations = _verified(
                item, matrix_scope=scope, on_probe=on_probe
            )
            _match(result["scope"], native_dual.RUST_MATRICES[scope])
        elif on_probe is None:
            result, inputs, operations = _verified(item)
        else:
            result, inputs, operations = _verified(item, on_probe=on_probe)
        platform, surface, scene = (result[k] for k in ("platform", "surface", "scene"))
        _match(
            run,
            {
                "directory": path.name,
                "manifest_sha256": pin,
                "platform": platform,
                "surface": surface,
                "scene": scene,
            },
        )
        case = (platform, surface, scene)
        require(case in missing, "unexpected or repeated mobile scene")
        missing.remove(case)
        if scene == "ccc-disable-reject":
            delivery.setdefault(platform, {})[surface] = result[
                "after_rejected_disable"
            ]
        for key in ("run_id", "session_id"):
            require(inputs[key] not in sessions, "reused mobile session")
            sessions.add(inputs[key])
        if scope == native_dual.MATRIX:
            other = inputs["reference"]
            require(other["session_id"] not in sessions, "reused reference session")
            sessions.add(other["session_id"])
            current = (other["resource_identity"], other["boot"])
            require(
                reference is None or current == reference,
                "reference DK or boot changed",
            )
            reference = current
        device = inputs["device"]
        require(phones.setdefault(platform, device) == device, "changed test phone")
        artifact = inputs["app_tree_sha256" if platform == "ios" else "apk_sha256"]
        app = (inputs["app_id"], artifact)
        require(apps.setdefault((platform, surface), app) == app, "changed test host")
        require(
            previous is None or result["generation"] == previous,
            "discontinuous mobile generations",
        )
        if rust:
            openings = (
                inputs["opening_snapshot_sha256"],
                inputs["native_b"]["opening_snapshot_sha256"],
            )
            if closed_pins is None:
                snapshots.update(openings)
            else:
                require(
                    openings == closed_pins and result["b_generation"] == previous_b,
                    "discontinuous native dual windows",
                )
            closed_pins = (result["snapshot_sha256"], result["b_snapshot_sha256"])
            snapshots.update(closed_pins)
            require(len(snapshots) == 2 * (i + 2), "reused native dual snapshot")
            previous_b = result["b_closed"]
        previous = result["closed"]
        history.extend(operations)
    native._distinct(history)
    require(
        len(set(phones.values())) == 2 and len(set(apps.values())) == 6,
        "missing independent mobile hosts",
    )
    return {
        "scope": scope,
        "runs": len(runs),
        "boundaries": len(edges),
        **(
            {
                "b_boundaries": len(b_edges),
                "b_closed": previous_b,
                "native_b_verified": True,
                "close_context_verified": scope == native_dual.RUST_MATRIX,
                "snapshot_sha256": closed_pins[0],
                "b_snapshot_sha256": closed_pins[1],
            }
            if rust
            else {}
        ),
        "hosts": len(apps),
        **({"reference_verified": True} if reference else {}),
        **({"after_rejected_disable": delivery} if delivery else {}),
        "closed": previous,
        "binding_verified": True,
        "host_gate_status": "pending",
    }
