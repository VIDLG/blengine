"""Replay a managed App scene and bind any fault to its original ARM and STATUS."""

from __future__ import annotations

from nrfix.btp.fault import (
    ArmedHold,
    Operation,
    owner_nonce,
    status_document,
    status_from_document,
    ticket_from_document,
)
from nrfix.fixture.session import FixtureSession

from tools.rf.driver import NativeSceneDriver, _peer_hold_spec, _slug, fault_decision
from tools.rf.evidence import FAULT_KINDS, SceneEvidence
from tools.rf.peer_hold import arm_document, require_terminal
from tools.rf.receipt import (
    decode_projection,
    require_plan_receipt,
    require_same_json,
    require_shutdown_resources,
)
from tools.rf.targets import advertising_manufacturer_data, derive_scene_targets


class ManagedReplay(NativeSceneDriver):
    """Reuse the live plan, phase slicing and observation checks without platform I/O."""

    one_process = True

    def __init__(
        self, scene: SceneEvidence, plan: FixtureSession, request: dict, fresh: bool
    ):
        from tools.rf.inproc_driver import ANDROID_SURFACE_SPECS, IOS_SURFACE_SPECS

        android = request["scope"] == scene.scope("android")
        self.platform_name = "android" if android else "ios"
        specs = ANDROID_SURFACE_SPECS if android else IOS_SURFACE_SPECS
        by_kind = {kind: (scope, driver) for kind, scope, driver in specs.values()}
        self.kind = request["driver_kind"]
        self.record_scope, self.executor = by_kind[self.kind]
        self.digest = "apk_sha256" if android else "app_tree_sha256"
        self.artifact = {self.digest: request[self.digest], "driver": self.executor}
        if android:
            self.artifact["activity"] = request["activity"]
        subscription, gatt, service_data, name = derive_scene_targets(plan, scene)
        super().__init__(
            scene=scene,
            device=request["device"],
            app_id=request["app_id"],
            output=plan.root.parent / "driver",
            cwd=plan.root.parent,
            fresh_install=fresh,
            expected_local_name=name,
            service_filter=plan.contract.service_uuid,
            subscription=subscription,
            gatt=gatt,
            expected_service_data=service_data,
            expected_manufacturer_data=advertising_manufacturer_data(plan),
        )
        self._run_id = plan.session_id

    def _artifact(self) -> dict:
        return self.artifact

    def verify_peer(
        self, plan: FixtureSession, proof: dict, close: dict, phases: dict
    ) -> None:
        role = self._scene.characteristic_role
        if role is None:
            raise ValueError("fault scene lacks a target role")
        operation, requested, before = _peer_hold_spec(
            self._scene.kind, self._gatt, self._subscription
        )
        decision = fault_decision(self._scene.kind)
        target = plan.profile_plan.characteristic_for_role(role)
        if before is None:
            before = (
                bytes(2) if operation is Operation.CCC_WRITE else target.initial_value
            )
        arm = proof["arm"]
        ticket = ticket_from_document(arm["ticket"])
        status = status_from_document(proof["firmware"])
        if (
            ticket.owner_nonce != owner_nonce(plan.session_id)
            or ticket.boot_nonce.hex() != close["boot_nonce"]
            or ticket.operation is not operation
        ):
            raise ValueError("foreign fault ticket owner, boot or operation")
        # Native handles are assigned at runtime. Bind the actual ARM handle and peer
        # to STATUS and the role's UUID to both the frozen profile and the App.
        armed = ArmedHold(
            ticket=ticket,
            operation=operation,
            handle=arm["target_handle"],
            before=bytes.fromhex(arm["before_hex"]),
            requested=bytes.fromhex(arm["requested_hex"]),
            peer=bytes.fromhex(arm["peer"]),
        )
        if (
            type(armed.handle) is not int
            or armed.before != before
            or armed.requested != requested
        ):
            raise ValueError("fault ARM differs from the frozen scene target")
        require_terminal(armed, status, decision)
        require_same_json(
            proof,
            {
                "schema_version": 1,
                "arm": arm_document(plan, role, target.uuid, armed),
                "held": True,
                "decision": decision.name,
                "firmware": status_document(status),
            },
            "fault ARM or resolution",
        )
        self._require_fault_target(phases, operation, armed.before)

    def verify_app(self, docs: dict, record: dict, inner: dict) -> dict:
        if "peer_hold_error" in record:
            raise ValueError("failed peer evidence cannot support a pass")
        require_same_json(
            docs["driver/plan.json"], self._plan_document(), "managed scene plan"
        )
        require_same_json(
            inner["driver"], self._handoff_document(), "managed scene handoff"
        )
        if self._scene.kind in FAULT_KINDS:
            require_same_json(
                record["completed_handoffs"],
                [p.host for p in self._phases if p.host],
                "completed fault handoffs",
            )
        elif "peer_hold" in record or "completed_handoffs" in record:
            raise ValueError("unexpected fault witnesses")
        merged = docs[f"driver/scene-{_slug(self._scene.name)}.json"]
        for field, expected in {
            "schema_version": 1,
            "scope": self.record_scope,
            "run_id": self._run_id,
            "device": self._device,
            "app_id": self._app_id,
            "plan": self._scene.name,
            self.digest: self.artifact[self.digest],
            "status": "passed",
        }.items():
            require_same_json(merged[field], expected, f"merged scene {field}")
            require_same_json(record[field], expected, f"scene driver {field}")
        for key, value in self.artifact.items():
            require_same_json(record[key], value, f"scene driver {key}")
        receipt = merged["receipt"]
        steps = self._merged_steps()
        require_plan_receipt(
            receipt,
            driver=self.executor,
            run_id=self._run_id,
            scene=self._scene.name,
            steps=steps,
        )
        require_same_json(merged.get("failure"), None, "scene failure")
        require_shutdown_resources(receipt, self.executor)
        require_same_json(
            merged.get("resources"), receipt.get("resources"), "scene resources"
        )
        require_same_json(
            merged["projection"],
            decode_projection({"steps": steps}, receipt),
            "merged scene projection",
        )
        phases = self._split_phases(merged)
        for phase, row in zip(self._phases, record["phases"], strict=True):
            name = _slug(phase.name)
            relative = f"phase-{name}.json"
            require_same_json(row["name"], phase.name, "scene phase")
            require_same_json(row["host"], phase.host, "phase host")
            require_same_json(row["steps"], len(self._steps(phase)), "phase steps")
            require_same_json(row["result"], relative, "phase path")
            require_same_json(
                docs[f"driver/{relative}"], phases[phase.name], f"scene phase {name}"
            )
            require_same_json(
                docs[f"driver/receipt-{name}.json"],
                phases[phase.name]["receipt"],
                f"scene receipt {name}",
            )
        require_same_json(
            self._observations(phases), inner["observations"], "scene trace"
        )
        return phases


def verify_managed_scene(
    scene: SceneEvidence, plan: FixtureSession, docs: dict, result: dict, request: dict
) -> ManagedReplay:
    inner = docs["scan/result.json"]
    replay = ManagedReplay(scene, plan, request, inner["driver"]["fresh_install"])
    record = docs["driver/record.json"]
    phases = replay.verify_app(docs, record, inner)
    if scene.kind in FAULT_KINDS:
        replay.verify_peer(plan, record["peer_hold"], result["fixture_close"], phases)
    return replay


def verify_fault_scene(
    scene: SceneEvidence, plan: FixtureSession, docs: dict, result: dict, request: dict
) -> None:
    if scene.kind not in FAULT_KINDS:
        raise ValueError("expected a fault scene")
    verify_managed_scene(scene, plan, docs, result, request)
