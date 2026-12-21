"""Native Rust-fixture coordination for the desktop notification/indication scenes.

This is deliberately narrower than the legacy DirectFixture coordination path: one pinned Rust
`nrfix gatt` owner publishes the profile value after the host enables the selected subscription,
then acknowledges disable. It owns no second transport and no scene business logic.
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

MODES = ("indication", "notification")


def _mode_values(mode: str) -> tuple[str, str, str, str]:
    if mode == "indication":
        return "radio-indication", "indications", "indicate", "indication"
    if mode == "notification":
        return "radio-notification", "updates", "notify", "notification"
    raise ValueError(f"unsupported native subscription mode: {mode}")


def _wait_marker(path: Path, deadline: float, label: str) -> None:
    while not path.is_file():
        if time.monotonic() >= deadline:
            raise NativeFixtureError(f"native subscription marker deadline: {label}")
        time.sleep(0.05)


def _write_ready(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(path.name + ".tmp")
    temporary.write_text("ready\n", encoding="ascii")
    temporary.replace(path)


def _verify_markers(directory: Path, run_id: str, label: str) -> None:
    for marker in (
        handoffs.Marker.SUBSCRIPTION_ENABLED,
        handoffs.Marker.SUBSCRIPTION_DISABLED,
    ):
        document = json.loads((directory / marker).read_bytes())
        if document != {"run_id": run_id}:
            raise NativeFixtureError(f"native {label} handoff mismatch: {marker}")
    for marker in ("value-applied", "post-disable-triggered"):
        if (directory / marker).read_text(encoding="ascii") != "ready\n":
            raise NativeFixtureError(f"native {label} marker invalid: {marker}")


def run_case(
    root: Path,
    binary: Path,
    *,
    cli: Path,
    cli_pin: str,
    manifest: Path,
    manifest_pin: str,
    profile: Path,
    snapshot: str,
    config: Path,
    mode: str = "indication",
) -> None:
    scene, role, expect, label = _mode_values(mode)
    plan = json.loads((PROJECT_ROOT / "tests/scenes" / f"{scene}.json").read_bytes())
    problems = plan_schema.validate_plan(plan, lane=plan_schema.TAURI)
    if plan.get("scene") != scene or problems:
        raise ValueError(f"invalid {label} scene {problems}")

    root.mkdir(parents=True, exist_ok=False)
    coordination = root / "coordination" / "dk_a"
    session = desktop_session.mint(
        desktop_session.resolve_inputs(config, "a"),
        root=root,
        advertising_policy="one-shot",
    )
    faults._validate_subscription(
        plan, session.profile_plan, recovery=False, value_role=role
    )
    plan["run_id"] = session.session_id
    plan["sequenced_handoffs"] = False
    write_document(root / "plan.json", plan)

    inputs = desktop_session.resolve_inputs(config, "a")
    owner = NativeGattOwner(
        GattOwnerSpec(
            cli=cli,
            cli_sha256=cli_pin,
            manifest=manifest,
            manifest_sha256=manifest_pin,
            profile=profile,
            port=session.port,
            probe_serial=inputs.probe_serial,
            opening_snapshot=snapshot,
            command="gatt",
        )
    )
    state: dict[str, Any] = {}
    coordination.mkdir(parents=True, exist_ok=True)
    worker_done = threading.Event()

    def coordinate() -> None:
        try:
            owner.wait_connected(timeout=75)
            deadline = time.monotonic() + 120
            _wait_marker(
                coordination / handoffs.Marker.SUBSCRIPTION_ENABLED,
                deadline,
                "subscription enable",
            )
            publication = owner.publish(
                role,
                session.profile_plan.notification_value,
                expect=expect,
                timeout=75,
            )
            state["publication"] = publication
            _write_ready(coordination / "value-applied")
            _wait_marker(
                coordination / handoffs.Marker.SUBSCRIPTION_DISABLED,
                deadline,
                "subscription disable",
            )
            _write_ready(coordination / "post-disable-triggered")
        except BaseException as error:  # noqa: BLE001 - joined by owner
            state["error"] = error
        finally:
            worker_done.set()

    try:
        owner.start()
        thread = threading.Thread(
            target=coordinate, name="nrfix-desktop-indication", daemon=True
        )
        thread.start()
        result = faults._run_host(root, binary, plan, browser=False)
        if not worker_done.wait(timeout=30):
            raise NativeFixtureError("native indication coordinator did not finish")
        if "error" in state:
            raise state["error"]
        faults._verify_subscription(
            result, session.profile_plan, recovery=False, value_role=role
        )
        _verify_markers(coordination, session.session_id, label)
        owner.finish(timeout=75)
        write_document(
            root / f"native-{mode}.json",
            {"publication": state["publication"], "run_id": session.session_id},
        )
    except BaseException:
        write_document(
            root / f"native-{mode}-debug.json",
            {
                "state": {key: str(value) for key, value in state.items()},
                "lines": [
                    {"kind": kind, "line": line} for kind, line in owner.raw_lines
                ],
            },
        )
        raise
    finally:
        owner.close()
    print(f"{scene} native passed", flush=True)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--window", type=Path, required=True)
    parser.add_argument("--native-cli", type=Path, required=True)
    parser.add_argument("--native-cli-sha256", required=True)
    parser.add_argument("--native-manifest", type=Path, required=True)
    parser.add_argument("--native-manifest-sha256", required=True)
    parser.add_argument("--native-profile", type=Path, required=True)
    parser.add_argument("--native-snapshot", required=True)
    parser.add_argument("--mode", choices=MODES, default="indication")
    parser.add_argument("--config", type=Path, default=LOCAL_CONFIG_PATH)
    args = parser.parse_args(argv)
    paths = ("native_cli", "native_manifest", "native_profile")
    for name in paths:
        path = getattr(args, name)
        if not path.is_absolute():
            setattr(args, name, (PROJECT_ROOT / path).resolve())
    root = PROJECT_ROOT / ".work/desktop-radio" / f"native-{args.mode}-{uuid.uuid4()}"
    run_case(
        root,
        args.window.resolve(strict=True),
        cli=args.native_cli,
        cli_pin=args.native_cli_sha256,
        manifest=args.native_manifest,
        manifest_pin=args.native_manifest_sha256,
        profile=args.native_profile,
        snapshot=args.native_snapshot,
        config=args.config,
        mode=args.mode,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
