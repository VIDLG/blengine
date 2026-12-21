"""Native Rust-fixture owner for the basic single-peer desktop radio scenes.

Each scene gets one pinned Rust owner and one fresh session. A successful closing snapshot is
passed to the next scene, so a batch never silently reuses an earlier opening state. Reconnect is
intentionally excluded: it has a separate multi-generation contract and remains reference-only.
"""

from __future__ import annotations

import argparse
import json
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
from tools.scenes import dashboard, plan_schema, receipts

SCENES = ("radio-connect", "radio-gatt", "radio-io", "radio-write-commit")


def _owner(
    *,
    inputs: Any,
    cli: Path,
    cli_pin: str,
    manifest: Path,
    manifest_pin: str,
    profile: Path,
    snapshot: str,
    command: str,
) -> NativeGattOwner:
    return NativeGattOwner(
        GattOwnerSpec(
            cli=cli,
            cli_sha256=cli_pin,
            manifest=manifest,
            manifest_sha256=manifest_pin,
            profile=profile,
            port=inputs.port,
            probe_serial=inputs.probe_serial,
            opening_snapshot=snapshot,
            seconds=60,
            command=command,
        )
    )


def _next_snapshot(close: object) -> str:
    if not isinstance(close, dict):
        raise NativeFixtureError("native basic scene has no closing inspection")
    snapshot = close.get("snapshot_sha256")
    if not isinstance(snapshot, str) or len(snapshot) != 64:
        raise NativeFixtureError("native basic scene close has no next idle snapshot")
    if close.get("idle") is not True or close.get("observation_enabled") is not False:
        raise NativeFixtureError("native basic scene did not close idle")
    return snapshot


def run_case(
    root: Path,
    scene: str,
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
) -> str:
    if scene not in SCENES:
        raise ValueError(f"unsupported native basic scene: {scene}")
    plan = json.loads((PROJECT_ROOT / "tests/scenes" / f"{scene}.json").read_bytes())
    problems = plan_schema.validate_plan(plan, lane=plan_schema.TAURI)
    if plan.get("scene") != scene or problems:
        raise ValueError(f"invalid native basic scene {scene}: {problems}")

    root.mkdir(parents=True, exist_ok=False)
    inputs = desktop_session.resolve_inputs(config, "a")
    session = desktop_session.mint(inputs, root=root, advertising_policy="persistent")
    plan["run_id"] = session.session_id
    plan["sequenced_handoffs"] = False
    write_document(root / "plan.json", plan)

    command = "serve-once" if scene == "radio-connect" else "gatt"
    owner = _owner(
        inputs=inputs,
        cli=cli,
        cli_pin=cli_pin,
        manifest=manifest,
        manifest_pin=manifest_pin,
        profile=profile,
        snapshot=snapshot,
        command=command,
    )
    try:
        owner.start()
        result = faults._run_host(root, binary, plan, browser=browser)
        dashboard.require_completion(
            plan, result, receipts.TAURI.driver_name, mode="dashboard"
        )
        close = (
            owner.observe_once(timeout=75)
            if command == "serve-once"
            else owner.finish(timeout=75)
        )
        write_document(root / "native-basic.json", {"scene": scene, "close": close})
        return _next_snapshot(close)
    except BaseException:
        write_document(
            root / "native-basic-debug.json",
            {
                "scene": scene,
                "lines": [{"kind": k, "line": v} for k, v in owner.raw_lines],
            },
        )
        raise
    finally:
        owner.close()


def run_batch(
    root: Path,
    binary: Path,
    *,
    browser: bool,
    scenes: tuple[str, ...],
    cli: Path,
    cli_pin: str,
    manifest: Path,
    manifest_pin: str,
    profile: Path,
    snapshot: str,
    config: Path,
) -> None:
    snapshots: list[dict[str, str]] = []
    current = snapshot
    for scene in scenes:
        current = run_case(
            root / scene,
            scene,
            binary,
            browser=browser,
            cli=cli,
            cli_pin=cli_pin,
            manifest=manifest,
            manifest_pin=manifest_pin,
            profile=profile,
            snapshot=current,
            config=config,
        )
        snapshots.append({"scene": scene, "closing_snapshot_sha256": current})
    write_document(root / "native-basic-batch.json", {"scenes": snapshots})
    print(f"native basic scenes passed: {','.join(scenes)}", flush=True)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    engine = parser.add_mutually_exclusive_group(required=True)
    engine.add_argument("--window", type=Path)
    engine.add_argument("--daemon", type=Path)
    parser.add_argument("--scene", choices=SCENES, action="append")
    parser.add_argument("--native-cli", type=Path, required=True)
    parser.add_argument("--native-cli-sha256", required=True)
    parser.add_argument("--native-manifest", type=Path, required=True)
    parser.add_argument("--native-manifest-sha256", required=True)
    parser.add_argument("--native-profile", type=Path, required=True)
    parser.add_argument("--native-snapshot", required=True)
    parser.add_argument("--config", type=Path, default=LOCAL_CONFIG_PATH)
    args = parser.parse_args(argv)
    scenes = tuple(args.scene or SCENES)
    if len(set(scenes)) != len(scenes):
        parser.error("duplicate --scene")
    for name in ("native_cli", "native_manifest", "native_profile"):
        path = getattr(args, name)
        if not path.is_absolute():
            setattr(args, name, (PROJECT_ROOT / path).resolve())
    root = PROJECT_ROOT / ".work/desktop-radio" / f"native-basic-{uuid.uuid4()}"
    run_batch(
        root,
        (args.window or args.daemon).resolve(strict=True),
        browser=args.daemon is not None,
        scenes=scenes,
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
