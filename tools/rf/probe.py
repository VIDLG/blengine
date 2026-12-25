"""Single-protocol physical RF probes (`pair`, `overlap`, `permission`) over `nrfix gatt`.

Drives dual-DK probes (`pair`, `overlap`) and Android connected-permission revocation (`permission`)
against RN, Flutter, and Tauri mobile test hosts using canonical `NrfixGattController` and
`load_slot_profile`.
"""

from __future__ import annotations

import argparse
import math
import time
import uuid
from builtins import BaseExceptionGroup
from collections.abc import Sequence
from pathlib import Path
from typing import Any

from tests.peripherals.nrf52840 import slot_config
from tests.peripherals.nrf52840.fixture_profile import ProfileView, load_profile_view
from tests.peripherals.nrf52840.nrfix_controller import (
    FaultRequest,
    GattOwnerSpec,
    NrfixGattController,
    require_clean_close,
)
from tools.io.capture import publish_new_json
from tools.io.evidence_io import check_deadline
from tools.local_config import LOCAL_CONFIG_PATH, PROJECT_ROOT
from tools.platform.android import app_ipc as android_ipc
from tools.platform.android.candidate import PinnedCleanup
from tools.platform.android.permission_control import AndroidPermissionController
from tools.platform.ios import app_ipc as ios_ipc
from tools.platform.ios.device import canonical_physical_udid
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


def build_probe_plan(
    surface: Surface,
    probe: str,
    run_id: str,
    profiles: dict[str, ProfileView] | None = None,
) -> dict[str, Any]:
    """Build the Central-side probe plan derived from frozen profiles A (and B)."""
    if probe not in PROBES:
        raise ValueError(f"unsupported probe {probe!r}; expected one of {PROBES}")
    if surface == "tauri":
        return probe_tauri.build_plan(probe, run_id, profiles)
    if probe == "permission":
        raise ValueError("permission probe is supported on Tauri Android only")
    return probe_native.build_plan(probe, run_id, profiles)


def verify_probe_receipt(
    surface: Surface,
    platform: str,
    plan: dict[str, Any],
    receipt: dict[str, Any],
    profiles: dict[str, ProfileView] | None = None,
) -> None:
    driver = _driver_name(surface, platform)
    if surface == "tauri":
        probe_tauri.verify_pair(plan, receipt, driver, profiles)
    else:
        probe_native.verify_pair(plan, receipt, driver, profiles)


