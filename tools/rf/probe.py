"""Managed mobile probes with their own evidence scope outside the scene gate."""

from __future__ import annotations

import argparse
import sys
import time
import traceback
import uuid
from collections.abc import Callable, Sequence
from contextlib import ExitStack
from copy import deepcopy
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from nrfix.profile import ProfilePlan

from tools.io import evidence_io
from tools.io.capture import publish_new_json
from tools.platform.android import app_ipc as android_ipc
from tools.platform.android import sdk as android_sdk
from tools.platform.android.candidate import PinnedCleanup
from tools.platform.android.permission_control import AndroidPermissionController
from tools.platform.ios import app_ipc as ios_ipc
from tools.platform.ios.preflight import rn_device_bundle_id
from tools.rf import (
    android_session,
    ios_runner,
    probe_native,
    probe_permission,
    probe_service_changed,
    probe_subscribed,
    probe_tauri,
)
from tools.rf.inproc_driver import ANDROID_SURFACE_SPECS, IOS_SURFACE_SPECS, Surface
from tools.rf.probe_fixture import Peer, ReadHandoffs, prepare_peers, start_peer

Session = android_session.AndroidSceneSession | ios_runner.IosSceneSession
Document = dict[str, Any]
TAURI_ANDROID_SINGLE = (probe_subscribed.NAME, probe_service_changed.NAME)
NATIVE_DUAL = {"native-pair": "pair", "native-overlap": "overlap"}
NATIVE_BASE = ("notification", "indication", "cancellation")
NATIVE_REJECTIONS = ("write-reject", "ccc-enable-reject", "ccc-disable-reject")
NATIVE_APP_IO = ("io", "descriptor-io", "link-facts")
NATIVE_LIFECYCLE = ("disconnect", "background")
NATIVE_ADVERTISING = ("scan", "connect-failure")
NATIVE_RECONNECT = ("cancel-connect", "auto-connect", "inventory-adopt")
NATIVE_RECOVERY = ("recovery", "recovery-ten")
# Freeze earlier matrices as the live probe catalog grows.
NATIVE_GROUPS = (
    NATIVE_BASE,
    NATIVE_REJECTIONS,
    NATIVE_APP_IO + NATIVE_LIFECYCLE,
    NATIVE_ADVERTISING,
    NATIVE_RECONNECT,
    NATIVE_RECOVERY,
)
NATIVE_SCENES = tuple(scene for group in NATIVE_GROUPS for scene in group)


@dataclass(frozen=True)
class ProbeHost:
    """Surface-specific identities and plan semantics. All use the same attached IPC."""

    android_app: tuple[str, str]
    ios_app_id: Callable[[Document], str]
    build_plan: Callable[[str, str, dict[str, ProfilePlan]], Document]
    verify_pair: Callable[[Document, Document, str, dict[str, ProfilePlan]], None]


def _native_host(package: str, bundle: Callable[[Document], str]) -> ProbeHost:
    return ProbeHost(
        (package, f"{package}.MainActivity"),
        bundle,
        probe_native.build_plan,
        probe_native.verify_pair,
    )


HOSTS: dict[Surface, ProbeHost] = {
    "rn": _native_host(android_sdk.ANDROID_PACKAGE, rn_device_bundle_id),
    "flutter": _native_host(
        "dev.blengine.flutter.flutter_bleng_host",
        lambda _: "dev.blengine.flutter.flutterBlengHost",
    ),
    "tauri": ProbeHost(
        probe_tauri.ANDROID_APP,
        lambda _: probe_tauri.ios_app_id(),
        probe_tauri.build_plan,
        probe_tauri.verify_pair,
    ),
}


