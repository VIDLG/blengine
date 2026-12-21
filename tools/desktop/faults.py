"""Run Apple desktop rejection scenes or one coordinated window scene on DK-A."""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import time
import uuid
from builtins import BaseExceptionGroup
from pathlib import Path

from nrfix import profile
from nrfix.btp.fault import (
    REJECT_ATT_RESULT,
    valid_reject_att_error,
)
from nrfix.fixture import session as fixture_session

from tests.peripherals.nrf52840 import (
    desktop_ccc_fault,
    desktop_fault,
    desktop_session,
    multi_fixture,
)
from tools.io import host_command
from tools.local_config import LOCAL_CONFIG_PATH, PROJECT_ROOT
from tools.scenes import dashboard, handoffs, plan_schema, receipts

REJECTIONS = (desktop_fault.MODE, *desktop_ccc_fault.CASES)
WINDOW_SCENES = {
    "passive-disconnect": "radio-recovery",
    "indication": "radio-indication",
}


def _run_host(
    root: Path, binary: Path, plan: dashboard.Document, *, browser: bool
) -> dashboard.Document:
    plan_path = root / "plan.json"
    output = root / "receipt.json"
    directory = str(root / "coordination" / "dk_a")
    env = {**os.environ, "BLENG_DESKTOP_BACKEND": "apple"}
    if browser:
        cwd = PROJECT_ROOT / "tests/consumers/desktop"
        command = ["pnpm", "run", "test", "-g", f"scene {plan['scene']}$"]
        env.update(
            BLENG_DESKTOP_BIN=str(binary),
            BLENG_DESKTOP_SCENES="radio",
            BLENG_RADIO_COORDINATION=directory,
            BLENG_DESKTOP_SCENE_RECEIPT=str(output),
            BLENG_DESKTOP_SCENE_RUN_ID=plan["run_id"],
        )
    else:
        cwd = PROJECT_ROOT
        command = [str(binary), "--scene", str(plan_path), "--scene-out", str(output)]
        env["BLENG_SCENE_COORDINATION"] = directory
    process = host_command.start(command, cwd=cwd, env=env)
    try:
        log, _ = process.communicate(timeout=150)
    except BaseException as primary:
        try:
            host_command.stop(process)
        except BaseException as cleanup:  # noqa: BLE001 - preserve interrupted host cleanup
            raise BaseExceptionGroup(
                "scene and host cleanup failed", [primary, cleanup]
            ) from None
        if isinstance(primary, subprocess.TimeoutExpired):
            (root / "host.log").write_bytes(primary.output or b"")
        raise
    (root / "host.log").write_bytes(log)
    if process.returncode:
        raise RuntimeError(
            f"scene host exited {process.returncode}, see {root / 'host.log'}"
        )
    result = json.loads(output.read_bytes())
    if browser:
        if (
            result.get("plan") != plan
            or result["receipt"].get("scene") != plan["scene"]
            or result["receipt"].get("run_id") != plan["run_id"]
        ):
            raise RuntimeError("browser ran a different fault scene")
    else:
        dashboard.require_completion(
            plan, result, receipts.TAURI.driver_name, mode="dashboard"
        )
    return result


def _validate_subscription(
    plan: dashboard.Document,
    frozen: profile.ProfilePlan,
    *,
    recovery: bool,
    value_role: str | None = None,
) -> None:
    steps = plan["steps"]
    target_role = "updates" if recovery else (value_role or "indications")
    if target_role not in ("updates", "indications"):
        raise ValueError(f"unsupported subscription role: {target_role}")
    target = frozen.characteristic_for_role(target_role)
    selector = target.uuid.split("-")[0]
    controls = ("Subscribe",) if recovery else ("Subscribe", "Unsubscribe")
    value = dashboard.display_value(frozen.notification_value)
    delivery = (
        f"{target.uuid} read notify indicate {value}"
        if target_role == "updates"
        else value
    )
    if (
        not frozen.notification_value
        or not any(
            s["op"] == "wait"
            and s.get("id") == "characteristic"
            and s.get("contains") == delivery
            for s in steps
        )
        or [s for s in steps if s.get("text") == "Connect"]
        != [dashboard.connect(frozen.local_name)] * (2 if recovery else 1)
        or [s for s in steps if s.get("text") in ("Subscribe", "Unsubscribe")]
        != [dashboard.tap(text, "characteristic", selector) for text in controls]
    ):
        raise ValueError("unexpected DK-A subscription selectors")
    if recovery:
        read = frozen.characteristic_for_role("read-only")
        dashboard.read_taps(steps, read.uuid, read.initial_value, ("recovered_value",))