def _resolve_slot(
    *,
    cli: Path,
    cli_pin: str,
    manifest: Path,
    manifest_pin: str,
    config: Path,
    slot: str,
    seconds: int,
) -> tuple[GattOwnerSpec, ProfileView]:
    inputs = slot_config.resolve_inputs(config, slot)
    spec = GattOwnerSpec(
        cli=cli,
        cli_sha256=cli_pin,
        manifest=manifest,
        manifest_sha256=manifest_pin,
        port=inputs.port,
        probe_serial=inputs.probe_serial,
        seconds=seconds,
    )
    return spec, load_profile_view(inputs.profile)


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
    max_seconds = (
        ios_runner.MAX_TOTAL_SECONDS
        if platform == "ios"
        else android_session.MAX_TOTAL_SECONDS
    )
    if not (math.isfinite(args.timeout) and 0 < args.timeout <= max_seconds):
        parser.error(f"invalid --timeout (must be in (0, {max_seconds}])")

    cli_path = Path(args.native_cli[0]).absolute()
    cli_pin = hex_digest(args.native_cli[1], "native-cli sha256")
    lease_seconds = min(600, max(180, math.ceil(args.timeout) + 60))
    spec_a, profile_a = _resolve_slot(
        cli=cli_path,
        cli_pin=cli_pin,
        manifest=Path(args.manifest_a[0]).absolute(),
        manifest_pin=hex_digest(args.manifest_a[1], "manifest-a sha256"),
        config=args.config,
        slot="a",
        seconds=lease_seconds,
    )
    spec_a.validate()
    profiles: dict[str, ProfileView] = {"a": profile_a}
    spec_b: GattOwnerSpec | None = None
    if args.probe in ("pair", "overlap"):
        spec_b, profile_b = _resolve_slot(
            cli=cli_path,
            cli_pin=cli_pin,
            manifest=Path(args.manifest_b[0]).absolute(),
            manifest_pin=hex_digest(args.manifest_b[1], "manifest-b sha256"),
            config=args.config,
            slot="b",
            seconds=lease_seconds,
        )
        spec_b.validate()
        profiles["b"] = profile_b

    raw_output = args.output.absolute()
    if raw_output.is_symlink():
        raise ValueError(f"probe output must not be a symlink: {raw_output}")
    device = canonical_physical_udid(args.device) if platform == "ios" else args.device
    app_path: Path | None = None
    app_id = ""
    executable = ""
    app_tree_pin = ""
    apk_pin = ""
    if platform == "ios":
        app_path = args.app.absolute()
        if app_path.is_symlink():
            raise ValueError(f"iOS .app bundle must not be a symlink: {app_path}")
        app_tree_pin = hex_digest(args.app_tree_sha256, "app_tree_sha256")
        app_id, executable = ios_runner.app_identity(app_path)
    else:
        apk_pin = hex_digest(args.apk_sha256, "apk_sha256")

    run_id = str(uuid.uuid4())
    plan = build_probe_plan(surface, args.probe, run_id, profiles=profiles)

    output = raw_output.parent.resolve() / raw_output.name
    output.mkdir(parents=True, mode=0o700, exist_ok=False)
    publish_new_json(output / "plan.json", plan)

    owners: list[NrfixGattController] = []
    hold_seq: int | None = None
    perm: AndroidPermissionController | None = None
    pinned_cleanup: PinnedCleanup | None = None
    primary_error: BaseException | None = None
    if platform == "ios":
        assert app_path is not None
        session: ios_runner.IosSceneSession | android_session.AndroidSceneSession = (
            ios_runner.open_ios_session(
                device=device,
                app=app_path,
                app_tree_sha256=app_tree_pin,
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
            device=device,
            app_id=args.app_id,
            activity=args.activity,
            apk=args.apk.absolute(),
            apk_sha256=apk_pin,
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

    try:
        owners.append(NrfixGattController(spec_a))
        if spec_b is not None:
            owners.append(NrfixGattController(spec_b))
        hold_owner = owners[-1]

        if args.probe == "permission":
            assert isinstance(session, android_session.AndroidSceneSession)
            perm = AndroidPermissionController(
                device,
                run_id,
                output / "permission.json",
                phone_guard=session.phone.require_owner,
                use_root=args.use_root,
                package=session.app_id,
            )
            perm.initial()

        def require_authority() -> float:
            check_deadline(session.deadline)
            session.phone.require_owner()
            return max(0.1, session.deadline - time.monotonic())

        def on_handoff(action: str) -> None:
            nonlocal hold_seq
            remaining = require_authority()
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
                    assert perm is not None
                    require_authority()
                    identity = probe_permission.process_start(session, device, output)
                    probe_permission.revoke(perm, identity, session.deadline)
            elif action == "hold-release":
                assert hold_seq is not None
                hold_owner.resolve_fault(hold_seq, decision="commit", timeout=remaining)
            else:
                raise RuntimeError(f"unsupported probe handoff: {action!r}")
            require_authority()

        for owner in owners:
            remaining = require_authority()
            owner.start()
            owner.wait_advertising(timeout=min(30.0, remaining))
        try:
            plan_remaining = require_authority()
            if platform == "ios":
                assert isinstance(session, ios_runner.IosSceneSession)
                receipt = ios_ipc.run_harness_plan(
                    device=device,
                    bundle_id=session.app_id,
                    plan=plan,
                    timeout=plan_remaining,
                    deadline=session.deadline,
                    on_handoff=on_handoff,
                    launch=False,
                )
            else:
                assert isinstance(session, android_session.AndroidSceneSession)
                receipt = android_ipc.run_harness_plan(
                    serial=device,
                    plan=plan,
                    timeout=plan_remaining,
                    deadline=session.deadline,
                    on_handoff=on_handoff,
                    app_id=session.app_id,
                    activity=f"{session.app_id}/{session.activity}",
                    backend=android_ipc.REAL_BACKEND,
                    launch=False,
                    use_root=args.use_root,
                )
            publish_new_json(output / "receipt.json", receipt)
            if args.probe == "permission":
                raise RuntimeError(
                    "permission probe exited without observed permission death "
                    f"(verdict={receipt.get('verdict')!r})"
                )
        except probe_permission.PermissionExit:
            pinned_cleanup = PinnedCleanup.REQUIRE_ABSENT
            disconnect_timeout = min(45.0, require_authority())
            disconnect_event = hold_owner.wait_disconnected(timeout=disconnect_timeout)
            receipt = {
                "probe": "permission",
                "verdict": "passed",
                "peer_disconnected": disconnect_event,
            }
            publish_new_json(output / "receipt.json", receipt)
        if args.probe in ("pair", "overlap"):
            verify_probe_receipt(surface, platform, plan, receipt, profiles=profiles)
        closes = [
            require_clean_close(
                owner.finish(timeout=min(75.0, require_authority())),
                f"probe {args.probe}",
            )
            for owner in owners
        ]
        publish_new_json(
            output / "probe-result.json",
            {
                "probe": args.probe,
                "surface": surface,
                "platform": platform,
                "run_id": run_id,
                "profiles": [profile.profile_id for profile in profiles.values()],
                "closes": closes,
                "verdict": "passed",
            },
        )
    except BaseException as exc:
        primary_error = exc
        raise
    finally:
        cleanup_errors: list[str] = []
        cleanup_exceptions: list[BaseException] = []
        for owner in owners:
            try:
                owner.close()
            except BaseException as owner_err:  # noqa: BLE001 -- finish all cleanups
                cleanup_exceptions.append(owner_err)
        if perm is not None and perm.started:
            try:
                perm_errors = perm.finish(primary_error)
                if perm_errors:
                    cleanup_errors.extend(
                        f"permission.finish: {err}" for err in perm_errors
                    )
            except BaseException as perm_err:  # noqa: BLE001 -- still close session lease
                cleanup_exceptions.append(perm_err)
        try:
            if platform == "ios":
                assert isinstance(session, ios_runner.IosSceneSession)
                phone_release = ios_runner.close_ios_session(
                    session, primary_error=primary_error
                )
            else:
                assert isinstance(session, android_session.AndroidSceneSession)
                phone_release = android_session.close_android_session(
                    session,
                    primary_error=primary_error,
                    pinned_cleanup=pinned_cleanup,
                )
            if phone_release.get("status") != "released":
                cleanup_errors.append(
                    f"phone_release status={phone_release.get('status')!r} "
                    f"errors={phone_release.get('cleanup_errors')!r}"
                )
        except BaseException as close_err:  # noqa: BLE001 -- preserve primary error
            cleanup_exceptions.append(close_err)
        if cleanup_errors:
            cleanup_exceptions.append(
                RuntimeError("probe cleanup failed: " + "; ".join(cleanup_errors))
            )
        if cleanup_exceptions:
            if primary_error is not None:
                fatal = [
                    err for err in cleanup_exceptions if not isinstance(err, Exception)
                ]
                if fatal:
                    raise BaseExceptionGroup(
                        "probe failed with fatal cleanup interruption",
                        [primary_error, *cleanup_exceptions],
                    )
                for err in cleanup_exceptions:
                    primary_error.add_note(f"cleanup: {type(err).__name__}: {err}")
            elif len(cleanup_exceptions) == 1:
                raise cleanup_exceptions[0]
            else:
                raise BaseExceptionGroup("probe cleanup failed", cleanup_exceptions)

    print(
        f"probe=passed name={args.probe} surface={surface} platform={platform} output={output}",
        flush=True,
    )
    return 0


__all__ = ["PROBES", "build_probe_plan", "run_probe_cli", "verify_probe_receipt"]
