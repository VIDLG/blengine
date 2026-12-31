"""Synthetic nrfix-gatt-v1 events and matching App witnesses for managed fault scenes."""

from __future__ import annotations

from unittest.mock import Mock

from tests.peripherals.nrf52840.fixture_profile import load_slot_profile
from tests.peripherals.nrf52840.native_readiness import REQUIRED_HANDLES
from tools.rf import evidence, targets
from tools.rf.plans import CCC_BITS, plans
from tools.rf.receipt import decode_projection, merge_phases
from tools.scenes import receipts
from tools.tests.support.scene_semantics_harness import (
    _cancellation_ledger,
    _cancellation_projection,
    _ccc_disable_ledger,
    _ccc_disable_projection,
    _ccc_enable_ledger,
    _ccc_enable_projection,
    _dispatch_ledger,
    _parked_ledger,
    _write_reject_ledger,
    _write_reject_projection,
)

GENERATION = 23
DATABASE_EPOCH = 4
CONNECTION = 7


def handles() -> dict[str, int]:
    # Deliberately nonconsecutive: CCCD != value handle + 1.
    return {name: index * 5 for index, name in enumerate(REQUIRED_HANDLES, start=7)}


def fault_trace(
    scene: evidence.SceneEvidence, slot: str = "b", *, generation: int = GENERATION
) -> tuple[dict, dict]:
    sub, gatt, _, _ = targets.derive_profile_targets(load_slot_profile(slot), scene)
    op, role, decision = evidence.FAULT_SPECS[scene.kind]
    if op == "ccc":
        assert sub is not None
        target = {"uuid": sub["uuid"], "mode": sub["mode"]}
        requested = (
            CCC_BITS[sub["mode"]] if scene.kind == "ccc-enable-reject" else bytes(2)
        )
    else:
        assert gatt is not None
        target = gatt
        requested = gatt.get("write", "").encode("ascii")
    link = {"generation": generation, "conn_id": CONNECTION}
    key = role.replace("-", "_") + ("_ccc" if op == "ccc" else "")
    return target, {
        "operation": op,
        "role": role,
        "decision": decision,
        "seq": 1,
        "target_uuid": target["uuid"],
        "requested_hex": requested.hex(),
        "value_capture": "length-only",
        "connected": {"event": "peer-connected", **link, "timestamp_us": 10},
        "arm_ack": {"event": "ack", "op": "arm-fault"},
        "resolve_ack": {"event": "ack", "op": "resolve-fault"},
        "held": {
            "event": "fault-held",
            **link,
            "timestamp_us": 20,
            "seq": 1,
            "operation": op,
            "handle": handles()[key],
            "value_len": len(requested),
        },
        "terminal": {
            "event": "fault-completed",
            **link,
            "timestamp_us": 30,
            "seq": 1,
            "outcome": evidence.FAULT_OUTCOME_CODE[decision],
            "decision": decision,
            "att_code": evidence.REJECT_ATT_RESULT if decision == "reject" else 0,
        },
    }


def controller_for(trace: dict) -> Mock:
    controller = Mock(handles=handles(), generation=GENERATION, _started_at=None)
    controller.spec = Mock(persistent=False, seconds=120)
    controller.wait_connected.return_value = trace["connected"] | {
        "peer_hex": "private"
    }
    controller.arm_fault.return_value = trace["seq"], trace["arm_ack"]
    controller.wait_fault_held.return_value = trace["held"]
    controller.resolve_fault.return_value = trace["terminal"]
    controller.resolve_ack = trace["resolve_ack"]
    controller.publish.return_value = {"event": "ack", "op": "publish"}
    return controller


