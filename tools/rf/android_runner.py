"""Unified 18-scene managed Android RF runner for both React Native and Tauri (`surface="rn"|"tauri"`).

Single source of truth for:
- `run_android_scene` (fixture admission, permissions, in-process driver, sealed evidence)
- `build_android_parser`, `run_android_cli`, `run_android_sequence_cli` (single-scene & batched CLI)
"""

from __future__ import annotations

import argparse
import hashlib
import math
import os
import subprocess
import sys
import time
import uuid
from collections.abc import Callable, Sequence
from pathlib import Path
from traceback import format_exception_only
from typing import Any

from tests.peripherals.nrftest_fixture import fixture_session
from tests.peripherals.nrftest_fixture.direct_fixture import (
    DirectFixture,
    FixtureConstructionError,
)
from tests.peripherals.nrftest_fixture.resource_lease import (
    canonical_identity,
    port_lease,
)

from tools.io.capture import publish_new_json
from tools.io.evidence_io import freeze_file
from tools.platform.android import app_ipc as android_ipc
from tools.platform.android.bluetooth_permissions import (
    AndroidBluetoothPermissionScope,
)
from tools.platform.android.candidate import AndroidCandidateOwner
from tools.platform.android.native_host import validate_android_inputs
from tools.platform.android.state_control import AndroidRadioController
from tools.rf import sequence as seq
from tools.rf.android_session import (
    AndroidSceneSession,
    close_android_session,
    open_android_session,
)
from tools.rf.evidence import (
    SCAN_SCENE,
    SCENES,
    ScanEvidenceError,
    SceneEvidence,
    publish_scan_bundle,
    require_flutter_android_apk,
    require_release_apk,
    require_tauri_android_apk,
    verify_android_session,
    verify_scan_bundle,
)
from tools.rf.fixture import preflight_fixture
from tools.rf.inproc_driver import (
    ANDROID_SURFACE_SPECS,
    InProcessAndroidSceneDriver,
    Surface,
)
from tools.rf.progress import (
    ProgressReporter,
    add_journal_argument,
    phase_scope,
    reporter,
)
from tools.rf.runner import (
    MAX_SCENE_SECONDS,
    PreparedScanHandoff,
    cleanup_scene_fixture,
    run_prepared_scene,
)
from tools.rf.targets import advertising_manufacturer_data, derive_scene_targets

PROJECT_ROOT = Path(__file__).resolve().parents[2]

MAX_TOTAL_SECONDS = 2400
MAX_CLEANUP_SECONDS = 120
MINIMUM_SCENARIO_SECONDS = 30.0
DEFAULT_TAURI_APP_ID = android_ipc.APP
DEFAULT_TAURI_ACTIVITY = f"{android_ipc.APP}.MainActivity"


def _remaining(deadline: float) -> float:
    remaining = deadline - time.monotonic()
    if not math.isfinite(remaining) or remaining <= 0:
        raise TimeoutError("managed Android RF deadline exceeded")
    return remaining


def _error(error: BaseException) -> str:
    return "".join(format_exception_only(error, show_group=True)).strip()


