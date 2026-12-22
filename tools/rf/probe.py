"""Single-protocol physical RF probes (`pair`, `overlap`, `permission`) over `nrfix gatt`.

Drives dual-DK probes (`pair`, `overlap`) and Android connected-permission revocation (`permission`)
against RN, Flutter, and Tauri mobile test hosts using canonical `NrfixGattController` and
`load_slot_profile`.
"""

from __future__ import annotations

import argparse
import time
import uuid
from collections.abc import Sequence
from pathlib import Path
from typing import Any

from tests.peripherals.nrf52840 import slot_config
from tests.peripherals.nrf52840.fixture_profile import load_slot_profile
from tests.peripherals.nrf52840.nrfix_controller import (
    FaultRequest,
    GattOwnerSpec,
    NrfixGattController,
    require_clean_close,
)
from tools.io.capture import publish_new_json
from tools.local_config import LOCAL_CONFIG_PATH, PROJECT_ROOT
from tools.platform.android import app_ipc as android_ipc
from tools.platform.android.permission_control import AndroidPermissionController
from tools.platform.ios import app_ipc as ios_ipc
from tools.rf import (
    android_session,
    ios_runner,
    probe_native,
    probe_permission,
    probe_tauri,
)
from tools.rf.inproc_driver import Surface
from tools.rf.native_codec import hex_digest
from tools.scenes import receipts

PROBES = ("pair", "overlap", "permission")


def _driver_name(surface: Surface, platform: str) -> str:
    if surface == "tauri":
        return receipts.TAURI.driver_name
    if surface == "flutter":
        return receipts.FLUTTER.driver_for(platform)
    return receipts.REACT_NATIVE.driver_for(platform)


def build_probe_plan(surface: Surface, probe: str, run_id: str) -> dict[str, Any]:
    """Build the Central-side probe plan derived from frozen profiles A (and B)."""
    if probe not in PROBES:
        raise ValueError(f"unsupported probe {probe!r}; expected one of {PROBES}")
    if surface == "tauri":
        return probe_tauri.build_plan(probe, run_id)
    if probe == "permission":
        raise ValueError("permission probe is supported on Tauri Android only")
    return probe_native.build_plan(probe, run_id)


def verify_probe_receipt(
    surface: Surface, platform: str, plan: dict[str, Any], receipt: dict[str, Any]
) -> None:
    driver = _driver_name(surface, platform)
    if surface == "tauri":
        probe_tauri.verify_pair(plan, receipt, driver)
    else:
        probe_native.verify_pair(plan, receipt, driver)


def _owner_spec(
    *,
    cli: Path,
    cli_pin: str,
    manifest: Path,
    manifest_pin: str,
    config: Path,
    slot: str,
) -> GattOwnerSpec:
    inputs = slot_config.resolve_inputs(config, slot)
    return GattOwnerSpec(
        cli=cli,
        cli_sha256=cli_pin,
        manifest=manifest,
        manifest_sha256=manifest_pin,
        port=inputs.port,
        probe_serial=inputs.probe_serial,
        seconds=180,
    )


