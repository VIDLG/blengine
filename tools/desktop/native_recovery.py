"""Native Rust-fixture desktop passive-disconnect lane.

The Central scene remains the reviewed `radio-recovery` plan. The fixture side uses one explicit
Rust `end-link` owner for the first connection and a second `serve-once` owner after the resume
handoff. This deliberately does not use a second transport concurrently: the first owner exits
and its closing inspection is captured before the second owner is opened.
"""

from __future__ import annotations

import argparse
import json
import threading
import time
import uuid
from pathlib import Path
from typing import Any

from tests.peripherals.nrf52840 import desktop_session
from tools.desktop import faults
from tools.desktop.native_fixture import (
    GattOwnerSpec,
    NativeFixtureError,
    NativeGattOwner,
)
from tools.io.document import write_document
from tools.local_config import LOCAL_CONFIG_PATH, PROJECT_ROOT
from tools.scenes import handoffs, plan_schema


def _wait_file(path: Path, deadline: float) -> None:
    while not path.is_file():
        if time.monotonic() >= deadline:
            raise NativeFixtureError(f"native recovery marker deadline: {path.name}")
        time.sleep(0.05)


def _owner(spec: GattOwnerSpec, command: str) -> NativeGattOwner:
    return NativeGattOwner(spec.__class__(**(vars(spec) | {"command": command})))


def run_case(
    root: Path,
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
) -> None:
    if browser:
        raise ValueError("native desktop recovery requires the workbench --window lane")
    plan = json.loads((PROJECT_ROOT / "tests/scenes/radio-recovery.json").read_bytes())
    problems = plan_schema.validate_plan(plan, lane=plan_schema.TAURI)
    if problems:
        raise ValueError(f"invalid recovery scene {problems}")
    root.mkdir(parents=True, exist_ok=False)
    coordination = root / "coordination" / "dk_a"
    session = desktop_session.mint(
        desktop_session.resolve_inputs(config, "a"),
        root=root,
        advertising_policy="persistent",
    )
    plan["run_id"] = session.session_id
    plan["sequenced_handoffs"] = False
    write_document(root / "plan.json", plan)

    inputs = desktop_session.resolve_inputs(config, "a")
    common = {
        "cli": cli,
        "cli_sha256": cli_pin,
        "manifest": manifest,
        "manifest_sha256": manifest_pin,
        "profile": profile,
        "port": session.port,
        "probe_serial": inputs.probe_serial,
        "opening_snapshot": snapshot,
        "seconds": 60,
    }
    first = _owner(GattOwnerSpec(**common), "gatt")
    state: dict[str, Any] = {}
    first_done = threading.Event()
    resume_started = threading.Event()

    def first_owner() -> None:
        try:
            first.wait_connected(timeout=75)
            _wait_file(
                coordination / handoffs.Marker.SUBSCRIPTION_ENABLED,
                time.monotonic() + 120,
            )
            first.publish(
                "updates",
                session.profile_plan.notification_value,
                timeout=30,
            )
            (coordination / "value-applied").write_text("ready\n", encoding="ascii")
            state["first_connected"] = first._connected
            state["first_close"] = first.end_link_stream(
                approval_marker=coordination / handoffs.Marker.CONNECTED,
                timeout=75,
            )
        except BaseException as error:  # noqa: BLE001 - joined by owner
            state["first_error"] = error
        finally:
            first_done.set()

    def resumed_owner() -> None:
        try:
            _wait_file(coordination / handoffs.Marker.RESUME, time.monotonic() + 180)
            if not first_done.wait(timeout=30):
                raise NativeFixtureError("first native END_LINK owner did not finish")
            if "first_error" in state:
                raise state["first_error"]
            close = state.get("first_close")
            next_snapshot = (
                close.get("snapshot_sha256") if isinstance(close, dict) else None
            )
            if not isinstance(next_snapshot, str) or len(next_snapshot) != 64:
                raise NativeFixtureError("END_LINK close has no next idle snapshot")
            second = _owner(
                GattOwnerSpec(**(common | {"opening_snapshot": next_snapshot})),
                "serve-once",
            )
            state["second"] = second
            second.start()
            second.wait_event("advertising", timeout=30)
            ack = coordination / handoffs.applied(handoffs.Marker.RESUME)
            write_document(
                root / "resume-native.json", {"snapshot_sha256": next_snapshot}
            )
            ack.write_text("ready\n", encoding="ascii")
            state["second_close"] = second.finish_observation(timeout=75)
        except BaseException as error:  # noqa: BLE001 - joined by owner
            state["second_error"] = error
        finally:
            resume_started.set()

    first.start()
    first_thread = threading.Thread(
        target=first_owner, name="nrfix-desktop-end-link", daemon=True
    )
    second_thread = threading.Thread(
        target=resumed_owner, name="nrfix-desktop-resume", daemon=True
    )
    first_thread.start()
    second_thread.start()
    try:
        result = faults._run_host(root, binary, plan, browser=False)
        faults._verify_subscription(result, session.profile_plan, recovery=True)
        if not first_done.wait(timeout=30):
            raise NativeFixtureError("first native END_LINK owner did not finish")
        if not resume_started.wait(timeout=90):
            raise NativeFixtureError("second native recovery owner did not finish")
        for key in ("first_error", "second_error"):
            if key in state:
                raise state[key]
        if not isinstance(state.get("first_close"), dict) or not isinstance(
            state.get("second_close"), dict
        ):
            raise NativeFixtureError(
                "native recovery did not retain both closing inspections"
            )
        write_document(
            root / "native-recovery.json",
            {
                "first_connected": state["first_connected"],
                "first_close": state["first_close"],
                "second_close": state["second_close"],
            },
        )
    except BaseException:
        write_document(
            root / "native-recovery-debug.json",
            {
                "state": {
                    key: str(value)
                    for key, value in state.items()
                    if key.endswith(("_error", "_close"))
                },
                "first_lines": [
                    {"kind": kind, "line": line} for kind, line in first.raw_lines
                ],
            },
        )
        raise
    finally:
        first.close()
        second = state.get("second")
        if isinstance(second, NativeGattOwner):
            second.close()
    print("radio-recovery native passed", flush=True)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--window", type=Path, required=True)
    parser.add_argument("--native-cli", type=Path, required=True)
    parser.add_argument("--native-cli-sha256", required=True)
    parser.add_argument("--native-manifest", type=Path, required=True)
    parser.add_argument("--native-manifest-sha256", required=True)
    parser.add_argument("--native-profile", type=Path, required=True)
    parser.add_argument("--native-snapshot", required=True)
    parser.add_argument("--config", type=Path, default=LOCAL_CONFIG_PATH)
    args = parser.parse_args(argv)
    binary = args.window.resolve(strict=True)
    root = PROJECT_ROOT / ".work/desktop-radio" / f"native-recovery-{uuid.uuid4()}"
    paths = ("native-cli", "native-manifest", "native-profile")
    for name in paths:
        path = getattr(args, name.replace("-", "_"))
        if not path.is_absolute():
            setattr(args, name.replace("-", "_"), (PROJECT_ROOT / path).resolve())
    run_case(
        root,
        binary,
        browser=False,
        cli=args.native_cli,
        cli_pin=args.native_cli_sha256,
        manifest=args.native_manifest,
        manifest_pin=args.native_manifest_sha256,
        profile=args.native_profile,
        snapshot=args.native_snapshot,
        config=args.config,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