def run_android_scene(
    *,
    surface: Surface = "rn",
    device: str,
    app_id: str,
    activity: str,
    apk: Path,
    apk_sha256: str,
    fixture_contract: Path,
    fixture_profile: Path,
    fixture_port: str,
    fixture_resource_identity: str,
    output_root: Path,
    timeout: float,
    cleanup_seconds: float,
    authorize_install: bool,
    authorize_fixture_start: bool,
    use_root: bool,
    cwd: Path,
    authorize_bluetooth_permissions: bool = False,
    run_id: str | None = None,
    scene: SceneEvidence = SCAN_SCENE,
    progress: ProgressReporter | None = None,
    session: AndroidSceneSession | None = None,
) -> Path:
    """Run one managed 18-scene RF test on a physical Android device for RN or Tauri."""
    if surface not in ANDROID_SURFACE_SPECS:
        raise ValueError(f"unsupported Android surface: {surface!r}")
    if not isinstance(scene, SceneEvidence):
        raise TypeError("an actual managed scene descriptor is required")
    if authorize_install is not True or authorize_fixture_start is not True:
        raise ValueError(
            "explicit App install and fixture startup authorization required"
        )
    if authorize_bluetooth_permissions is not True:
        raise ValueError(
            "explicit BLUETOOTH_SCAN/CONNECT permission authorization required"
        )
    if type(use_root) is not bool:
        raise ValueError("root must be an explicit bool")
    for name, value, maximum in (
        ("timeout", timeout, MAX_TOTAL_SECONDS),
        ("cleanup_seconds", cleanup_seconds, MAX_CLEANUP_SECONDS),
    ):
        if (
            type(value) not in (int, float)
            or not math.isfinite(value)
            or not 0 < value <= maximum
        ):
            raise ValueError(
                f"{name} must be finite, positive and at most {maximum} seconds"
            )
    deadline = time.monotonic() + timeout
    validate_android_inputs(
        device=device,
        app_id=app_id,
        activity=activity,
        apk=apk,
        apk_sha256=apk_sha256,
        output_root=output_root,
        cwd=cwd,
    )
    for path in (fixture_contract, fixture_profile):
        if not isinstance(path, Path) or not path.is_absolute() or path.is_symlink():
            raise ValueError(
                "explicit non-symlink absolute fixture input paths required"
            )
    if (
        type(fixture_resource_identity) is not str
        or ":" not in fixture_resource_identity
    ):
        raise ValueError("explicit stable fixture identity required")
    kind, serial = fixture_resource_identity.split(":", 1)
    if canonical_identity(kind, serial) != fixture_resource_identity:
        raise ValueError("canonical stable fixture identity required")
    service_uuid = preflight_fixture(
        fixture_contract=fixture_contract, fixture_profile=fixture_profile
    )
    driver_kind = ANDROID_SURFACE_SPECS[surface][0]
    run_id = str(uuid.uuid4()) if run_id is None else run_id
    _remaining(deadline)
    attempt = output_root / run_id
    attempt.mkdir(parents=True, mode=0o700, exist_ok=False)
    request = {
        "schema_version": 1,
        "scope": scene.scope("android"),
        "run_id": run_id,
        "device": device,
        "app_id": app_id,
        "activity": activity,
        "apk_sha256": apk_sha256,
        "driver_kind": driver_kind,
        "fixture_resource_identity": fixture_resource_identity,
        "fixture_port": fixture_port,
        "service_uuid": service_uuid,
        "authorize_install": True,
        "authorize_fixture_start": True,
        "authorize_bluetooth_permissions": True,
        "use_root": use_root,
        "timeout": timeout,
        "cleanup_seconds": cleanup_seconds,
        "fixture_pid": os.getpid(),
        "fixture_pgid": os.getpgid(0),
        "session_id": None if session is None else session.session_id,
    }
    publish_new_json(attempt / "request.json", request)
    result: dict[str, Any] = {
        "schema_version": 1,
        "scope": scene.scope("android"),
        "run_id": run_id,
        "platform": "android",
        "device": device,
        "app_id": app_id,
        "session_id": None if session is None else session.session_id,
        "apk_sha256": apk_sha256,
        "status": "failed",
        "host_gate_status": "pending",
        "rf": scene.rf,
        "scenario_status": "not_run",
        "session_status": "not_run",
        "phone_status": "not_acquired",
        "fixture_status": "not_acquired",
        "fixture_close": None,
        "primary_error": None,
        "cleanup_errors": [],
        "phone_cleanup_errors": [],
        "cleanup_order": [],
    }
    phone: AndroidRadioController | None = None
    phone_acquired = False
    candidate: AndroidCandidateOwner | None = None
    fixture: DirectFixture | None = None
    fixture_started = fixture_start_verified = start_attempted = False
    handoff = PreparedScanHandoff()
    lease_context = None
    lease_attempted = lease_entered = False
    primary: BaseException | None = None
    interruptions: list[BaseException] = []
    lease_result: dict[str, Any] = {
        "schema_version": 1,
        "run_id": run_id,
        "resource_identity": fixture_resource_identity,
        "status": "not_acquired",
        "acquired": False,
        "observed_resource_identity": None,
        "fixture_pid": os.getpid(),
        "fixture_pgid": os.getpgid(0),
        "error": None,
    }
    plan = None
    permission_scope: AndroidBluetoothPermissionScope | None = None
    try:
        if session is not None:
            frozen_apk = session.frozen
            phone = session.phone
            phone_acquired = True
            permission_scope = session.permission_scope
            candidate = session.candidate
            phone.require_owner()
        else:
            with phase_scope(progress, "candidate.freeze"):
                frozen_apk = attempt / "candidate.apk"
                freeze_file(
                    apk,
                    frozen_apk,
                    expected_sha256=apk_sha256,
                    deadline=deadline,
                    expected_name="candidate.apk",
                )
                if surface == "tauri":
                    require_tauri_android_apk(frozen_apk, deadline)
                elif surface == "flutter":
                    require_flutter_android_apk(frozen_apk, deadline)
                else:
                    require_release_apk(frozen_apk, deadline)
            _remaining(deadline)
            phone = AndroidRadioController(device, run_id, attempt / "phone.json")
            with phase_scope(progress, "phone.acquire"):
                phone.acquire()
            phone_acquired = True
        _remaining(deadline)
        lease_context = port_lease(
            fixture_port, purpose=f"BLEngine {surface} Android managed scene"
        )
        lease_attempted = True
        with phase_scope(progress, "fixture.lease"):
            lease = lease_context.__enter__()
            lease_entered = True
            lease_result.update(
                acquired=True,
                status="failed",
                observed_resource_identity=lease.identity,
            )
            result["fixture_status"] = "failed"
            _remaining(deadline)
            lease.require(kind, serial)
            if lease.identity != fixture_resource_identity:
                raise RuntimeError(
                    "selected fixture differs from authorized physical identity"
                )
        with phase_scope(progress, "fixture.prepare"):
            plan = fixture_session.prepare_session(
                fixture_contract,
                fixture_profile,
                attempt / "fixture",
                port=fixture_port,
                service_uuid=service_uuid,
                session_id=run_id,
            )
            if plan.resource_identity != fixture_resource_identity:
                raise RuntimeError("fixture session USB identity drift")
            _remaining(deadline)
            fixture = DirectFixture(
                plan.port, plan.profile_path, lease=lease, fixture_session=plan
            )
        start_attempted = True
        result["fixture_status"] = "failed"
        start_record: dict[str, Any] = {
            "run_id": run_id,
            "resource_identity": fixture_resource_identity,
            "status": "failed",
            "error": None,
        }
        start_error: BaseException | None = None
        with phase_scope(progress, "fixture.start"):
            try:
                fixture.start(deadline=deadline)
                fixture.require_active_session(plan)
                fixture_session.verify_receipt(
                    plan, fixture_identity=(os.getpid(), os.getpgid(0))
                )
                _remaining(deadline)
                fixture_started = True
                start_record["status"] = "passed"
            except BaseException as error:  # noqa: BLE001 -- preserve startup interruption through independent evidence publication.
                start_error = error
                start_record["error"] = _error(error)
            try:
                publish_new_json(attempt / "fixture/start.json", start_record)
                fixture_start_verified = start_record["status"] == "passed"
            except BaseException as publication:  # noqa: BLE001 -- never replace the startup primary with a recording failure.
                result["cleanup_errors"].append(
                    "fixture.start-record: " + _error(publication)
                )
                if start_error is not None:
                    start_error.add_note(
                        "fixture start evidence: " + _error(publication)
                    )
                else:
                    start_error = publication
            if start_error is not None:
                raise start_error

        if session is None:
            permission_scope = AndroidBluetoothPermissionScope(
                device=device,
                run_id=run_id,
                evidence_path=attempt / "platform/permission-scope.json",
                package=app_id,
                phone_guard=phone.require_owner,
                use_root=use_root,
            )
            with phase_scope(progress, "platform.prepare"):
                (attempt / "platform").mkdir(mode=0o700, exist_ok=True)
                permission_scope.prep()
            with phase_scope(progress, "app.install-launch"):
                candidate = AndroidCandidateOwner(
                    apk=frozen_apk,
                    expected_sha256=apk_sha256,
                    package=app_id,
                    activity=activity,
                    phone=phone,
                    serial=device,
                    run_id=run_id,
                    attempt=attempt / "candidate",
                    cwd=cwd,
                    deadline=deadline,
                    test_only=False,
                    use_root=False,
                    driver_runs_in_app_process=True,
                )
                candidate.install_and_launch()

        minimum = max(5.0, min(MINIMUM_SCENARIO_SECONDS, timeout * 0.25))
        if _remaining(deadline) < minimum:
            raise RuntimeError(
                "preparation consumed the run budget: "
                f"{minimum:.0f}s must remain for the UI scene; "
                "pass a larger --timeout"
            )
        scene_deadline = min(deadline, time.monotonic() + MAX_SCENE_SECONDS)
        subscription, gatt, service_data, local_name = derive_scene_targets(plan, scene)
        manufacturer_data = advertising_manufacturer_data(plan)
        run_prepared_scene(
            scene_driver=InProcessAndroidSceneDriver(
                surface=surface,
                scene=scene,
                device=device,
                app_id=app_id,
                activity=activity,
                apk=frozen_apk,
                output=attempt / "driver",
                cwd=cwd,
                fresh_install=False,
                expected_local_name=local_name,
                service_filter=plan.contract.service_uuid,
                subscription=subscription,
                gatt=gatt,
                expected_service_data=service_data,
                expected_manufacturer_data=manufacturer_data,
            ),
            candidate=candidate,
            phone=phone,
            fixture=fixture,
            plan=plan,
            app_id=app_id,
            output=attempt / "scan",
            deadline=scene_deadline,
            cleanup_seconds=cleanup_seconds,
            scene=scene,
            handoff=handoff,
            before_phone_release=None
            if session is not None
            else permission_scope.finish,
            release_retained_app=True,
            session_owned=session is not None,
            progress=progress,
        )
        if session is not None:
            session.scenes_run += 1
    except BaseException as error:  # noqa: BLE001 -- retire owned scopes before propagating interruptions.
        primary = error
        result["primary_error"] = _error(error)
        if lease_attempted and not lease_entered:
            lease_result.update(status="failed", error=_error(error))
            result["fixture_status"] = "failed"
        if isinstance(error, FixtureConstructionError):
            result["cleanup_errors"].append(
                "fixture.construct: resource unwind unverified: " + _error(error)
            )
        if (
            lease_attempted
            and not lease_entered
            and isinstance(error, BaseExceptionGroup)  # noqa: F821
        ):
            result["cleanup_errors"].append(
                "fixture.lease-acquire: lock release unverified: " + _error(error)
            )

    cleanup_deadline = (
        handoff.cleanup_deadline
        if handoff.cleanup_deadline is not None
        else time.monotonic() + cleanup_seconds
    )

    def cleanup(label: str, action: Callable[[], None]) -> bool:
        result["cleanup_order"].append(label)
        try:
            action()
            return True
        except BaseException as error:  # noqa: BLE001 -- continue independent resource cleanup.
            result["cleanup_errors"].append(label + ": " + _error(error))
            if not isinstance(error, Exception):
                interruptions.append(error)
            return False

    if handoff.admitted:
        result["cleanup_order"].append("scan.run-prepared")

        def recover_inner_result() -> None:
            inner = fixture_session._json(
                fixture_session._read_bytes(attempt / "scan/result.json")
            )
            if (
                inner.get("scope"),
                inner.get("run_id"),
                inner.get("device"),
                inner.get("app_id"),
            ) != (scene.inner_scope, run_id, device, app_id):
                raise RuntimeError("foreign prepared scan result")
            result.update(
                scenario_status=inner["scenario_status"],
                session_status=inner["session_status"],
                phone_cleanup_errors=list(inner["phone_cleanup_errors"]),
                phone_status="borrowed"
                if session is not None
                else inner["phone_journal"]["status"],
                fixture_close=inner["fixture_close"],
            )
            result["cleanup_errors"].extend(inner["cleanup_errors"])
            if primary is None:
                result["primary_error"] = inner["primary_error"]
            elif inner["primary_error"] is not None:
                primary.add_note("prepared scan primary: " + inner["primary_error"])
                result["primary_error"] = _error(primary)
            result["fixture_status"] = (
                "passed"
                if fixture_start_verified and inner["fixture_close"] is not None
                else "failed"
            )

        cleanup("scan.result", recover_inner_result)

    if not handoff.admitted:
        if session is None:
            if permission_scope is not None and not permission_scope.finished:

                def restore_permissions() -> None:
                    errors = permission_scope.finish(primary)
                    if errors:
                        raise RuntimeError("\n".join(errors))

                cleanup("permissions.restore", restore_permissions)
            if candidate is not None:
                cleanup(
                    "candidate.finalize",
                    lambda: candidate.finalize(
                        primary,
                        deadline=cleanup_deadline,
                        release_retained=True,
                    ),
                )
        if fixture is not None:
            result["fixture_close"] = cleanup_scene_fixture(
                fixture,
                session_id=run_id,
                resource_identity=fixture_resource_identity,
                deadline=cleanup_deadline,
                cleanup=cleanup,
                started=fixture_started,
                start_attempted=start_attempted,
            )
            if fixture_start_verified and result["fixture_close"] is not None:
                result["fixture_status"] = "passed"
    elif primary is not None and phone is not None:
        if result["phone_status"] == "not_acquired":
            if session is not None:
                result["phone_status"] = "borrowed"
            else:
                observed = phone.document["status"]
                result["phone_status"] = (
                    observed
                    if observed in ("passed", "failed", "quarantined")
                    else "failed"
                )

    if plan is not None:
        publish_close = {
            "run_id": run_id,
            "resource_identity": fixture_resource_identity,
            "status": "passed" if result["fixture_close"] is not None else "failed",
            "receipt": result["fixture_close"],
            "error": None
            if result["fixture_close"] is not None
            else "passive closure not verified",
        }
        cleanup(
            "fixture.close-record",
            lambda: publish_new_json(attempt / "fixture/close.json", publish_close),
        )
    if lease_entered and lease_context is not None:

        def release_lease() -> None:
            try:
                lease_context.__exit__(None, None, None)
                lease_result["status"] = "released"
            except BaseException as error:
                lease_result.update(status="failed", error=_error(error))
                raise

        if not cleanup("fixture.lease-release", release_lease):
            result["fixture_status"] = "failed"
    if lease_attempted:

        def record_lease() -> None:
            (attempt / "fixture").mkdir(mode=0o700, exist_ok=True)
            publish_new_json(attempt / "fixture/lease.json", lease_result)

        cleanup("fixture.lease-record", record_lease)

    prepared_sha: str | None = None

    def prepare_result() -> None:
        nonlocal prepared_sha
        _remaining(cleanup_deadline)
        prepared_sha = publish_new_json(attempt / "prepared-result.json", result)
        _remaining(cleanup_deadline)

    cleanup("bundle.prepare", prepare_result)

    if (
        not handoff.admitted
        and phone_acquired
        and phone is not None
        and session is None
    ):

        def authorize_release() -> None:
            _remaining(cleanup_deadline)
            if result["cleanup_errors"]:
                raise RuntimeError("; ".join(result["cleanup_errors"]))
            raw = fixture_session._read_bytes(attempt / "prepared-result.json")
            if prepared_sha is None or hashlib.sha256(raw).hexdigest() != prepared_sha:
                raise RuntimeError(
                    "prepared managed scan result changed before phone release"
                )
            _remaining(cleanup_deadline)

        result["cleanup_order"].append("phone.finish")
        try:
            result["phone_cleanup_errors"] = phone.finish_app_observation(
                primary, finalize_owned=authorize_release
            )
            result["phone_status"] = phone.document["status"]
        except BaseException as error:  # noqa: BLE001 -- preserve phone failure independently.
            result["phone_status"] = "failed"
            result["phone_cleanup_errors"].append(_error(error))
            if not isinstance(error, Exception):
                interruptions.append(error)

    cleanup("cleanup.complete", lambda: _remaining(cleanup_deadline))
    phone_ok = result["phone_status"] == "passed" or (
        session is not None and result["phone_status"] == "borrowed"
    )
    if (
        result["primary_error"] is None
        and not result["cleanup_errors"]
        and not result["phone_cleanup_errors"]
        and phone_ok
        and all(
            result[key] == "passed"
            for key in ("scenario_status", "session_status", "fixture_status")
        )
    ):
        result["status"] = "passed"
    else:
        result["host_gate_status"] = "failed"

    interruption = (
        primary
        if primary is not None and not isinstance(primary, Exception)
        else next(iter(interruptions), None)
    )
    try:
        path = publish_scan_bundle(
            attempt,
            result,
            deadline=cleanup_deadline if result["status"] == "passed" else None,
            scene=scene,
            session_root=None if session is None else session.attempt,
        )
    except BaseException as publication:
        if interruption is not None:
            interruption.add_note("managed scan publication: " + _error(publication))
            raise interruption from publication
        publication.add_note(
            f"managed scan primary={result['primary_error']}; cleanup={result['cleanup_errors']}; "
            f"phone={result['phone_status']}; phone cleanup={result['phone_cleanup_errors']}"
        )
        raise
    if interruption is not None:
        interruption.add_note(f"managed scan evidence: {path}")
        raise interruption
    return path