def _verify_recovery(seen: dashboard.Document, frozen: profile.ProfilePlan) -> None:
    link = re.compile(r"connection (0|[1-9][0-9]*)")
    first = link.fullmatch(seen["first_link"])
    second = link.fullmatch(seen["second_link"])
    lost = re.search(r"link ended \(unrequested\): (\d+)\b", seen["lost"])
    if not first or not lost or lost[1] != first[1]:
        raise RuntimeError("unrequested end must identify the first link")
    if (
        not second
        or second[1] == first[1]
        or seen["readback_link"] != seen["second_link"]
        or not seen["disconnected"].endswith(f"disconnected: {second[1]}")
        or seen["ends"] != "2"
    ):
        raise RuntimeError("expected a new link through readback and disconnect")
    read = frozen.characteristic_for_role("read-only")
    dashboard.require_read_only(seen, "before_read", read.uuid, None)
    dashboard.require_read_only(seen, "recovered_value", read.uuid, read.initial_value)


def _verify_subscription(
    receipt: dashboard.Document,
    frozen: profile.ProfilePlan,
    *,
    recovery: bool,
    value_role: str | None = None,
) -> None:
    seen = receipts.observations(receipt)
    if not seen:
        raise RuntimeError("missing Dashboard observations")
    rows = {
        record["step"]["as"]: dashboard.require_read(record, seen)
        for record in receipt["steps"]
        if record["op"] == "read"
    }
    target_role = "updates" if recovery else (value_role or "indications")
    if target_role not in ("updates", "indications"):
        raise ValueError(f"unsupported subscription role: {target_role}")
    label = "notification" if target_role == "updates" else "indication"
    target = frozen.characteristic_for_role(target_role)
    properties = "read notify indicate" if target_role == "updates" else "read indicate"
    value = dashboard.display_value(frozen.notification_value)
    # Dashboard textContent appends the controls and any nested descriptor rows.
    row = seen[label].partition("descriptor ")[0].removesuffix("ReadUnsubscribe")
    if row != f"char {target.uuid} {properties} {value}" or [
        text for text in rows[label] if f" {value}" in text
    ] != [seen[label]]:
        raise RuntimeError(f"expected {label} only on {target.uuid}")
    if recovery:
        # Tauri consumes the acknowledgement file. Its step receipt retains
        # whether the fixture actually released the reconnect barrier.
        resumes = [
            step.get("observed")
            for step in receipt["steps"]
            if step["op"] == "handoff"
            and step["step"]["action"] == handoffs.Marker.RESUME
        ]
        if (
            len(resumes) != 1
            or not isinstance(resumes[0], dict)
            or resumes[0].get("action") != handoffs.Marker.RESUME
            or resumes[0].get("acknowledged") is not True
        ):
            raise RuntimeError("missing acknowledgement of advertising resume")
        _verify_recovery(seen, frozen)