def add_mobile_inputs(parser: argparse.ArgumentParser, platform: str) -> None:
    parser.add_argument("--device", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--timeout", type=float, default=360.0)
    parser.add_argument("--dk-a-identity", required=True)
    parser.add_argument("--authorize-install", action="store_true", required=True)
    parser.add_argument("--authorize-fixture-start", action="store_true", required=True)
    if platform == "ios":
        parser.add_argument("--app", type=Path, required=True)
        parser.add_argument("--app-tree-sha256", required=True)
        parser.add_argument(ios_runner.RECLAIM_FLAG, action="store_true")
    else:
        parser.add_argument("--apk", type=Path, required=True)
        parser.add_argument("--apk-sha256", required=True)
        parser.add_argument(
            "--authorize-bluetooth-permissions", action="store_true", required=True
        )
        parser.add_argument("--use-root", action="store_true", required=True)


def _arguments(
    surface: Surface, platform: str, argv: Sequence[str]
) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="python -m tools.rf probe", allow_abbrev=False
    )
    if surface not in HOSTS or platform not in ("ios", "android"):
        parser.error(f"no probe host for {surface}/{platform}")
    parser.add_argument(
        "--probe",
        choices=(
            "pair",
            "overlap",
            "permission",
            "native",
            *NATIVE_DUAL,
            *TAURI_ANDROID_SINGLE,
        ),
        required=True,
    )
    add_mobile_inputs(parser, platform)
    parser.add_argument("--dk-b-identity")
    native = parser.add_argument_group("native DK A probe")
    native.add_argument("--scene", choices=NATIVE_SCENES)
    for name in ("native", "frozen-host", "image"):
        native.add_argument("--" + name, nargs=2, metavar=("PATH", "SHA256"))
    native.add_argument("--snapshot")
    second = parser.add_argument_group("native DK B for native-pair/native-overlap")
    for name in ("b-frozen-host", "b-image"):
        second.add_argument("--" + name, nargs=2, metavar=("DIR", "SHA256"))
    second.add_argument("--b-snapshot", metavar="SHA256")
    if platform == "android":
        parser.add_argument("--authorize-revoke-connect", action="store_true")
    args = parser.parse_args(argv)
    if not 0 < args.timeout <= 2400:
        parser.error("timeout must be positive and at most 2400 seconds")
    inputs = (args.scene, args.native, args.frozen_host, args.image, args.snapshot)
    b_inputs = (args.b_frozen_host, args.b_image, args.b_snapshot)
    if any(value is not None for value in b_inputs) and (
        args.probe not in NATIVE_DUAL or not all(b_inputs)
    ):
        parser.error(
            "--b-frozen-host, --b-image and --b-snapshot must be supplied together for native-pair or native-overlap"
        )
    if args.probe in NATIVE_DUAL:
        if (
            args.scene is not None
            or not all(inputs[1:])
            or not args.dk_b_identity
            or args.dk_a_identity == args.dk_b_identity
            or getattr(args, "authorize_revoke_connect", False)
        ):
            parser.error(
                "native dual probes require distinct DK A/B identities, --native, --frozen-host, --image and --snapshot, without --scene or revocation"
            )
        args.scene = NATIVE_DUAL[args.probe]
    elif args.probe == "native":
        if (
            not all(inputs)
            or args.dk_b_identity is not None
            or getattr(args, "authorize_revoke_connect", False)
        ):
            parser.error(
                "native requires DK A only, --scene, --native, --frozen-host, --image and --snapshot, without revocation"
            )
    elif any(item is not None for item in inputs):
        parser.error("native fixture inputs require --probe native")
    elif args.probe == "permission":
        if (
            surface != "tauri"
            or platform != "android"
            or not args.authorize_revoke_connect
            or args.dk_b_identity is not None
        ):
            parser.error(
                "permission requires Tauri Android, --authorize-revoke-connect and DK A only"
            )
    elif args.probe in TAURI_ANDROID_SINGLE:
        if (
            surface != "tauri"
            or platform != "android"
            or args.authorize_revoke_connect
            or args.dk_b_identity is not None
        ):
            parser.error(
                f"{args.probe} requires Tauri Android, DK A only and no revocation"
            )
    elif not args.dk_b_identity or getattr(args, "authorize_revoke_connect", False):
        parser.error("dual probes require --dk-b-identity and no revocation")
    args.output = args.output.absolute()
    args.platform, args.surface = platform, surface
    return args


