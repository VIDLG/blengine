"""Explicit native Rust fixture lane for desktop write/CCC rejection scenes.

This is a first desktop migration slice. It reuses the reviewed Desktop Central scene plans and
receipt checks, but replaces the Python DirectFixture owner with one pinned ``nrfix gatt`` owner.
Peer-loss and passive-disconnect remain separate until their END_LINK/two-owner semantics are
ported; this module refuses those modes rather than silently falling back.
"""

from __future__ import annotations

import argparse
import json
import uuid
from pathlib import Path

from tests.peripherals.nrf52840 import desktop_ccc_fault, desktop_fault, desktop_session
from tools.desktop import faults
from tools.desktop.native_fixture import FaultRequest, GattOwnerSpec, NativeGattOwner
from tools.io.document import write_document
from tools.local_config import LOCAL_CONFIG_PATH, PROJECT_ROOT
from tools.scenes import handoffs, plan_schema

NATIVE_MODES = (desktop_fault.MODE, *desktop_ccc_fault.CASES)


def _fault_request(
    mode: str, session, plan: dict, *, att_error_code: int = 0x0E
) -> tuple[FaultRequest, int]:
    if mode == desktop_fault.MODE:
        write_step = next(step for step in plan["steps"] if step.get("op") == "type")
        requested = write_step["text"].encode("utf-8")
        before = session.profile_plan.characteristic_for_role(
            "read-write"
        ).initial_value
        return FaultRequest(
            "write", "read-write", before, requested, att_error_code=att_error_code
        ), att_error_code
    if att_error_code != 0x0E:
        raise ValueError("custom ATT error codes are only valid for write rejection")
    case = desktop_ccc_fault.case(mode)
    return FaultRequest("ccc", "updates", case.before, case.request), 0x0E


def _verify_terminal(terminal: dict, request: FaultRequest, expected_code: int) -> dict:
    receipt = terminal.get("receipt")
    if not isinstance(receipt, dict):
        raise TypeError("native fixture terminal has no receipt")
    if (
        receipt.get("operation") != request.operation
        or receipt.get("role") != request.role
        or receipt.get("outcome") != "rejected"
        or receipt.get("att_code") != expected_code
        or receipt.get("after") != request.before.hex()
    ):
        raise RuntimeError(
            "native fixture terminal does not prove the declared rejection"
        )
    return receipt