def _verify_markers(
    directory: Path,
    run_id: str,
    fixture: multi_fixture.MultiFixtureController,
    *,
    recovery: bool,
) -> None:
    final = (
        handoffs.Marker.CONNECTED if recovery else handoffs.Marker.SUBSCRIPTION_DISABLED
    )
    actions = [handoffs.Marker.SUBSCRIPTION_ENABLED, final]
    if recovery:
        actions.append(handoffs.Marker.RESUME)
    for action in actions:
        path = directory / action
        try:
            payload = json.loads(path.read_bytes())
        except (OSError, ValueError) as error:
            raise RuntimeError(f"missing or invalid DK-A handoff: {action}") from error
        if payload != {"run_id": run_id}:
            raise RuntimeError(f"mismatched DK-A handoff: {action}")
    markers = (
        ("fault-triggered", "recovery-ready")
        if recovery
        else ("post-disable-triggered",)
    )
    # Indication disable is one-way. The window can exit before the peer polls it.
    deadline = time.monotonic() + 5
    for marker in ("value-applied", *markers):
        path = directory / marker
        while not path.is_file() or not path.stat().st_size:
            fixture.check_health()
            if time.monotonic() >= deadline:
                raise RuntimeError(f"missing DK-A marker: {marker}")
            time.sleep(0.05)
        if path.read_bytes() != b"ready\n":
            raise RuntimeError(f"invalid DK-A marker: {marker}")


def _stop_fixture(fixture: multi_fixture.MultiFixtureController) -> None:
    owned = fixture.owned
    fixture.stop()
    for peer in owned:
        if peer.process.returncode != 0:
            raise RuntimeError(f"fixture exit failed, inspect {peer.log_path}")


def _require_rejection_code(
    result: dashboard.Document,
    status: dashboard.Document,
    *,
    browser: bool,
    expected: int,
) -> None:
    """A local RESOLVE request and the ATT failure seen by the Central are separate facts."""
    if (
        status.get("schema_version") != desktop_fault.RECEIPT_SCHEMA_VERSION
        or status.get("requested_att_error_code") != expected
    ):
        raise RuntimeError("missing or mismatched RESOLVE error code")
    observed = (
        result["receipt"].get("observations")
        if browser
        else receipts.observations(result)
    )
    failure = observed.get("failure") if isinstance(observed, dict) else None
    if not isinstance(failure, str) or re.findall(r"\batt (\d+)\b", failure) != [
        str(expected)
    ]:
        raise RuntimeError("Central ATT error does not match RESOLVE")