def _open(args: argparse.Namespace, host: ProbeHost) -> Session:
    common = {
        "device": args.device,
        "output_root": args.output,
        "timeout": args.timeout,
        "authorize_install": args.authorize_install,
        "authorize_fixture_start": args.authorize_fixture_start,
        "cwd": ios_runner.PROJECT_ROOT,
    }
    if args.platform == "ios":
        app = args.app.absolute()
        bundle, executable = ios_runner._app_identity(app)
        signing = ios_runner.development_signing(args.device)
        if bundle != host.ios_app_id(signing):
            raise ValueError("candidate bundle does not belong to selected host")
        return ios_runner.open_ios_session(
            app=app,
            app_tree_sha256=args.app_tree_sha256,
            app_id=bundle,
            executable=executable,
            team=signing["team"],
            identity=signing["identity"],
            release_before_install=args.release_before_install,
            **common,
        )
    app_id, activity = host.android_app
    return android_session.open_android_session(
        app_id=app_id,
        activity=activity,
        apk=args.apk.absolute(),
        apk_sha256=args.apk_sha256,
        tauri_apk=args.surface == "tauri",
        flutter_apk=args.surface == "flutter",
        use_root=args.use_root,
        authorize_bluetooth_permissions=args.authorize_bluetooth_permissions,
        **common,
    )


def _close(session: Session, permission: AndroidPermissionController | None) -> None:
    if isinstance(session, android_session.AndroidSceneSession):
        mode = (
            PinnedCleanup.REQUIRE_ABSENT
            if permission is not None and permission.revoke_confirmed
            else PinnedCleanup.STOP_LAUNCH
        )
        closed = android_session.close_android_session(session, pinned_cleanup=mode)
    else:
        closed = ios_runner.close_ios_session(session)
    if closed["status"] != "released" or closed["cleanup_errors"]:
        raise RuntimeError(f"managed session cleanup failed: {closed}")


def _ipc(
    args: argparse.Namespace,
    session: Session,
    plan: Document,
    handoff: Callable[[str], None],
    *,
    deadline: float | None = None,
) -> Document:
    end = session.deadline if deadline is None else min(session.deadline, deadline)
    options = {"plan": deepcopy(plan), "on_handoff": handoff, "launch": False}
    if isinstance(session, android_session.AndroidSceneSession):
        if not args.use_root:
            raise RuntimeError("Android probes require explicit --use-root")
        if plan.get("scene") in NATIVE_RECOVERY:

            def paced_handoff(action):
                if action == "resume":
                    android_session.pace_android_scan_start(
                        args.device, session.app_id, deadline=end
                    )
                handoff(action)

            options["on_handoff"] = paced_handoff
        android_session.pace_android_scan_start(
            args.device, session.app_id, deadline=end
        )
        execute = android_ipc.run_harness_plan
        options.update(
            serial=args.device,
            app_id=session.app_id,
            activity=f"{session.app_id}/{session.activity}",
        )
    else:
        execute = ios_ipc.run_harness_plan
        options.update(device=args.device, bundle_id=session.app_id)
    session.phone.require_owner()
    session.candidate.require_scan_authority()
    remaining = end - time.monotonic()
    if remaining <= 0:
        raise TimeoutError("probe IPC deadline expired")
    return execute(timeout=min(160, remaining), deadline=end, **options)