def add_fixture_arguments(parser: argparse.ArgumentParser) -> None:
    """Attach the shared explicit physical fixture arguments."""
    parser.add_argument("--fixture-contract", type=Path, required=True)
    parser.add_argument("--fixture-profile", type=Path, required=True)
    parser.add_argument("--fixture-port", required=True)
    parser.add_argument(
        "--fixture-resource-identity",
        required=True,
        help="explicit canonical jlink:<serial> or nrf-usb:<serial>; no port-only identity",
    )


def build_android_parser(surface: Surface = "rn") -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=f"Run one of the managed RF scenes on {surface.upper()} Android."
    )
    parser.add_argument("--device", required=True)
    if surface == "tauri":
        parser.add_argument("--app-id", default=DEFAULT_TAURI_APP_ID)
        parser.add_argument("--activity", default=DEFAULT_TAURI_ACTIVITY)
    elif surface == "flutter":
        parser.add_argument(
            "--app-id", default="dev.blengine.flutter.flutter_bleng_host"
        )
        parser.add_argument(
            "--activity",
            default="dev.blengine.flutter.flutter_bleng_host.MainActivity",
        )
    else:
        parser.add_argument("--app-id", required=True)
        parser.add_argument("--activity", required=True)
    parser.add_argument("--apk", type=Path, required=True)
    parser.add_argument("--apk-sha256", required=True)
    add_fixture_arguments(parser)
    parser.add_argument("--output", type=Path, required=True)
    add_journal_argument(parser)
    parser.add_argument("--timeout", type=float, default=480.0)
    parser.add_argument("--cleanup-seconds", type=float, default=90.0)
    parser.add_argument("--authorize-install", action="store_true", required=True)
    parser.add_argument("--authorize-fixture-start", action="store_true", required=True)
    parser.add_argument(
        "--authorize-bluetooth-permissions", action="store_true", required=True
    )
    parser.add_argument("--use-root", action="store_true")
    parser.add_argument(
        "--scene",
        choices=tuple(SCENES),
        default=SCAN_SCENE.name,
    )
    return parser


