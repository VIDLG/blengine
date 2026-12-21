"""Native Rust-fixture orchestration for the two-peer desktop radio scenes."""

from __future__ import annotations

import argparse
import json
import uuid
from pathlib import Path

from nrfix import profile

from tests.peripherals.nrf52840 import desktop_session
from tools.desktop import faults
from tools.desktop.native_fixture import GattOwnerSpec, NativeGattOwner
from tools.io.document import write_document
from tools.local_config import LOCAL_CONFIG_PATH, PROJECT_ROOT
from tools.scenes import dashboard, plan_schema, receipts

SCENES = ("radio-two-links", "radio-two-peers")


def _spec(
    *,
    inputs,
    cli: Path,
    cli_pin: str,
    manifest: Path,
    manifest_pin: str,
    profile_bin: Path,
    snapshot: str,
    command: str,
) -> GattOwnerSpec:
    return GattOwnerSpec(
        cli=cli,
        cli_sha256=cli_pin,
        manifest=manifest,
        manifest_sha256=manifest_pin,
        profile=profile_bin,
        port=inputs.port,
        probe_serial=inputs.probe_serial,
        opening_snapshot=snapshot,
        seconds=60,
        command=command,
    )


def run_case(
    root: Path,
    scene: str,
    binary: Path,
    *,
    browser: bool,
    cli: Path,
    cli_pin: str,
    manifest_a: Path,
    manifest_a_pin: str,
    manifest_b: Path,
    manifest_b_pin: str,
    profile_a: Path,
    profile_b: Path,
    snapshot_a: str,
    snapshot_b: str,
    config: Path,
) -> None:
    if scene not in SCENES:
        raise ValueError(f"unsupported native two-peer scene: {scene}")
    plan = json.loads((PROJECT_ROOT / "tests/scenes" / f"{scene}.json").read_bytes())
    problems = plan_schema.validate_plan(plan, lane=plan_schema.TAURI)
    if problems:
        raise ValueError(f"invalid two-peer scene {problems}")
    root.mkdir(parents=True, exist_ok=False)
    plan["run_id"] = str(uuid.uuid4())
    write_document(root / "plan.json", plan)
    a = desktop_session.resolve_inputs(config, "a")
    b = desktop_session.resolve_inputs(config, "b")
    command = "gatt" if scene == "radio-two-links" else "serve-once"
    owners = [
        NativeGattOwner(
            _spec(
                inputs=a,
                cli=cli,
                cli_pin=cli_pin,
                manifest=manifest_a,
                manifest_pin=manifest_a_pin,
                profile_bin=profile_a,
                snapshot=snapshot_a,
                command=command,
            )
        ),
        NativeGattOwner(
            _spec(
                inputs=b,
                cli=cli,
                cli_pin=cli_pin,
                manifest=manifest_b,
                manifest_pin=manifest_b_pin,
                profile_bin=profile_b,
                snapshot=snapshot_b,
                command=command,
            )
        ),
    ]
    try:
        for owner in owners:
            owner.start()
        result = faults._run_host(root, binary, plan, browser=browser)
        dashboard.require_completion(
            plan, result, receipts.TAURI.driver_name, mode="dashboard"
        )
        if scene == "radio-two-links":
            read = profile.multifunction_profile("a").characteristic_for_role(
                "read-only"
            )
            dashboard.verify_pair(
                plan, result, receipts.TAURI.driver_name, read.uuid, read.initial_value
            )
            closes = [owner.finish(timeout=75) for owner in owners]
        else:
            closes = [owner.observe_once(timeout=75) for owner in owners]
        write_document(
            root / "native-two-peer.json", {"scene": scene, "closes": closes}
        )
    except BaseException:
        write_document(
            root / "native-two-peer-debug.json",
            {
                "scene": scene,
                "owners": [
                    {"lines": [{"kind": k, "line": v} for k, v in owner.raw_lines]}
                    for owner in owners
                ],
            },
        )
        raise
    finally:
        for owner in owners:
            owner.close()
    print(f"{scene} native passed", flush=True)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    engine = parser.add_mutually_exclusive_group(required=True)
    engine.add_argument("--window", type=Path)
    engine.add_argument("--daemon", type=Path)
    parser.add_argument("--scene", choices=SCENES, required=True)
    parser.add_argument("--native-cli", type=Path, required=True)
    parser.add_argument("--native-cli-sha256", required=True)
    parser.add_argument("--manifest-a", type=Path, required=True)
    parser.add_argument("--manifest-a-sha256", required=True)
    parser.add_argument("--manifest-b", type=Path, required=True)
    parser.add_argument("--manifest-b-sha256", required=True)
    parser.add_argument("--profile-a", type=Path, required=True)
    parser.add_argument("--profile-b", type=Path, required=True)
    parser.add_argument("--snapshot-a", required=True)
    parser.add_argument("--snapshot-b", required=True)
    parser.add_argument("--config", type=Path, default=LOCAL_CONFIG_PATH)
    args = parser.parse_args(argv)
    for name in (
        "native_cli",
        "manifest_a",
        "manifest_b",
        "profile_a",
        "profile_b",
    ):
        path = getattr(args, name)
        if not path.is_absolute():
            setattr(args, name, (PROJECT_ROOT / path).resolve())
    root = PROJECT_ROOT / ".work/desktop-radio" / f"native-{args.scene}-{uuid.uuid4()}"
    run_case(
        root,
        args.scene,
        (args.window or args.daemon).resolve(strict=True),
        browser=args.daemon is not None,
        cli=args.native_cli,
        cli_pin=args.native_cli_sha256,
        manifest_a=args.manifest_a,
        manifest_a_pin=args.manifest_a_sha256,
        manifest_b=args.manifest_b,
        manifest_b_pin=args.manifest_b_sha256,
        profile_a=args.profile_a,
        profile_b=args.profile_b,
        snapshot_a=args.snapshot_a,
        snapshot_b=args.snapshot_b,
        config=args.config,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