def bind_session(
    session: Session, run_id: str
) -> tuple[Callable[[], None], Callable[[], None]]:
    session.phone.require_owner()
    session.candidate.require_scan_handoff(
        phone=session.phone,
        run_id=run_id,
        app_id=session.app_id,
        deadline=session.deadline,
    )
    checkpoint = session.candidate.bind_native(
        require_owner=session.phone.require_owner, deadline=session.deadline
    )

    def guard() -> None:
        session.phone.require_owner()
        session.candidate.require_scan_authority()
        if time.monotonic() >= session.deadline:
            raise TimeoutError("probe deadline exceeded")

    def check_process() -> None:
        guard()
        if isinstance(session, android_session.AndroidSceneSession):
            session.candidate.inspect_running_identity(deadline=session.deadline)
        else:
            checkpoint()

    check_process()
    return guard, check_process


def _unexpected(action: str) -> None:
    raise RuntimeError(f"unexpected pair handoff {action}")


def _execute(args: argparse.Namespace, result: Document, cleanup: list[str]) -> None:
    host = HOSTS[args.surface]
    subscribed = args.probe == probe_subscribed.NAME
    change = None
    change_receipt: Document | None = None
    if args.probe in TAURI_ANDROID_SINGLE:
        result["android_api"] = probe_subscribed.require_api(args.device)
    identities = {"a": args.dk_a_identity}
    if args.dk_b_identity:
        identities["b"] = args.dk_b_identity

    def clean(label: str, callback: Callable, *values: Any) -> None:
        try:
            callback(*values)
        except BaseException as error:  # noqa: BLE001 -- continue all owned cleanup
            cleanup.append(f"{label}: {error!r}")

    with ExitStack() as stack:
        targets = prepare_peers(stack, args.output, identities)
        if subscribed:
            read = probe_subscribed.SubscribedRead(targets["a"][0], result["run_id"])
            plan = read.plan
        elif args.probe == probe_service_changed.NAME:
            change = probe_service_changed.ServiceChanged(
                targets["a"][0],
                result["run_id"],
                result.setdefault("service_changed", {}),
            )
            plan = change.plan
        else:
            profiles = {
                slot: target.profile_plan for slot, (target, _) in targets.items()
            }
            plan = host.build_plan(args.probe, result["run_id"], profiles)
        publish_new_json(args.output / "plan.json", plan)
        peers: dict[str, Peer] = {}
        permission = None
        session = _open(args, host)
        # Close the owned App first so passive fixture cleanup never has to
        # disconnect a peer, even after a failed or interrupted read.
        try:
            result["session_id"] = session.session_id
            result["fixtures"] = {k: t.session_id for k, (t, _) in targets.items()}
            guard, check_process = bind_session(session, result["run_id"])
            revoke = None
            if args.probe == "permission":
                permission = AndroidPermissionController(
                    args.device,
                    session.session_id,
                    args.output / "permission.json",
                    phone_guard=session.phone.require_owner,
                    use_root=args.use_root,
                    package=session.app_id,
                )
                permission.initial()
                identity = probe_permission.process_start(
                    session, args.device, args.output
                )

                def revoke() -> None:
                    guard()
                    probe_permission.revoke(permission, identity, session.deadline)

            for slot, target in targets.items():
                peer = start_peer(
                    *target,
                    session.deadline,
                    guard,
                    preflight=change.fixture.preflight if change else None,
                )
                peers[slot] = peer
                stack.callback(
                    clean, slot, peer.close, args.output / f"{slot}-close.json"
                )
                peer.check()
                if change:
                    stack.callback(clean, "restore GATT", change.fixture.restore)
                    change.fixture.prepare()
            holds = ReadHandoffs(
                peers,
                args.output,
                session.deadline,
                check_process if permission else guard,
                revoke,
            )

            def publish(action: str) -> None:
                if action != "publish" or "published_hex" in result:
                    raise RuntimeError(f"unexpected subscription handoff {action}")
                check_process()
                peer = peers["a"]
                peer.check()
                if change:
                    if change.fixture.link is None:
                        change.fixture.bind()
                    elif not change.fixture.created:
                        change.fixture.add()
                    else:
                        change.fixture.confirm_recovery()
                    peer.check()
                    check_process()
                    return
                if not peer.fixture.peer_present(
                    deadline=min(session.deadline, time.monotonic() + 4)
                ):
                    raise RuntimeError("DK A is not connected")
                guard()
                result["published_hex"] = peer.fixture.publish_notification(
                    probe_subscribed.ROLE
                ).hex()
                peer.check()
                check_process()

            handoff = _unexpected if args.probe == "pair" else holds
            check_process()
            try:
                receipt = _ipc(
                    args, session, plan, publish if subscribed or change else handoff
                )
            except probe_permission.PermissionExit:
                if (
                    permission is None
                    or holds.expected
                    or not permission.death_confirmed
                ):
                    raise RuntimeError("incomplete permission probe") from None
                session.phone.require_owner()
                result["permission_death_confirmed"] = True
            else:
                publish_new_json(args.output / "receipt.json", receipt)
                if permission is not None:
                    raise RuntimeError("unexpected IPC receipt during permission probe")
                check_process()
                if args.probe == "overlap" and holds.expected:
                    raise RuntimeError("incomplete read handoffs")
                specs = (
                    ANDROID_SURFACE_SPECS
                    if args.platform == "android"
                    else IOS_SURFACE_SPECS
                )
                _, _, driver = specs[args.surface]
                if subscribed:
                    read.verify(receipt, result.get("published_hex"))
                elif change:
                    change_receipt = receipt
                else:
                    host.verify_pair(plan, receipt, driver, profiles)
            for peer in peers.values():
                peer.check()
        finally:
            if permission is not None and permission.started:
                primary = sys.exc_info()[1]

                def restore() -> None:
                    errors = permission.finish(primary)
                    if errors or (
                        primary is None and permission.document["status"] != "passed"
                    ):
                        raise RuntimeError(f"permission cleanup failed: {errors}")

                clean("permissions", restore)
            clean("session", _close, session, permission)

    # Only the exit stack's owned restore can establish the final fixture facts.
    if change is not None:
        if change_receipt is None:
            raise RuntimeError("missing Service Changed receipt")
        change.verify(change_receipt)


