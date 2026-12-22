"""Workbench Dashboard plans and receipt checks for managed physical probes."""

from __future__ import annotations

import json
from os.path import commonprefix
from pathlib import Path
from typing import Any

from tests.peripherals.nrf52840.fixture_profile import ProfileView, load_slot_profile
from tools.rf import android_session, targets
from tools.rf.receipt import require_receipt, require_shutdown_resources
from tools.scenes import dashboard, receipts

TESTS = Path(__file__).resolve().parents[2] / "tests"
SCENES = TESTS / "scenes"
ANDROID_APP = (
    android_session.DEFAULT_TAURI_APP_ID,
    android_session.DEFAULT_TAURI_ACTIVITY,
)


def ios_app_id() -> str:
    conf = TESTS / "consumers/tauri-bleng/tauri.conf.json"
    return json.loads(conf.read_bytes())["identifier"]


def _handoff(action: str) -> dict[str, Any]:
    return {"op": "handoff", "action": action, "timeout_ms": 20000}


def build_plan(
    probe: str, run_id: str, profiles: dict[str, ProfileView] | None = None
) -> dict[str, Any]:
    plan, _ = _plan_and_target(probe, run_id, profiles)
    return plan


def _plan_and_target(
    probe: str, run_id: str, profiles: dict[str, ProfileView] | None
) -> tuple[dict[str, Any], dict[str, str]]:
    if not isinstance(run_id, str) or not run_id.strip():
        raise ValueError("Dashboard probe requires a run_id")
    slots = ("a",) if probe == "permission" else ("a", "b")
    if profiles is None:
        profiles = {slot: load_slot_profile(slot) for slot in slots}
    if profiles.keys() != set(slots):
        raise ValueError(f"wrong fixture slots for {probe}")
    target = targets.probe_target(profiles["a"], profiles.get("b"))
    plan = json.loads((SCENES / "radio-two-links.json").read_bytes())
    steps = plan["steps"]
    payload = bytes.fromhex(target["expectedHex"])
    names = dashboard.validate_pair(
        plan,
        name_a=target["nameA"],
        name_b=target.get("nameB"),
        discovery_uuid=profiles["b"].characteristic_for_role("read-write").uuid
        if "b" in profiles
        else None,
        read_uuid=target["readUuid"],
        payload=payload,
    )
    if probe == "permission":
        plan = json.loads((SCENES / "radio-gatt.json").read_bytes())
        steps = plan["steps"]
        (read,) = dashboard.read_taps(
            steps, target["readUuid"], payload, ("read_only",)
        )
        prefix = steps[: steps.index(read)]
        # Narrow the generic single-link scene to the frozen A before any scan.
        (advertisement,) = [s for s in prefix if s.get("id") == "advertisement"]
        (connect,) = [s for s in prefix if s.get("text") == "Connect"]
        if (
            plan.get("scene") != "radio-gatt"
            or advertisement.get("op") != "wait"
            or not advertisement.get("contains")
            or advertisement["contains"] != commonprefix(names)
            or connect != dashboard.connect(advertisement["contains"])
        ):
            raise ValueError("mismatched Dashboard GATT scan and connect selectors")
        advertisement["contains"] = connect["within_text"] = target["nameA"]
        plan.update(
            scene="android-connected-permission-probe",
            steps=[*prefix, _handoff("hold-arm"), read, _handoff("hold-verify")],
        )
    elif probe == "overlap":
        plan["scene"] = "dual-att-progress"
        switch = steps.index({"op": "tap", "id": "connection-tab"})
        value = next(i for i, s in enumerate(steps) if s.get("as") == "first_value")
        leave = steps.index({"op": "tap", "text": "Disconnect"})
        survivor = next(
            i for i, s in enumerate(steps) if s.get("as") == "surviving_link"
        )
        first, second = (i for i, s in enumerate(steps) if s.get("text") == "Read")
        if not (switch < first < value < leave < survivor and second == survivor + 1):
            raise ValueError("unexpected Dashboard two-link read order")
        # Move the B read, never retry it after releasing the ticket.
        second_read = steps.pop(second)
        steps.insert(leave, _handoff("hold-release"))
        steps[switch:switch] = [
            _handoff("hold-arm"),
            second_read,
            _handoff("hold-verify"),
        ]
    elif probe != "pair":
        raise ValueError(f"unknown probe {probe}")
    return dict(plan, run_id=run_id, sequenced_handoffs=True), target


def require_completion(
    plan: dict[str, Any], receipt: dict[str, Any], driver: str, *, mode: str
) -> None:
    require_receipt(receipt, driver=driver, steps=len(plan["steps"]))
    require_shutdown_resources(receipt, driver)
    dashboard.require_completion(plan, receipt, driver, mode=mode)


def verify_pair(
    plan: dict[str, Any],
    receipt: dict[str, Any],
    driver: str = receipts.TAURI.driver_name,
    profiles: dict[str, ProfileView] | None = None,
) -> None:
    probe = "overlap" if plan.get("scene") == "dual-att-progress" else "pair"
    run_id = plan.get("run_id")
    if not isinstance(run_id, str) or not run_id.strip():
        raise RuntimeError("invalid Dashboard pair run_id")
    expected_plan, target = _plan_and_target(probe, run_id, profiles)
    if plan.get("sequenced_handoffs") is not True or plan != expected_plan:
        raise RuntimeError("invalid Dashboard pair plan")
    require_receipt(receipt, driver=driver, steps=len(plan["steps"]))
    require_shutdown_resources(receipt, driver)
    dashboard.verify_pair(
        plan, receipt, driver, target["readUuid"], bytes.fromhex(target["expectedHex"])
    )
