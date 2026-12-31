"""Unified single-protocol mobile RF runner (`rn|flutter|tauri` x `ios|android`).

Drives one or more scenes from `tools.rf.sequence.ORDER` against a physical iPhone or Android
device and a single-protocol Rust/Embassy `nrfix` DK-A:
1. Preflight `nrfix inspect` proves DK-A is idle (`mode == 0`) with verified image/profile digests.
2. Opens one batched mobile session (`open_ios_session` / `open_android_session`) for the sequence.
3. For each selected scene, runs a fresh `NrfixGattController` (`nrfix gatt`) alongside
   `InProcessIosSceneDriver` / `InProcessAndroidSceneDriver`, verifies clean `finish` +
   `require_clean_close()`, seals `<scene>/bundle.json`, and self-verifies offline.
4. Closes the phone session, runs postflight `nrfix inspect`, seals `session.json`, and verifies
   the full session bundle end-to-end.
"""

from __future__ import annotations

import argparse
import math
import sys
import time
import traceback
import uuid
from builtins import BaseExceptionGroup
from collections.abc import Callable, Sequence
from dataclasses import replace
from pathlib import Path
from typing import Any

from tests.peripherals.nrf52840 import slot_config
from tests.peripherals.nrf52840.fixture_profile import load_profile_view
from tests.peripherals.nrf52840.nrfix_controller import (
    GattOwnerSpec,
    NrfixGattController,
    require_clean_close,
)
from tools.io import host_command
from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.io.evidence_io import check_deadline, require, strict_json
from tools.local_config import LOCAL_CONFIG_PATH, PROJECT_ROOT
from tools.platform.ios.device import canonical_physical_udid
from tools.rf import android_session, evidence, ios_runner, targets
from tools.rf import sequence as seq
from tools.rf.inproc_driver import (
    ANDROID_SURFACE_SPECS,
    IOS_SURFACE_SPECS,
    InProcessAndroidSceneDriver,
    InProcessIosSceneDriver,
    Surface,
)
from tools.rf.native_codec import PROFILES_DIR, hex_digest
from tools.rf.peer_hold import (
    fault_handle,
    require_fault_close,
    require_scene_generation,
)

DEFAULT_SCENE_TIMEOUT_SECONDS = 600.0
DEFAULT_PREPARATION_SECONDS = 60.0
DEFAULT_LEASE_SECONDS = 300


def _max_session_seconds(platform: str) -> int:
    return (
        ios_runner.MAX_TOTAL_SECONDS
        if platform == "ios"
        else android_session.MAX_TOTAL_SECONDS
    )


def inspect_dk(spec: GattOwnerSpec, *, timeout: float = 30.0) -> dict[str, Any]:
    """Run pinned single-protocol ``nrfix inspect`` and verify clean idle board state."""
    spec.validate()
    result = host_command.run(
        [
            str(spec.cli),
            "inspect",
            "--port",
            spec.port,
            "--probe-serial",
            spec.probe_serial,
            "--manifest",
            str(spec.manifest),
            "--pin",
            spec.manifest_sha256,
        ],
        timeout=timeout,
        check=True,
        merge_stderr=False,
    )
    try:
        doc = strict_json(result.stdout.encode("utf-8"))
    except ValueError as error:
        raise RuntimeError(f"nrfix inspect returned invalid JSON: {error}") from error
    require_clean_close(doc, "nrfix inspect")
    return doc


def _resolve_dk_spec(args: argparse.Namespace) -> tuple[GattOwnerSpec, Path]:
    cli_path = Path(args.native_cli[0]).absolute()
    cli_pin = hex_digest(args.native_cli[1], "native-cli sha256")
    manifest_path = Path(args.manifest[0]).absolute()
    manifest_pin = hex_digest(args.manifest[1], "manifest sha256")
    if args.port and args.probe_serial:
        port, probe_serial = args.port, args.probe_serial
        profile_path = (
            Path(args.profile).absolute()
            if args.profile
            else PROFILES_DIR / "multifunction-rf-v2-a.json"
        )
    else:
        inputs = slot_config.resolve_inputs(args.config, "a")
        port = args.port or inputs.port
        probe_serial = args.probe_serial or inputs.probe_serial
        profile_path = Path(args.profile).absolute() if args.profile else inputs.profile
    spec = GattOwnerSpec(
        cli=cli_path,
        cli_sha256=cli_pin,
        manifest=manifest_path,
        manifest_sha256=manifest_pin,
        port=port,
        probe_serial=probe_serial,
        seconds=args.lease_seconds,
    )
    spec.validate()
    return spec, profile_path