def run_probe_cli(surface: Surface, platform: str, argv: Sequence[str]) -> int:
    parser = argparse.ArgumentParser(
        prog=f"python -m tools.rf probe --surface {surface} --platform {platform}",
        allow_abbrev=False,
    )
    parser.add_argument("--probe", choices=PROBES, required=True)
    parser.add_argument("--device", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--timeout", type=float, default=300.0)
    parser.add_argument("--authorize-install", action="store_true", required=True)
    parser.add_argument("--authorize-fixture-start", action="store_true", required=True)
    parser.add_argument(
        "--native-cli", nargs=2, required=True, metavar=("PATH", "SHA256")
    )
    parser.add_argument(
        "--manifest-a", nargs=2, required=True, metavar=("PATH", "SHA256")
    )
    parser.add_argument("--manifest-b", nargs=2, metavar=("PATH", "SHA256"))
    parser.add_argument("--config", type=Path, default=LOCAL_CONFIG_PATH)
    if platform == "ios":
        parser.add_argument("--app", type=Path, required=True)
        parser.add_argument("--app-tree-sha256", required=True)
        parser.add_argument("--team", required=True)
        parser.add_argument("--identity", required=True)
    else:
        parser.add_argument("--apk", type=Path, required=True)
        parser.add_argument("--apk-sha256", required=True)
        parser.add_argument("--app-id", required=True)
        parser.add_argument("--activity", required=True)
        parser.add_argument("--authorize-bluetooth-permissions", action="store_true")
        parser.add_argument("--use-root", action="store_true")
    args = parser.parse_args(argv)

    if args.probe in ("pair", "overlap") and not args.manifest_b:
        parser.error(f"--probe {args.probe} requires --manifest-b")
    if args.probe == "permission" and platform != "android":
        parser.error("--probe permission is Android-only")

    cli_path = Path(args.native_cli[0]).resolve()
    cli_pin = hex_digest(args.native_cli[1], "native-cli sha256")
    spec_a = _owner_spec(
        cli=cli_path,
        cli_pin=cli_pin,
        manifest=Path(args.manifest_a[0]).resolve(),
        manifest_pin=hex_digest(args.manifest_a[1], "manifest-a sha256"),
        config=args.config,
        slot="a",
    )
    spec_b = (
        _owner_spec(
            cli=cli_path,
            cli_pin=cli_pin,
            manifest=Path(args.manifest_b[0]).resolve(),
            manifest_pin=hex_digest(args.manifest_b[1], "manifest-b sha256"),
            config=args.config,
            slot="b",
        )
        if args.probe in ("pair", "overlap")
        else None
    )

    output = args.output.absolute()
    output.mkdir(parents=True, mode=0o700, exist_ok=False)
    run_id = str(uuid.uuid4())
    plan = build_probe_plan(surface, args.probe, run_id)
    publish_new_json(output / "plan.json", plan)

    if platform == "ios":
        app_path = args.app.resolve()
        app_id, executable = ios_runner._app_identity(app_path)
        session: ios_runner.IosSceneSession | android_session.AndroidSceneSession = (
            ios_runner.open_ios_session(
                device=args.device,
                app=app_path,
                app_tree_sha256=hex_digest(args.app_tree_sha256, "app_tree_sha256"),
                app_id=app_id,
                executable=executable,
                team=args.team,
                identity=args.identity,
                output_root=output,
                timeout=args.timeout,
                authorize_install=args.authorize_install,
                authorize_fixture_start=args.authorize_fixture_start,
                cwd=PROJECT_ROOT,
            )
        )
    else:
        session = android_session.open_android_session(
            device=args.device,
            app_id=args.app_id,
            activity=args.activity,
            apk=args.apk.resolve(),
            apk_sha256=hex_digest(args.apk_sha256, "apk_sha256"),
            output_root=output,
            timeout=args.timeout,
            authorize_install=args.authorize_install,
            authorize_fixture_start=args.authorize_fixture_start,
            authorize_bluetooth_permissions=args.authorize_bluetooth_permissions,
            use_root=args.use_root,
            cwd=PROJECT_ROOT,
            tauri_apk=surface == "tauri",
            flutter_apk=surface == "flutter",
        )

    owners = [NrfixGattController(spec_a)]
    if spec_b is not None:
        owners.append(NrfixGattController(spec_b))
    hold_seq: int | None = None
    hold_owner = owners[-1]

    def on_handoff(action: str) -> None:
        nonlocal hold_seq
        remaining = max(1.0, session.deadline - time.monotonic())
        if action == "hold-arm":
            hold_seq, _ = hold_owner.arm_fault(
                FaultRequest(
                    operation="read",
                    role="read-only",
                    decision="commit",
                    hold_ms=30_000,
                    defer=True,
                ),
                timeout=remaining,
            )
        elif action == "hold-verify":
            assert hold_seq is not None
            hold_owner.wait_fault_held(hold_seq, timeout=remaining)
            if args.probe == "permission":
                assert isinstance(session, android_session.AndroidSceneSession)
                identity = probe_permission.process_start(session, args.device, output)
                perm = AndroidPermissionController(args.device, session.app_id)
                probe_permission.revoke(perm, identity, session.deadline)
        elif action == "hold-release":
            assert hold_seq is not None
            hold_owner.resolve_fault(hold_seq, decision="commit", timeout=remaining)
        else:
            raise RuntimeError(f"unsupported probe handoff: {action!r}")

    try:
        for owner in owners:
            owner.start()
            owner.wait_advertising(timeout=30.0)
        try:
            if platform == "ios":
                assert isinstance(session, ios_runner.IosSceneSession)
                receipt = ios_ipc.run_scene(
                    args.device,
                    session.app_id,
                    plan,
                    output / "receipt.json",
                    timeout=max(10.0, session.deadline - time.monotonic()),
                    on_handoff=on_handoff,
                    launch=False,
                )
            else:
                assert isinstance(session, android_session.AndroidSceneSession)
                receipt = android_ipc.run_scene(
                    args.device,
                    session.app_id,
                    session.activity,
                    plan,
                    output / "receipt.json",
                    timeout=max(10.0, session.deadline - time.monotonic()),
                    on_handoff=on_handoff,
                    launch=False,
                )
        except probe_permission.PermissionExit:
            receipt = {"probe": "permission", "verdict": "passed"}
            publish_new_json(output / "receipt.json", receipt)
        if args.probe in ("pair", "overlap"):
            verify_probe_receipt(surface, platform, plan, receipt)
        closes = [
            require_clean_close(owner.finish(timeout=75.0), f"probe {args.probe}")
            for owner in owners
        ]
        publish_new_json(
            output / "probe-result.json",
            {
                "probe": args.probe,
                "surface": surface,
                "platform": platform,
                "run_id": run_id,
                "profiles": [
                    load_slot_profile("a").profile_id,
                    *(
                        [load_slot_profile("b").profile_id]
                        if spec_b is not None
                        else []
                    ),
                ],
                "closes": closes,
                "verdict": "passed",
            },
        )
    finally:
        for owner in owners:
            owner.close()
        if platform == "ios":
            assert isinstance(session, ios_runner.IosSceneSession)
            ios_runner.close_ios_session(session)
        else:
            assert isinstance(session, android_session.AndroidSceneSession)
            android_session.close_android_session(session)

    print(
        f"probe=passed name={args.probe} surface={surface} platform={platform} output={output}",
        flush=True,
    )
    return 0


__all__ = ["PROBES", "build_probe_plan", "run_probe_cli", "verify_probe_receipt"]