def _run_parsed(
    surface: Surface,
    args: argparse.Namespace,
    *,
    session: AndroidSceneSession | None,
) -> int:
    scene = SCENES[args.scene]
    tag = {
        "rn": "formal_android_managed_scene",
        "tauri": "formal_tauri_android_managed_scene",
        "flutter": "formal_flutter_android_managed_scene",
    }[surface]
    prefix = {
        "rn": "formal_rn",
        "tauri": "formal_tauri_android",
        "flutter": "formal_flutter_android",
    }[surface]
    try:
        with reporter(
            scene.name,
            prefix=prefix,
            output=args.output.absolute(),
            journal=args.progress_journal,
        ) as progress:
            result_path = run_android_scene(
                surface=surface,
                device=args.device,
                app_id=args.app_id,
                activity=args.activity,
                apk=args.apk.absolute(),
                apk_sha256=args.apk_sha256,
                fixture_contract=args.fixture_contract.absolute(),
                fixture_profile=args.fixture_profile.absolute(),
                fixture_port=args.fixture_port,
                fixture_resource_identity=args.fixture_resource_identity,
                output_root=args.output.absolute(),
                timeout=args.timeout,
                cleanup_seconds=args.cleanup_seconds,
                authorize_install=args.authorize_install,
                authorize_fixture_start=args.authorize_fixture_start,
                authorize_bluetooth_permissions=args.authorize_bluetooth_permissions,
                use_root=args.use_root,
                cwd=PROJECT_ROOT,
                scene=scene,
                progress=progress,
                session=session,
            )
        verified = verify_scan_bundle(
            result_path.parent,
            session_root=None if session is None else session.attempt,
        )
        if verified["scope"] != scene.scope("android"):
            raise ValueError(
                f"verified bundle scope differs from the {scene.name} scene"
            )
    except (
        OSError,
        ValueError,
        TypeError,
        RuntimeError,
        subprocess.SubprocessError,
    ) as error:
        print(f"{tag}=failed error={error}", file=sys.stderr)
        return 2
    passed = verified["status"] == "passed"
    print(
        f"{tag}={verified['status']} scene={scene.name} "
        f"scope={verified['scope']} host_gate={verified['host_gate_status']} "
        f"rf={verified['rf']} result={result_path}",
        file=sys.stdout if passed else sys.stderr,
        flush=True,
    )
    return 0 if passed else 2