def inventory(output: Path) -> Document:
    files, directories, _ = evidence_io.snapshot(
        output,
        time.monotonic() + 90,
        allowed_directories={"session", "a", "b"},
        allowed_root_files={
            "manifest.json",
            "plan.json",
            "receipt.json",
            "result.json",
            "a-close.json",
            "b-close.json",
            "permission.json",
            "system-start.json",
            "hold-arm.json",
            "hold-verify.json",
            "hold-release.json",
        },
        opaque_directories=frozenset({"session"}),
    )
    return {"files": files, "directories": directories}


def _seal(output: Path, result: Document) -> str:
    publish_new_json(output / "result.json", result)
    return publish_new_json(output / "manifest.json", inventory(output))


def run_probe_cli(surface: Surface, platform: str, argv: Sequence[str]) -> int:
    args = _arguments(surface, platform, argv)
    if args.probe == "native" or args.probe in NATIVE_DUAL:
        from tools.rf.native_mobile import run_cli

        return run_cli(args)
    evidence_io.no_links(args.output)
    args.output.mkdir(mode=0o700, parents=True, exist_ok=False)
    cleanup: list[str] = []
    result = {
        "schema_version": 1,
        "scope": "mobile-rf-probe",
        "host_gate_status": "pending",
        "run_id": str(uuid.uuid4()),
        "surface": surface,
        "platform": platform,
        "probe": args.probe,
        "status": "failed",
        "cleanup_errors": cleanup,
    }
    try:
        _execute(args, result, cleanup)
        if not cleanup:
            result["status"] = "passed"
    except BaseException as error:
        result["error"] = "".join(
            traceback.format_exception_only(error, show_group=True)
        ).strip()
        if not isinstance(error, Exception):
            raise
    finally:
        _seal(args.output, result)
    print("probe=" + result["status"], "output=" + str(args.output))
    if result["status"] != "passed":
        print(result.get("error", ""), *cleanup, file=sys.stderr)
        return 1
    return 0