def run_case(
    root: Path,
    mode: str,
    binary: Path,
    *,
    browser: bool,
    cli: Path,
    cli_pin: str,
    manifest: Path,
    manifest_pin: str,
    profile: Path,
    snapshot: str,
    config: Path,
    att_error_code: int = 0x0E,
) -> None:
    if mode not in NATIVE_MODES:
        raise ValueError(f"native desktop fixture does not yet support {mode!r}")
    scene = "radio-" + mode.removeprefix("desktop-")
    plan = json.loads((PROJECT_ROOT / "tests/scenes" / f"{scene}.json").read_bytes())
    problems = plan_schema.validate_plan(plan, lane=plan_schema.TAURI)
    if plan.get("scene") != scene or problems:
        raise ValueError(f"invalid fault scene {scene} {problems}")

    root.mkdir(parents=True, exist_ok=False)
    coordination = root / "coordination" / "dk_a"
    session = desktop_session.mint(
        desktop_session.resolve_inputs(config, "a"),
        root=root,
        advertising_policy="persistent",
    )
    request, expected_code = _fault_request(
        mode, session, plan, att_error_code=att_error_code
    )
    if att_error_code != 0x0E and mode != desktop_fault.MODE:
        raise ValueError("custom ATT error codes are only valid for write rejection")
    request_marker = None
    ack_marker = None

    terminal_ack_marker = coordination / handoffs.applied(
        handoffs.Marker.FAULT_TERMINAL
    )
    if mode == "desktop-ccc-enable-reject":
        discover = next(
            index
            for index, step in enumerate(plan["steps"])
            if step.get("op") == "tap" and step.get("text") == "Discover GATT"
        )
        plan["steps"].insert(
            discover + 1,
            {"op": "handoff", "action": handoffs.Marker.FIXTURE_READY},
        )
        request_marker = coordination / handoffs.Marker.FIXTURE_READY
        ack_marker = coordination / handoffs.applied(handoffs.Marker.FIXTURE_READY)
    failure_read = next(
        index
        for index, step in enumerate(plan["steps"])
        if step.get("op") == "read" and step.get("as") == "failure"
    )
    plan["steps"].insert(
        failure_read + 1,
        {"op": "handoff", "action": handoffs.Marker.FAULT_TERMINAL},
    )
    if att_error_code != 0x0E and mode == desktop_fault.MODE:
        checks = [
            step
            for step in plan["steps"]
            if step.get("id") == "log-line" and step.get("contains") == "att 14"
        ]
        if [step["op"] for step in checks] != ["wait", "read"]:
            raise ValueError("write rejection plan lacks ATT failure checks")
        for step in checks:
            step["contains"] = f"att {att_error_code}"
    plan["run_id"] = session.session_id
    if not browser:
        plan["sequenced_handoffs"] = False
    write_document(root / "plan.json", plan)

    marker = (
        coordination / desktop_ccc_fault.case(mode).marker
        if mode in desktop_ccc_fault.CASES and desktop_ccc_fault.case(mode).marker
        else None
    )
    owner = NativeGattOwner(
        GattOwnerSpec(
            cli=cli,
            cli_sha256=cli_pin,
            manifest=manifest,
            manifest_sha256=manifest_pin,
            profile=profile,
            port=session.port,
            probe_serial=desktop_session.resolve_inputs(config, "a").probe_serial,
            opening_snapshot=snapshot,
        )
    )
    try:
        owner.start()
        owner.arm_after_connected(
            request,
            marker=marker,
            request_marker=request_marker,
            ack_marker=ack_marker,
            terminal_ack_marker=terminal_ack_marker,
        )
        result = faults._run_host(root, binary, plan, browser=browser)
        owner.join_fault(timeout=owner.spec.seconds + 10)
        terminal = owner.terminal
        if terminal is None:
            raise RuntimeError("native fixture did not publish a terminal")
        native_receipt = _verify_terminal(terminal, request, expected_code)
        write_document(
            coordination / "nrfix-native-terminal.json",
            {"event": terminal["event"], "receipt": native_receipt},
        )
        status = {"schema_version": 2, "requested_att_error_code": expected_code}
        faults._require_rejection_code(
            result, status, browser=browser, expected=expected_code
        )
        owner.finish(timeout=owner.spec.seconds + 10)
    except BaseException:
        write_document(
            root / "nrfix-native-events.json",
            {"lines": [{"kind": kind, "line": line} for kind, line in owner.raw_lines]},
        )
        raise
    finally:
        owner.close()
    print(
        f"{scene} native passed ({len(plan['steps'])} steps), fixture stopped",
        flush=True,
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    engine = parser.add_mutually_exclusive_group(required=True)
    engine.add_argument("--window", type=Path)
    engine.add_argument("--daemon", type=Path)
    parser.add_argument("--mode", choices=NATIVE_MODES)
    parser.add_argument("--native-cli", type=Path, required=True)
    parser.add_argument("--native-cli-sha256", required=True)
    parser.add_argument("--native-manifest", type=Path, required=True)
    parser.add_argument("--native-manifest-sha256", required=True)
    parser.add_argument("--native-profile", type=Path, required=True)
    parser.add_argument("--native-snapshot", required=True)
    parser.add_argument("--write-error", type=lambda raw: int(raw, 0), default=0x0E)
    parser.add_argument("--config", type=Path, default=LOCAL_CONFIG_PATH)
    args = parser.parse_args(argv)
    binary = (args.window or args.daemon).resolve(strict=True)
    if args.mode is None:
        modes = NATIVE_MODES
    else:
        modes = (args.mode,)
    if not 0x01 <= args.write_error <= 0xFF:
        parser.error("invalid ATT rejection code")
    if args.write_error != 0x0E and (args.mode not in (None, desktop_fault.MODE)):
        parser.error("custom ATT error codes are only valid for write rejection")
    if not args.native_cli.is_absolute():
        args.native_cli = (PROJECT_ROOT / args.native_cli).resolve()
    if not args.native_manifest.is_absolute():
        args.native_manifest = (PROJECT_ROOT / args.native_manifest).resolve()
    if not args.native_profile.is_absolute():
        args.native_profile = (PROJECT_ROOT / args.native_profile).resolve()
    root = PROJECT_ROOT / ".work/desktop-radio" / f"native-faults-{uuid.uuid4()}"
    print(f"desktop native fault evidence={root}", flush=True)
    for mode in modes:
        run_case(
            root / mode,
            mode,
            binary,
            browser=args.daemon is not None,
            cli=args.native_cli,
            cli_pin=args.native_cli_sha256,
            manifest=args.native_manifest,
            manifest_pin=args.native_manifest_sha256,
            profile=args.native_profile,
            snapshot=args.native_snapshot,
            config=args.config,
            att_error_code=args.write_error,
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
