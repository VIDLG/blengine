"""Drop only DK-A over BTP with both links open in the native macOS workbench."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import uuid
from pathlib import Path
from typing import Any

from nrfix import profile
from nrfix.fixture import session as fixture_session

from tests.peripherals.nrf52840 import desktop_session, multi_fixture
from tools.desktop import bundle_window
from tools.local_config import LOCAL_CONFIG_PATH, PROJECT_ROOT
from tools.scenes import dashboard, handoffs, plan_schema, receipts

UNREQUESTED = "link ended (unrequested):"


Profiles = tuple[profile.ProfilePlan, profile.ProfilePlan]


def _offline_profiles() -> Profiles:
    return profile.multifunction_profile("a"), profile.multifunction_profile("b")


def _validate_soak(soak_seconds: int) -> None:
    if type(soak_seconds) is not int or not 0 <= soak_seconds <= 300:
        raise ValueError("soak must be between 0 and 300 seconds")


def build_plan(
    run_id: str, soak_seconds: int, profiles: Profiles | None = None
) -> dict[str, Any]:
    if not isinstance(run_id, str) or not run_id.strip():
        raise ValueError("peer-loss requires a run_id")
    _validate_soak(soak_seconds)
    if profiles is None:
        profiles = _offline_profiles()
    a, b = profiles
    base = PROJECT_ROOT / "tests/scenes/radio-two-links.json"
    plan = json.loads(base.read_bytes())
    read = a.characteristic_for_role("read-only")
    if (
        not read.initial_value
        or read.properties != profile.PROPERTY_BITS["read"]
        or read != b.characteristic_for_role("read-only")
        or a.service_uuid == b.service_uuid
        or not a.notification_value
    ):
        raise ValueError(
            "peer-loss requires distinct peers with matching read-only targets"
        )
    dashboard.validate_pair(
        plan,
        name_a=a.local_name,
        name_b=b.local_name,
        discovery_uuid=b.characteristic_for_role("read-write").uuid,
        read_uuid=read.uuid,
        payload=read.initial_value,
    )
    plan.update(scene="radio-peer-loss", run_id=run_id, sequenced_handoffs=False)
    steps = plan["steps"]
    leave = steps.index({"op": "tap", "text": "Disconnect"})
    survivor = next(
        i for i, step in enumerate(steps) if step.get("as") == "surviving_link"
    )
    value = next(
        i for i, step in enumerate(steps) if step.get("as") == "surviving_value"
    )
    if not (leave < survivor < value and steps[survivor + 1].get("text") == "Read"):
        raise ValueError("expected B's first read after A leaves")

    # The fixture has a 240 s handshake deadline. Split the dwell across the drop,
    # keeping B's only read until after both windows of link-count checks.
    def dwell(test_id: str, count: int) -> list[dict[str, Any]]:
        checks = []
        for remaining in range(soak_seconds * 500, 0, -5000):
            checks.append({"op": "sleep", "ms": min(remaining, 5000)})
            checks.append(
                {"op": "wait", "id": test_id, "count": count, "timeout_ms": 1000}
            )
        return checks

    steps.insert(value + 1, {**steps[survivor], "as": "readback_link"})
    steps[survivor + 1 : survivor + 1] = [
        *dwell("connection", 1),
        {**steps[value], "as": "before_read"},
    ]
    steps[leave : leave + 1] = [
        *dwell("connection-tab", 2),
        {
            "op": "tap",
            "text": "Subscribe",
            "within": "characteristic",
            "within_text": a.characteristic_for_role("updates").uuid.split("-")[0],
        },
        {"op": "wait", "id": "log-line", "contains": "subscribed", "timeout_ms": 20000},
        {"op": "handoff", "action": handoffs.Marker.SUBSCRIPTION_ENABLED},
        {
            "op": "wait",
            "id": "log-line",
            "contains": f": {dashboard.display_value(a.notification_value)}",
            "timeout_ms": 20000,
        },
        {"op": "wait", "id": "connection-tab", "count": 2, "timeout_ms": 1000},
        {"op": "handoff", "action": handoffs.Marker.CONNECTED},
        {
            "op": "read",
            "id": "log-line",
            "contains": UNREQUESTED,
            "as": "lost",
            "timeout_ms": 30000,
        },
    ]
    errors = plan_schema.validate_plan(plan, lane=plan_schema.TAURI)
    if errors:
        raise ValueError("; ".join(errors))
    return plan


def verify(
    plan: dict[str, Any],
    receipt: dict[str, Any],
    coordination: Path,
    profiles: Profiles | None = None,
    *,
    soak_seconds: int | None = None,
) -> None:
    if profiles is None:
        profiles = _offline_profiles()
    run_id = plan.get("run_id")
    if (
        not isinstance(run_id, str)
        or not run_id.strip()
        or not isinstance(plan.get("steps"), list)
    ):
        raise RuntimeError("invalid peer-loss plan")
    if soak_seconds is None:
        # Offline plans carry the dwell as two equal windows of sleep steps.
        soak_seconds = (
            sum(s["ms"] for s in plan["steps"] if s.get("op") == "sleep") // 1000
        )
    if plan.get("sequenced_handoffs") is not False or plan != build_plan(
        run_id, soak_seconds, profiles
    ):
        raise RuntimeError("invalid peer-loss plan")
    failures = bundle_window.validate(receipt)
    if failures:
        raise RuntimeError("; ".join(failures))
    read = profiles[1].characteristic_for_role("read-only")
    seen = dashboard.verify_pair(
        plan, receipt, receipts.TAURI.driver_name, read.uuid, read.initial_value
    )
    for expected, step in zip(plan["steps"], receipt["steps"], strict=True):
        if expected["op"] == "sleep" and step["elapsed_ms"] < expected["ms"]:
            raise RuntimeError("shorter dwell than requested")
    if not isinstance(seen.get("lost"), str) or not seen["lost"]:
        raise RuntimeError("missing peer-loss observation")
    lost = re.search(r"link ended \(unrequested\): (\d+)\b", seen["lost"])
    if not lost or seen["first_link"] != f"connection {lost[1]}":
        raise RuntimeError("the unrequested end must identify A")
    if (
        not re.fullmatch(r"connection \d+", seen["second_link"])
        or seen.get("readback_link") != seen["second_link"]
    ):
        raise RuntimeError("B changed identity during readback")
    empty = f"char {read.uuid} read"
    if seen.get("before_read") not in (empty, empty + " Read"):
        raise RuntimeError(
            "expected B's empty read-only characteristic before the read"
        )

    for action in (handoffs.Marker.SUBSCRIPTION_ENABLED, handoffs.Marker.CONNECTED):
        if (
            json.loads((coordination / action).read_bytes()).get("run_id")
            != plan["run_id"]
        ):
            raise RuntimeError(f"DK-A handoff belongs to another run: {action}")
    for marker in ("value-applied", "fault-triggered", "recovery-ready"):
        path = coordination / marker
        if not path.is_file() or path.read_bytes() != b"ready\n":
            raise RuntimeError(f"missing or invalid DK-A marker: {marker}")


def run(window: Path, soak_seconds: int) -> None:
    _validate_soak(soak_seconds)
    run_id = str(uuid.uuid4())
    root = PROJECT_ROOT / ".work" / "desktop-radio" / f"peer-loss-{run_id}"
    root.mkdir(parents=True, exist_ok=False)
    print(f"peer-loss evidence={root}", flush=True)
    with window.open("rb") as binary:
        digest = hashlib.file_digest(binary, "sha256").hexdigest()
    sessions = {
        f"dk_{slot}": desktop_session.mint(
            desktop_session.resolve_inputs(LOCAL_CONFIG_PATH, slot),
            root=root,
            advertising_policy="persistent",
        )
        for slot in ("a", "b")
    }
    a, b = sessions["dk_a"], sessions["dk_b"]
    profiles = (a.profile_plan, b.profile_plan)
    plan = build_plan(run_id, soak_seconds, profiles)
    (root / "plan.json").write_text(json.dumps(plan, indent=2) + "\n", encoding="utf-8")
    pair = multi_fixture.MultiFixtureController(work_root=root)
    coordination = root / "coordination"
    try:
        pair.start(
            fixture_requests={name: s.request_path for name, s in sessions.items()},
            coordination_root=coordination,
            coordination_device="dk_a",
            coordination_mode="persistent-peer-loss",
        )
        owned = pair.owned

        def verify_receipts() -> None:
            for peer in owned:
                fixture_session.verify_receipt(
                    sessions[peer.config.name], fixture_identity=(peer.pid, peer.pgid)
                )

        verify_receipts()
        pair.check_health()
        subprocess.run(
            [
                window,
                "--scene",
                root / "plan.json",
                "--scene-out",
                root / "receipt.json",
            ],
            env={
                **os.environ,
                "BLENG_DESKTOP_BACKEND": "apple",
                "BLENG_SCENE_COORDINATION": str(coordination / "dk_a"),
            },
            check=True,
            timeout=soak_seconds + 150,
        )
        pair.check_health()
        verify_receipts()
        receipt = json.loads((root / "receipt.json").read_bytes())
        verify(
            plan, receipt, coordination / "dk_a", profiles, soak_seconds=soak_seconds
        )
    finally:
        pair.stop()
    if any(peer.process.returncode != 0 for peer in owned):
        raise RuntimeError("fixture exit failed, inspect the DK logs")
    fault_peer = coordination / "dk_a"
    close = json.loads((fault_peer / "close.json").read_bytes())
    if (
        close["session_id"] != sessions["dk_a"].session_id
        or close["resource_identity"] != sessions["dk_a"].resource_identity
        or close["advertising_inactive"] is not True
        or close["resources_closed"] is not True
    ):
        raise RuntimeError("unverified DK-A cleanup")
    result = {
        handoffs.Marker.RESUME: json.loads(
            (fault_peer / f"{handoffs.Marker.RESUME}.json").read_bytes()
        ),
        "run_id": run_id,
        "window_sha256": digest,
        "sessions": {name: s.session_id for name, s in sessions.items()},
        "soak_seconds": soak_seconds,
        "duration_ms": receipt["duration_ms"],
        "observations": receipt["observations"],
        "resources": receipt["resources"],
    }
    (root / "result.json").write_text(
        json.dumps(result, indent=2) + "\n", encoding="utf-8"
    )
    print(
        f"peer-loss passed: {receipt['observations']['readback_link']} survived, both fixtures stopped"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--window", type=Path, required=True)
    parser.add_argument("--soak-seconds", type=int, default=0)
    args = parser.parse_args()
    run(args.window, args.soak_seconds)