def _parse_args(
    surface: Surface, platform: str, mode: str, argv: Sequence[str]
) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog=f"python -m tools.rf {mode} --surface {surface} --platform {platform} --fixture-backend native",
        allow_abbrev=False,
    )
    parser.add_argument("--device", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--timeout", type=float, default=None)
    parser.add_argument("--cleanup-seconds", type=float, default=90.0)
    parser.add_argument("--lease-seconds", type=int, default=DEFAULT_LEASE_SECONDS)
    parser.add_argument("--authorize-install", action="store_true", required=True)
    parser.add_argument("--authorize-fixture-start", action="store_true", required=True)
    parser.add_argument(
        "--native-cli",
        nargs=2,
        required=True,
        metavar=("PATH", "SHA256"),
        help="Pinned Rust `nrfix` CLI binary and lowercase SHA-256.",
    )
    parser.add_argument(
        "--manifest",
        nargs=2,
        required=True,
        metavar=("PATH", "SHA256"),
        help="Pinned Rust DK build manifest and lowercase SHA-256.",
    )
    parser.add_argument(
        "--port", help="Explicit DK-A CDC port (else blengine.local.toml)."
    )
    parser.add_argument(
        "--probe-serial",
        help="Explicit DK-A J-Link serial (else blengine.local.toml).",
    )
    parser.add_argument("--profile", type=Path, help="Frozen DK-A profile JSON path.")
    parser.add_argument("--config", type=Path, default=LOCAL_CONFIG_PATH)

    if platform == "ios":
        parser.add_argument("--app", type=Path, required=True)
        parser.add_argument("--app-tree-sha256", required=True)
        parser.add_argument("--app-id")
        parser.add_argument("--executable")
        parser.add_argument("--team", required=True)
        parser.add_argument("--identity", required=True)
        parser.add_argument("--release-before-install", action="store_true")
    else:
        parser.add_argument("--apk", type=Path, required=True)
        parser.add_argument("--apk-sha256", required=True)
        parser.add_argument("--app-id", required=True)
        parser.add_argument("--activity", required=True)
        parser.add_argument("--authorize-bluetooth-permissions", action="store_true")
        parser.add_argument("--use-root", action="store_true")

    if mode == "scene":
        parser.add_argument("--scene", choices=seq.ORDER, required=True)
    else:
        parser.add_argument("--tier", choices=seq.TIERS)
        parser.add_argument("--only")

    names = [arg.split("=", 1)[0] for arg in argv if arg.startswith("--")]
    if len(names) != len(set(names)):
        parser.error("repeated native argument")
    args = parser.parse_args(argv)
    if not (math.isfinite(args.cleanup_seconds) and args.cleanup_seconds > 0):
        parser.error("invalid --cleanup-seconds value")
    raw_output = args.output.absolute()
    if raw_output.is_symlink():
        parser.error(f"output path must not be a symlink: {raw_output}")
    # Resolve macOS /tmp -> /private/tmp and /var -> /private/var parent aliases so
    # strict no_links() checks inside evidence_io never reject canonical temp roots.
    args.output = raw_output.parent.resolve() / raw_output.name
    args.surface = surface
    args.platform = platform
    args.mode = mode
    args.selection = {
        name: getattr(args, name, None) for name in ("scene", "tier", "only")
    }
    args.order = (
        (args.scene,)
        if mode == "scene"
        else seq.select_order(seq.select_tier(seq.ORDER, args.tier), args.only)
    )
    if not args.order:
        parser.error("no scenes selected")
    max_seconds = _max_session_seconds(platform)
    if args.timeout is None:
        if mode == "sequence":
            args.timeout = seq.session_budget(
                args.order,
                DEFAULT_SCENE_TIMEOUT_SECONDS,
                preparation_seconds=DEFAULT_PREPARATION_SECONDS,
                max_total=float(max_seconds),
            )
        else:
            scene_floor = seq.scene_budget(
                evidence.SCENES[args.scene],
                DEFAULT_SCENE_TIMEOUT_SECONDS,
                preparation_seconds=DEFAULT_PREPARATION_SECONDS,
            )
            args.timeout = min(
                float(max_seconds),
                DEFAULT_SCENE_TIMEOUT_SECONDS if scene_floor is None else scene_floor,
            )
    elif not (math.isfinite(args.timeout) and 0 < args.timeout <= max_seconds):
        parser.error("invalid native scene timeout")
    return args


def _run_one_scene(
    *,
    args: argparse.Namespace,
    session: ios_runner.IosSceneSession | android_session.AndroidSceneSession,
    spec: GattOwnerSpec,
    profile_path: Path,
    preflight: dict[str, Any],
    scene: evidence.SceneEvidence,
    scene_dir: Path,
    device_sha256: str,
    app_sha256: str,
    deadline: float,
) -> dict[str, Any]:
    check_deadline(deadline)
    scene_dir.mkdir(parents=True, mode=0o700, exist_ok=False)
    profile = load_profile_view(profile_path)
    profile_sha256 = sha256_file(profile_path)
    subscription, gatt, service_data, local_name = targets.derive_profile_targets(
        profile, scene
    )
    fault_target = None
    if scene.kind in evidence.FAULT_KINDS:
        # A DK reconnect reuses conn_id within the same generation. A fault must
        # run on one link, without changing later recovery scenes in this batch.
        spec = replace(spec, persistent=False)
        scene_index = args.order.index(scene.name)
        require(
            profile_sha256 == preflight["profile_sha256"],
            "fault profile changed after preflight",
        )
        operation, role, _ = evidence.FAULT_SPECS[scene.kind]
        fault_handle(preflight.get("handles"), operation, role)
        fault_target = subscription if operation == "ccc" else gatt
        assert fault_target is not None
        fault_target = {
            k: v for k, v in fault_target.items() if k in ("uuid", "mode", "write")
        }
    manufacturer_data = targets.advertising_manufacturer_data(profile)
    run_id = str(uuid.uuid4())
    driver_dir = scene_dir / "driver"

    if args.platform == "ios":
        assert isinstance(session, ios_runner.IosSceneSession)
        driver_kind = IOS_SURFACE_SPECS[args.surface][0]
        driver = InProcessIosSceneDriver(
            surface=args.surface,
            scene=scene,
            device=args.device,
            app_id=session.app_id,
            app_path=session.frozen,
            output=driver_dir,
            cwd=PROJECT_ROOT,
            fresh_install=False,
            expected_local_name=local_name,
            service_filter=profile.service_uuid,
            subscription=subscription,
            gatt=gatt,
            expected_service_data=service_data,
            expected_manufacturer_data=manufacturer_data,
        )
    else:
        assert isinstance(session, android_session.AndroidSceneSession)
        driver_kind = ANDROID_SURFACE_SPECS[args.surface][0]
        driver = InProcessAndroidSceneDriver(
            surface=args.surface,
            scene=scene,
            device=args.device,
            app_id=session.app_id,
            activity=session.activity,
            apk=session.frozen,
            output=driver_dir,
            cwd=PROJECT_ROOT,
            fresh_install=False,
            expected_local_name=local_name,
            service_filter=profile.service_uuid,
            subscription=subscription,
            gatt=gatt,
            expected_service_data=service_data,
            expected_manufacturer_data=manufacturer_data,
            use_root=args.use_root,
        )

    observations: list[str] = []
    candidate_checkpoint: Callable[[], None] | None = None

    def require_phone_owner() -> None:
        check_deadline(deadline)
        session.phone.require_owner()

    def require_scene_checkpoint() -> None:
        require_phone_owner()
        if candidate_checkpoint is not None:
            candidate_checkpoint()

    def require_handoff_authority() -> None:
        require_phone_owner()
        scan_authority = getattr(session.candidate, "require_scan_authority", None)
        if callable(scan_authority):
            scan_authority()

    with NrfixGattController(spec) as controller:
        if fault_target is not None:
            controller.handles = dict(preflight["handles"])
        check_deadline(deadline)
        adv_event = controller.wait_advertising(
            timeout=min(30.0, max(1.0, deadline - time.monotonic()))
        )
        if fault_target is not None:
            require_scene_generation(
                preflight, scene_index, adv_event.get("generation")
            )
        driver.require_handoff(
            platform=args.platform,
            candidate=session.candidate,
            phone=session.phone,
            run_id=run_id,
            app_id=session.app_id,
            deadline=deadline,
        )
        bound = driver.bind(
            session.candidate, require_owner=require_phone_owner, deadline=deadline
        )
        if callable(bound):
            candidate_checkpoint = bound
        driver.arm(deadline)
        require_scene_checkpoint()
        driver.drive(
            scene,
            {
                "run_id": run_id,
                "fixture": controller,
                "timeout": max(1.0, deadline - time.monotonic()),
                "deadline": deadline,
                "observations": observations,
                "require_app_authority": require_handoff_authority,
            },
        )
        require_scene_checkpoint()
        closing = controller.finish(
            timeout=min(75.0, max(10.0, deadline - time.monotonic()))
        )
        fixture_doc = {
            "protocol": "nrfix-gatt-v1",
            "scene": scene.name,
            "run_id": run_id,
            "advertising_event": adv_event,
            "host_actions": list(driver._host_actions),
            "closing_inspection": closing,
        }
        if fault_target is not None:
            fixture_doc["fault_target"] = fault_target
            fixture_doc["session_id"] = session.session_id
            fixture_doc["persistent"] = spec.persistent
        try:
            require_clean_close(closing, f"{scene.name} nrfix gatt")
            if fault_target is not None:
                require_fault_close(adv_event, closing)
                evidence.require_fault_inspection(
                    preflight, closing, scene_index, scene.name
                )
        except RuntimeError as error:
            if fault_target is not None:
                # Keep the actual close alongside the App record, without sealing a pass.
                try:
                    publish_new_json(scene_dir / "fixture.json", fixture_doc)
                except (OSError, TypeError, ValueError) as publication:
                    error.add_note(f"fixture witness publication failed: {publication}")
            raise

    bundle = evidence.publish_scene_bundle(
        scene_dir,
        scene=scene,
        run_id=run_id,
        surface=args.surface,
        platform=args.platform,
        driver_kind=driver_kind,
        app_id=session.app_id,
        app_sha256=app_sha256,
        device_sha256=device_sha256,
        profile_id=profile.profile_id,
        profile_sha256=profile_sha256,
        observations=observations,
        fixture_document=fixture_doc,
        driver_record_path=driver_dir / "record.json",
        session_id=session.session_id,
    )
    evidence.verify_scene_bundle(scene_dir)
    return {
        "scene": scene.name,
        "run_id": bundle["run_id"],
        "path": scene_dir.name,
        "bundle_sha256": sha256_file(scene_dir / "bundle.json"),
        "verdict": bundle["verdict"],
    }


def run_managed(args: argparse.Namespace) -> dict[str, Any]:
    """Execute one single-protocol mobile RF scene or batched sequence end-to-end."""
    require(
        not args.output.exists(), f"refusing to reuse output directory: {args.output}"
    )
    spec, profile_path = _resolve_dk_spec(args)
    local_profile_sha256 = sha256_file(profile_path)
    preflight = inspect_dk(spec)
    require(
        preflight.get("profile_sha256") == local_profile_sha256,
        "local --profile SHA-256 does not match DK preflight attestation",
    )
    args.output.mkdir(parents=True, mode=0o700, exist_ok=False)
    if args.platform == "ios":
        args.device = canonical_physical_udid(args.device)
    device_sha256 = evidence.device_digest(args.device)

    if args.platform == "ios":
        app_path = args.app.absolute()
        if app_path.is_symlink():
            raise ValueError(f"iOS .app bundle must not be a symlink: {app_path}")
        app_id, executable = ios_runner.app_identity(app_path)
        if args.app_id:
            app_id = args.app_id
        if args.executable:
            executable = args.executable
        app_sha256 = hex_digest(args.app_tree_sha256, "app_tree_sha256")
        session: ios_runner.IosSceneSession | android_session.AndroidSceneSession = (
            ios_runner.open_ios_session(
                device=args.device,
                app=app_path,
                app_tree_sha256=app_sha256,
                app_id=app_id,
                executable=executable,
                team=args.team,
                identity=args.identity,
                output_root=args.output,
                timeout=args.timeout,
                authorize_install=args.authorize_install,
                authorize_fixture_start=args.authorize_fixture_start,
                cwd=PROJECT_ROOT,
                release_before_install=args.release_before_install,
            )
        )
    else:
        app_sha256 = hex_digest(args.apk_sha256, "apk_sha256")
        session = android_session.open_android_session(
            device=args.device,
            app_id=args.app_id,
            activity=args.activity,
            apk=args.apk.absolute(),
            apk_sha256=app_sha256,
            output_root=args.output,
            timeout=args.timeout,
            authorize_install=args.authorize_install,
            authorize_fixture_start=args.authorize_fixture_start,
            authorize_bluetooth_permissions=args.authorize_bluetooth_permissions,
            use_root=args.use_root,
            cwd=PROJECT_ROOT,
            tauri_apk=args.surface == "tauri",
            flutter_apk=args.surface == "flutter",
        )

    children: list[dict[str, Any]] = []
    primary_error: BaseException | None = None
    try:
        for scene_name in args.order:
            scene = evidence.SCENES[scene_name]
            child = _run_one_scene(
                args=args,
                session=session,
                spec=spec,
                profile_path=profile_path,
                preflight=preflight,
                scene=scene,
                scene_dir=args.output / scene_name,
                device_sha256=device_sha256,
                app_sha256=app_sha256,
                deadline=session.deadline,
            )
            children.append(child)
    except BaseException as error:  # noqa: BLE001 -- preserve primary error during cleanup
        primary_error = error
    finally:
        cleanup_error: BaseException | None = None
        phone_release: dict[str, Any] = {"status": "failed"}
        try:
            if args.platform == "ios":
                assert isinstance(session, ios_runner.IosSceneSession)
                phone_release = ios_runner.close_ios_session(
                    session,
                    cleanup_seconds=args.cleanup_seconds,
                    primary_error=primary_error,
                )
            else:
                assert isinstance(session, android_session.AndroidSceneSession)
                phone_release = android_session.close_android_session(
                    session,
                    cleanup_seconds=args.cleanup_seconds,
                    primary_error=primary_error,
                )
        except BaseException as err:  # noqa: BLE001 -- preserve both primary and cleanup
            cleanup_error = err
        if cleanup_error is None and phone_release.get("status") != "released":
            cleanup_error = RuntimeError(
                "phone session cleanup did not release cleanly: "
                + repr(phone_release.get("cleanup_errors", []))
            )
        if primary_error is not None and cleanup_error is not None:
            raise BaseExceptionGroup(
                "managed native RF and session cleanup failed",
                [primary_error, cleanup_error],
            ) from None
        if primary_error is not None:
            raise primary_error
        if cleanup_error is not None:
            raise cleanup_error

    postflight = inspect_dk(spec)
    if any(evidence.SCENES[name].kind in evidence.FAULT_KINDS for name in args.order):
        evidence.require_fault_inspection(
            preflight, postflight, len(args.order) - 1, "postflight"
        )
    document = evidence.publish_session_bundle(
        args.output,
        session_id=session.session_id,
        surface=args.surface,
        platform=args.platform,
        app_id=session.app_id,
        app_sha256=app_sha256,
        device_sha256=device_sha256,
        order=args.order,
        selection=args.selection,
        preflight_inspection=preflight,
        postflight_inspection=postflight,
        children=children,
        phone_release=phone_release,
    )
    evidence.verify_session_bundle(args.output)
    return document


def run_cli(surface: Surface, platform: str, mode: str, argv: Sequence[str]) -> int:
    args = _parse_args(surface, platform, mode, argv)
    try:
        doc = run_managed(args)
    except BaseException as error:
        if isinstance(error, (KeyboardInterrupt, SystemExit)) or (
            isinstance(error, BaseExceptionGroup)
            and error.subgroup((KeyboardInterrupt, SystemExit)) is not None
        ):
            raise
        traceback.print_exc(file=sys.stderr)
        print(f"managed_native=failed error={error}", file=sys.stderr)
        return 2
    print(
        f"managed_native=passed surface={doc['surface']} platform={doc['platform']} "
        f"scenes={len(doc['children'])} output={args.output}"
    )
    return 0