def run_case(
    root: Path,
    mode: str,
    binary: Path,
    *,
    browser: bool,
    write_error: int | None = None,
) -> None:
    if write_error is not None and (
        browser or mode != desktop_fault.MODE or not valid_reject_att_error(write_error)
    ):
        raise ValueError("an explicit ATT error requires the window write-reject scene")
    if mode in WINDOW_SCENES:
        if browser:
            raise ValueError(f"{mode} requires --window")
        scene = WINDOW_SCENES[mode]
    elif mode in REJECTIONS:
        scene = "radio-" + mode.removeprefix("desktop-")
    else:
        raise ValueError(f"unsupported desktop mode: {mode}")
    plan = json.loads((PROJECT_ROOT / "tests/scenes" / f"{scene}.json").read_bytes())
    problems = plan_schema.validate_plan(plan, lane=plan_schema.TAURI)
    if plan.get("scene") != scene or problems:
        raise ValueError(f"invalid fault scene {scene} {problems}")
    root.mkdir(parents=True, exist_ok=False)
    coordination = root / "coordination"
    directory = coordination / "dk_a"
    session = desktop_session.mint(
        desktop_session.resolve_inputs(LOCAL_CONFIG_PATH, "a"),
        root=root,
        advertising_policy="one-shot" if mode in WINDOW_SCENES else "persistent",
    )
    recovery = mode == "passive-disconnect"
    if mode in WINDOW_SCENES:
        frozen = session.profile_plan
        _validate_subscription(plan, frozen, recovery=recovery)
    elif mode == desktop_fault.MODE:
        (write,) = (step for step in plan["steps"] if step.get("op") == "type")
        request = write["text"].encode("utf-8")
        if write_error is not None:
            # Keep the reviewed plan intact. Only change the two expected ATT observations.
            selectors = [
                s
                for s in plan["steps"]
                if s.get("id") == "log-line"
                and s.get("contains") == f"att {REJECT_ATT_RESULT}"
            ]
            if [s["op"] for s in selectors] != ["wait", "read"] or selectors[-1][
                "as"
            ] != "failure":
                raise ValueError("write rejection plan lacks its ATT failure checks")
            for step in selectors:
                step["contains"] = f"att {write_error}"
        desktop_fault.write_control(
            directory, request=request, att_error_code=write_error
        )
        verify_peer = desktop_fault.verify_receipt
    else:
        request = desktop_ccc_fault.case(mode).request
        desktop_ccc_fault.write_control(directory, mode)
        verify_peer = desktop_ccc_fault.verify_receipt

    plan["run_id"] = session.session_id
    if not browser:
        plan["sequenced_handoffs"] = False
    (root / "plan.json").write_text(json.dumps(plan, indent=2) + "\n", encoding="utf-8")
    fixture = multi_fixture.MultiFixtureController(
        multi_fixture.load_devices(names=("dk_a",)),
        work_root=root,
        allow_single_device=True,
    )
    fixture.start(
        fixture_requests={"dk_a": session.request_path},
        coordination_root=coordination,
        coordination_mode=mode,
    )
    try:
        (peer,) = fixture.owned
        identity = (peer.pid, peer.pgid)
        fixture_session.verify_receipt(session, fixture_identity=identity)
        fixture.check_health()
        result = _run_host(root, binary, plan, browser=browser)
        fixture.check_health()
        fixture_session.verify_receipt(session, fixture_identity=identity)
        if mode in WINDOW_SCENES:
            _verify_subscription(result, frozen, recovery=recovery)
            _verify_markers(directory, session.session_id, fixture, recovery=recovery)
        else:
            status = verify_peer(directory)
            _require_rejection_code(
                result,
                status,
                browser=browser,
                expected=write_error if write_error is not None else REJECT_ATT_RESULT,
            )
            if (
                status["session_id"] != session.session_id
                or (status.get("fixture_pid"), status.get("fixture_pgid")) != identity
                or status.get("contract_sha256") != session.contract_sha256
                or status.get("profile_sha256") != session.profile_sha256
                or status["coordination_mode"] != mode
                or status["decision"] != "reject"
                or status["requested_hex"] != request.hex()
            ):
                raise RuntimeError(
                    "firmware refusal does not match the active scene and session"
                )
    except BaseException as primary:
        try:
            _stop_fixture(fixture)
        except BaseException as cleanup:  # noqa: BLE001 - preserve interrupted fixture cleanup
            raise BaseExceptionGroup(
                "scene and fixture cleanup failed", [primary, cleanup]
            ) from None
        raise
    _stop_fixture(fixture)
    print(f"{scene} passed ({len(plan['steps'])} steps), fixture stopped", flush=True)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    engine = parser.add_mutually_exclusive_group(required=True)
    engine.add_argument("--window", type=Path)
    engine.add_argument("--daemon", type=Path)
    single = parser.add_mutually_exclusive_group()
    single.add_argument("--mode", choices=WINDOW_SCENES, help="run one window scene")
    single.add_argument(
        "--write-error",
        type=lambda raw: int(raw, 0),
        help="run one explicit ATT write refusal",
    )
    args = parser.parse_args()
    if (args.mode or args.write_error is not None) and args.daemon:
        parser.error("single-scene selection requires --window")
    if args.write_error is not None and not valid_reject_att_error(args.write_error):
        parser.error("invalid ATT rejection code")
    binary = (args.window or args.daemon).resolve(strict=True)
    root = PROJECT_ROOT / ".work/desktop-radio" / f"faults-{uuid.uuid4()}"
    root.mkdir(parents=True, exist_ok=False)
    print(f"desktop fault evidence={root}", flush=True)
    if args.write_error is not None:
        run_case(
            root / desktop_fault.MODE,
            desktop_fault.MODE,
            binary,
            browser=False,
            write_error=args.write_error,
        )
        return
    for mode in (args.mode,) if args.mode else REJECTIONS:
        run_case(root / mode, mode, binary, browser=args.daemon is not None)


if __name__ == "__main__":
    main()
