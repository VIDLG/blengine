"""Shared RN and Flutter dual-link harness plans and evidence checks."""

from __future__ import annotations

from typing import Any

from tests.peripherals.nrf52840.fixture_profile import ProfileView, load_slot_profile
from tools.rf import targets
from tools.rf.plans import build_harness_plan
from tools.rf.receipt import require_receipt
from tools.scenes import receipts

Document = dict[str, Any]


def _phase(name: str) -> Document:
    return {"op": "dualProbe", "phase": name}


def _handoff(action: str) -> Document:
    return {"op": "handoff", "action": action, "timeout_ms": 20_000}


def build_plan(
    probe: str, run_id: str, profiles: dict[str, ProfileView] | None = None
) -> Document:
    if not isinstance(run_id, str) or not run_id.strip():
        raise ValueError("native probe requires a run_id")
    if probe not in ("pair", "overlap"):
        raise ValueError(f"unknown native probe {probe}")
    if profiles is None:
        profiles = {slot: load_slot_profile(slot) for slot in ("a", "b")}
    if profiles.keys() != {"a", "b"}:
        raise ValueError("dual probe requires both fixture profiles")
    target = targets.probe_target(profiles["a"], profiles["b"])
    overlap = probe == "overlap"
    steps = [{**_phase("open"), "target": target}]
    if overlap:
        steps.extend(
            [
                _handoff("hold-arm"),
                _phase("beginB"),
                _handoff("hold-verify"),
            ]
        )
    steps.append(_phase("readA"))
    if overlap:
        steps.extend([_handoff("hold-release"), _phase("finishB")])
    steps.extend([_phase("leaveA"), _phase("survivorB"), _phase("close")])
    return build_harness_plan(
        "dual-att-progress" if overlap else "dual-link-survival",
        steps,
        run_id=run_id,
        sequenced_handoffs=True,
    )


def verify_pair(
    plan: Document,
    receipt: Document,
    driver: str,
    profiles: dict[str, ProfileView] | None = None,
) -> None:
    probe = "overlap" if plan.get("scene") == "dual-att-progress" else "pair"
    run_id = plan.get("run_id")
    if not isinstance(run_id, str) or not run_id.strip():
        raise RuntimeError("invalid dual probe run_id")
    expected_plan = build_plan(probe, run_id, profiles)
    if plan.get("sequenced_handoffs") is not True or plan != expected_plan:
        raise RuntimeError("invalid dual probe plan")
    steps = expected_plan["steps"]
    expected_hex = steps[0]["target"]["expectedHex"]
    require_receipt(receipt, driver=driver, steps=len(steps))
    if (
        type(receipt.get("schema_version")) is not int
        or receipt["schema_version"] != receipts.SCHEMA_VERSION
        or receipt.get("run_id") != plan["run_id"]
        or receipt.get("scene") != plan["scene"]
        or receipt.get("verdict") != "passed"
        or receipt.get("failure") is not None
    ):
        raise RuntimeError("failed or mismatched dual probe receipt")

    a = b = ""
    for index, (step, record) in enumerate(zip(steps, receipt["steps"], strict=True)):
        if (
            not isinstance(record, dict)
            or type(record.get("index")) is not int
            or record["index"] != index
            or record.get("op") != step["op"]
            or record.get("step") != step
            or record.get("ok") is not True
            or record.get("failure") is not None
            or not isinstance(record.get("observed"), dict)
        ):
            raise RuntimeError(f"invalid dual probe step {index}")
        observed = record["observed"]
        if step["op"] == "handoff":
            if observed.get("handoff") != step["action"]:
                raise RuntimeError(f"wrong handoff at step {index}")
            continue

        phase = step["phase"]
        if observed.get("phase") != phase:
            raise RuntimeError(f"expected {phase} at step {index}")
        if phase == "open":
            a, b = observed.get("a"), observed.get("b")
            if not (
                isinstance(a, str)
                and isinstance(b, str)
                and a.strip()
                and b.strip()
                and a.strip() != b.strip()
            ):
                raise RuntimeError("expected distinct native links A and B")
        elif phase == "close":
            if observed.get("zero") is not True:
                raise RuntimeError("missing resource-zero shutdown proof")
        elif phase != "beginB":
            expected = a if phase in ("readA", "leaveA") else b
            if observed.get("link") != expected:
                raise RuntimeError(f"wrong native link at {phase}")
            if phase != "leaveA" and observed.get("hex") != expected_hex:
                raise RuntimeError(f"wrong read-only value at {phase}")