def _readings(scene, profile, target, *, delivered: bool) -> dict[str, str]:
    uuid = target["uuid"]
    initial = profile.characteristic_for_role(scene.characteristic_role).initial_value
    value = f"{uuid}: {evidence.render_gatt_value(initial)}"
    notification = evidence.render_gatt_value(profile.notification_value)
    if scene.kind == "cancellation":
        frames = _cancellation_projection()
        reads = {
            "queue::cancel": "operation/bleng.cancelled",
            "settle::completed-value": value,
            "settle::recovered-value": value,
            "settle::ledger": _cancellation_ledger(),
        }
    elif scene.kind == "write-reject":
        frames = _write_reject_projection()
        payload = target["write"].encode("ascii")
        reads = {
            "open::initial-value": value,
            "dispatch::ledger": _dispatch_ledger(),
            "settle::rejection": f"gatt/gatt: refused [apple/{evidence.REJECT_ATT_RESULT} ATT]",
            "settle::unchanged": value,
            "settle::recovered": f"{uuid}: wrote {len(payload)} bytes (withResponse)",
            "settle::stored": f"{uuid}: {evidence.render_gatt_value(payload)}",
            "settle::ledger": _write_reject_ledger(),
        }
    elif scene.kind == "ccc-enable-reject":
        frames = _ccc_enable_projection(target["mode"])
        reads = {
            "enable::ledger": _parked_ledger("notify-enable", "pending"),
            "collect::notify-value": notification,
            "collect::ledger": _ccc_enable_ledger(),
        }
    else:
        assert scene.kind == "ccc-disable-reject"
        frames = _ccc_disable_projection(delivered=delivered, mode=target["mode"])
        reads = {
            "value::notify-value": notification,
            "hold::ledger": _parked_ledger("notify-disable", "pending"),
            "probe::probe-value": notification,
            "probe::ledger": _ccc_disable_ledger(delivered=delivered),
        }
    frames["open"]["topology"]["gattTarget"] = uuid
    for phase, projection in frames.items():
        for name, frame in projection.items():
            reads[f"{phase}::{name}"] = ";".join(
                f"{key}={v}" for key, v in frame.items()
            )
    return reads


def app_witness(
    scene, document: dict, slot: str, *, delivered: bool = True
) -> tuple[dict, dict]:
    """Answer every real plan step; phase files are slices, not copies of the full run."""
    profile = load_slot_profile(slot)
    sub, gatt, service, name = targets.derive_profile_targets(profile, scene)
    local = plans(
        attach=True,
        scene=scene.name,
        expected_local_name=name,
        service_filter=profile.service_uuid,
        subscription=sub,
        gatt=gatt,
    )
    plan = merge_phases(
        evidence.phases_for(scene), lambda ph: local[f"{scene.name}.{ph.name}"]
    )
    values = _readings(scene, profile, sub or gatt, delivered=delivered)
    seen = f'exists label=name="{name}"; rssi=-50; connectable=true; services={profile.service_uuid}'
    if service:
        uuid, data = service
        if len(uuid) == 4:
            uuid = f"0000{uuid}-0000-1000-8000-00805f9b34fb"
        seen += f"; service={uuid}: {evidence.render_gatt_value(data)}"
    if profile.manufacturer_data:
        company, data = profile.manufacturer_data
        seen += f"; company={company}: {evidence.render_gatt_value(data)}"
    receipt = document["receipt"]
    tauri = receipt["driver"] == receipts.TAURI.driver
    if tauri:
        receipt["mode"] = "harness"
    for index, step in enumerate(plan.steps):
        op = step["op"]
        observed = {}
        if op == "read":
            text = values[step["as"]]
            receipt["observations"][step["as"]] = text
            observed = {"text": text}
        elif op == "handoff":
            observed = (
                {"action": step["action"], "acknowledged": True}
                if tauri
                else {"handoff": step["action"]}
            )
        elif op == "setText":
            observed = {"typed": True if tauri else step["id"], "value": step["text"]}
        elif op == "tapUntil":
            observed = {"scan-latest": seen}
        elif op == "waitAny":
            observed = {"waitAny": "0" if delivered else "1"}
        receipt["steps"].append(
            {"index": index, "op": op, "step": step, "ok": True, "observed": observed}
        )
    document["projection"] = decode_projection({"steps": plan.steps}, receipt)
    return document, plan.split(document)


def fault_actions(
    scene: evidence.SceneEvidence, target: dict, slot: str = "b"
) -> list[dict]:
    actions = []
    for phase in evidence.phases_for(scene):
        if phase.host is None:
            continue
        action = {"action": phase.host, "conn_id": CONNECTION}
        if phase.host == "publish":
            action.update(
                event={"event": "ack", "op": "publish"},
                role=scene.characteristic_role,
                mode="indicate" if target["mode"] == "indication" else "notify",
                value_hex=load_slot_profile(slot).notification_value.hex(),
            )
        else:
            action["seq"] = 1
        actions.append(action)
    return actions