def run_android_cli(surface: Surface, argv: Sequence[str] | None = None) -> int:
    args = build_android_parser(surface).parse_args(argv)
    return _run_parsed(surface, args, session=None)


def _published_bundles(outcomes: Sequence[seq.SceneOutcome]) -> list[Path]:
    bundles: list[Path] = []
    for outcome in outcomes:
        if outcome.code != 0:
            continue
        found = [
            child
            for child in outcome.root.iterdir()
            if child.is_dir() and (child / "result.json").is_file()
        ]
        if len(found) != 1:
            raise seq.SceneSequenceError(
                f"{outcome.scene} published {len(found)} evidence bundles"
            )
        bundles.append(found[0])
    return bundles


def run_android_sequence_cli(
    surface: Surface, argv: Sequence[str] | None = None
) -> int:
    output, arguments = seq.parse(
        argv,
        description=f"Run managed RF scenes on {surface.upper()} Android in one batched session.",
    )
    tier, forwarded = seq.take_flag(arguments, seq.TIER_FLAG)
    only, forwarded = seq.take_flag(forwarded, seq.ONLY_FLAG)
    if tier is not None:
        base_order = seq.select_tier(seq.ORDER, tier)
        scenes = seq.select_order(base_order, only)
    elif only is not None:
        scenes = seq.select_order(seq.ORDER, only)
    else:
        scenes = seq.select_tier(seq.ORDER, None)
    seq.create_root(output)
    parse_args = list(forwarded)
    if seq.flag_value(parse_args, seq.OUTPUT_FLAG) is None:
        parse_args.extend([seq.OUTPUT_FLAG, str(output)])
    parsed = build_android_parser(surface).parse_args(parse_args)
    if not (math.isfinite(parsed.timeout) and 0 < parsed.timeout <= MAX_TOTAL_SECONDS):
        raise ValueError(
            f"timeout must be finite, positive and at most {MAX_TOTAL_SECONDS} seconds"
        )
    session_timeout = seq.session_budget(
        scenes,
        parsed.timeout,
        preparation_seconds=MINIMUM_SCENARIO_SECONDS,
        max_total=MAX_TOTAL_SECONDS,
    )
    session = open_android_session(
        device=parsed.device,
        app_id=parsed.app_id,
        activity=parsed.activity,
        apk=parsed.apk.absolute(),
        apk_sha256=parsed.apk_sha256,
        output_root=output,
        timeout=session_timeout,
        authorize_install=parsed.authorize_install,
        authorize_fixture_start=parsed.authorize_fixture_start,
        authorize_bluetooth_permissions=parsed.authorize_bluetooth_permissions,
        use_root=parsed.use_root,
        cwd=PROJECT_ROOT,
        tauri_apk=(surface == "tauri"),
        flutter_apk=(surface == "flutter"),
    )
    try:
        outcomes = seq.run_sequence(
            output=output,
            arguments=forwarded,
            order=scenes,
            run=lambda scene_argv: _run_parsed(
                surface,
                build_android_parser(surface).parse_args(scene_argv),
                session=session,
            ),
            preparation_seconds=MINIMUM_SCENARIO_SECONDS,
        )
    except BaseException as primary:
        try:
            document = close_android_session(session)
            if document.get("status") != "released" or document.get("cleanup_errors"):
                primary.add_note(f"Android session cleanup failed: {document}")
        except BaseException as cleanup:  # noqa: BLE001 -- preserve the sequence error
            primary.add_note("Android session cleanup: " + _error(cleanup))
        raise
    document = close_android_session(session)
    code = seq.report(outcomes, scenes, output)
    if document.get("status") != "released" or document.get("cleanup_errors"):
        print(
            f"session=failed status={document.get('status')} cleanup={document.get('cleanup_errors')}",
            file=sys.stderr,
        )
        return 2
    try:
        verify_android_session(
            session.attempt,
            _published_bundles(outcomes),
            require_bound=all(outcome.code == 0 for outcome in outcomes),
        )
    except ScanEvidenceError as error:
        print(f"session=failed error={error}", file=sys.stderr)
        return 2
    print(
        f"session=released scenes={len(outcomes)} evidence={session.attempt}",
        flush=True,
    )
    return code


__all__ = [
    "DEFAULT_TAURI_ACTIVITY",
    "DEFAULT_TAURI_APP_ID",
    "MAX_CLEANUP_SECONDS",
    "MAX_TOTAL_SECONDS",
    "MINIMUM_SCENARIO_SECONDS",
    "AndroidSceneSession",
    "add_fixture_arguments",
    "build_android_parser",
    "close_android_session",
    "open_android_session",
    "run_android_cli",
    "run_android_scene",
    "run_android_sequence_cli",
]
