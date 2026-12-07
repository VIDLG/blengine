"""Unified 18-scene managed iOS RF runner for both React Native and Tauri (`surface="rn"|"tauri"`).

Single source of truth for:
- `IosSceneSession`, `open_ios_session`, `close_ios_session` (batched session lifecycle)
- `validate_ios_inputs`, `run_ios_scene` (fixture admission, in-process driver, sealed evidence)
- `build_ios_parser`, `run_ios_cli`, `run_ios_sequence_cli` (single-scene & batched sequence CLI)
"""

from __future__ import annotations

import argparse
import hashlib
import math
import os
import plistlib
import re
import shutil
import subprocess
import sys
import time
import uuid
from collections.abc import Callable, Sequence
from dataclasses import asdict, dataclass
from pathlib import Path
from traceback import format_exception_only
from typing import Any

from tests.peripherals.nrf52840 import fixture_session
from tests.peripherals.nrf52840.direct_fixture import (
    AdvertisingCloseReceipt,
    DirectFixture,
    FixtureConstructionError,
)
from tests.peripherals.nrf52840.resource_lease import canonical_identity, port_lease
from tools.io.capture import publish_new_json
from tools.platform.ios.app_artifact import fingerprint
from tools.platform.ios.candidate import IosCandidateOwner
from tools.platform.ios.device import canonical_physical_udid
from tools.platform.ios.display import DisplayAsleepError, require_awake_display
from tools.platform.ios.preflight import development_signing
from tools.platform.ios.radio_lease import SCAN_OBSERVATION_SCOPE, IosRadioLease
from tools.rf import sequence as seq
from tools.rf.evidence import (
    IOS_SESSION_SCOPE,
    SCAN_SCENE,
    SCENES,
    ScanEvidenceError,
    SceneEvidence,
    publish_scan_bundle,
    verify_ios_session,
    verify_scan_bundle,
)
from tools.rf.fixture import preflight_fixture
from tools.rf.inproc_driver import (
    IOS_SURFACE_SPECS,
    InProcessIosSceneDriver,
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
    run_prepared_scene,
)
from tools.rf.targets import advertising_manufacturer_data, derive_scene_targets

PROJECT_ROOT = Path(__file__).resolve().parents[2]

MAX_TOTAL_SECONDS = 2700
MAX_CLEANUP_SECONDS = 120
MINIMUM_SCENARIO_SECONDS = 120.0
CLEANUP_SECONDS = 90.0
POST_CONNECT_FAILURE_SETTLE_SECONDS = 12.0
RELEASE_FLAG = "--release-retained-app"
RECLAIM_FLAG = "--release-before-install"

DEFAULT_RN_IOS_APP = (
    PROJECT_ROOT
    / "tests/consumers/react-native-bleng/ios/build/device-derived"
    / "Build/Products/Debug-iphoneos/BleHubBlengHost.app"
)


@dataclass
class IosSceneSession:
    """One App install/launch, one phone lease, and one native boot shared across a sequence."""

    session_id: str
    app_id: str
    app_tree_sha256: str
    frozen: Path
    display: dict[str, Any]
    phone: IosRadioLease
    candidate: IosCandidateOwner
    attempt: Path
    deadline: float
    scenes_run: int = 0


def _remaining(deadline: float) -> float:
    remaining = deadline - time.monotonic()
    if not math.isfinite(remaining) or remaining <= 0:
        raise TimeoutError("managed iOS RF deadline exceeded")
    return remaining


def _error(error: BaseException) -> str:
    return "".join(format_exception_only(error, show_group=True)).strip()


def _app_identity(app: Path) -> tuple[str, str]:
    info = plistlib.loads((app / "Info.plist").read_bytes())
    if type(info) is not dict:
        raise ValueError("App Info.plist is not a dictionary")
    bundle_id, executable = (
        info.get("CFBundleIdentifier"),
        info.get("CFBundleExecutable"),
    )
    if type(bundle_id) is not str or not bundle_id:
        raise ValueError("App Info.plist does not declare a bundle identifier")
    if type(executable) is not str or not executable:
        raise ValueError("App Info.plist does not declare an executable")
    return bundle_id, executable


def validate_ios_inputs(
    *,
    device: str,
    app: Path,
    app_tree_sha256: str,
    app_id: str,
    executable: str,
    team: str,
    identity: str,
    output_root: Path,
    cwd: Path,
    deadline: float,
) -> None:
    """Reject anything that is not an explicit physical device + frozen signed App."""
    canonical_physical_udid(device)
    if (
        not isinstance(app, Path)
        or not app.is_absolute()
        or app.is_symlink()
        or not app.is_dir()
        or app.suffix != ".app"
        or not (app / "Info.plist").is_file()
    ):
        raise ValueError("an explicit absolute frozen device .app is required")
    if (
        type(app_tree_sha256) is not str
        or re.fullmatch(r"[0-9a-f]{64}", app_tree_sha256) is None
    ):
        raise ValueError("reviewed lowercase App tree SHA256 required")
    if (
        type(app_id) is not str
        or re.fullmatch(r"[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+", app_id) is None
    ):
        raise ValueError("explicit canonical App bundle identifier required")
    if (
        type(executable) is not str
        or re.fullmatch(r"[A-Za-z0-9_-]+(?: [A-Za-z0-9_-]+)*", executable) is None
    ):
        raise ValueError("explicit App executable name required")
    if type(team) is not str or re.fullmatch(r"[A-Z0-9]{10}", team) is None:
        raise ValueError("explicit 10-character signing team required")
    if type(identity) is not str or not identity.startswith("Apple Development:"):
        raise ValueError("an explicit Apple Development identity name is required")
    for name, path in (("output_root", output_root), ("cwd", cwd)):
        if not isinstance(path, Path) or not path.is_absolute() or path.is_symlink():
            raise ValueError(f"{name} must be an explicit absolute non-symlink path")
    _remaining(deadline)


def _freeze_app(
    source: Path, destination: Path, expected: str, deadline: float
) -> None:
    _remaining(deadline)
    try:
        shutil.copytree(source, destination, symlinks=True)
    except (OSError, shutil.Error) as error:
        raise RuntimeError(
            f"candidate App tree could not be frozen: {error}"
        ) from error
    if fingerprint(destination) != expected:
        raise RuntimeError("frozen App tree differs from the reviewed fingerprint")
    _remaining(deadline)


def open_ios_session(
    *,
    device: str,
    app: Path,
    app_tree_sha256: str,
    app_id: str,
    executable: str,
    team: str,
    identity: str,
    output_root: Path,
    timeout: float,
    authorize_install: bool,
    authorize_fixture_start: bool,
    cwd: Path,
    release_before_install: bool = False,
) -> IosSceneSession:
    """Freeze, install, launch, and lease once for an entire batched iOS RF sequence."""
    if not (authorize_install is True and authorize_fixture_start is True):
        raise ValueError(
            "explicit App install and fixture startup authorization required"
        )
    if (
        type(timeout) not in (int, float)
        or not math.isfinite(timeout)
        or not 0 < timeout <= MAX_TOTAL_SECONDS
    ):
        raise ValueError(
            f"timeout must be finite, positive and at most {MAX_TOTAL_SECONDS} seconds"
        )
    deadline = time.monotonic() + timeout
    validate_ios_inputs(
        device=device,
        app=app,
        app_tree_sha256=app_tree_sha256,
        app_id=app_id,
        executable=executable,
        team=team,
        identity=identity,
        output_root=output_root,
        cwd=cwd,
        deadline=deadline,
    )
    session_id = str(uuid.uuid4())
    attempt = output_root / "session" / session_id
    attempt.mkdir(parents=True, mode=0o700, exist_ok=False)
    frozen = attempt / "candidate.app"
    _freeze_app(app, frozen, app_tree_sha256, deadline)
    display: dict[str, Any] = require_awake_display(
        device, cwd=cwd, timeout=min(90.0, _remaining(deadline))
    )
    phone = IosRadioLease(
        device,
        session_id,
        attempt / "phone.json",
        scope=SCAN_OBSERVATION_SCOPE,
    )
    phone.acquire()
    candidate: IosCandidateOwner | None = None
    try:
        candidate = IosCandidateOwner(
            app=frozen,
            expected_sha256=app_tree_sha256,
            bundle_id=app_id,
            executable=executable,
            phone=phone,
            device=device,
            run_id=session_id,
            session_id=session_id,
            attempt=attempt / "candidate",
            cwd=cwd,
            deadline=deadline,
            release_running=release_before_install,
        )
        candidate.install_and_launch()
    except BaseException as exc:
        cleanup_deadline = time.monotonic() + MAX_CLEANUP_SECONDS
        if candidate is not None:
            try:
                candidate.finalize(
                    exc, deadline=cleanup_deadline, release_retained=True
                )
            except BaseException:  # noqa: BLE001, S110 -- preserve admission failure
                pass
        try:
            phone.finish_observation(exc, finalize_owned=lambda: None)
        except BaseException:  # noqa: BLE001, S110 -- preserve the admission failure
            pass
        raise
    return IosSceneSession(
        session_id=session_id,
        app_id=app_id,
        app_tree_sha256=app_tree_sha256,
        frozen=frozen,
        display=display,
        phone=phone,
        candidate=candidate,
        attempt=attempt,
        deadline=deadline,
    )


def close_ios_session(
    session: IosSceneSession, *, cleanup_seconds: float = MAX_CLEANUP_SECONDS
) -> dict[str, Any]:
    """Terminate the session's App and release its lease once, recording the release."""
    deadline = time.monotonic() + cleanup_seconds
    errors: list[str] = []
    try:
        session.candidate.finalize(None, deadline=deadline, release_retained=True)
    except BaseException as error:  # noqa: BLE001 -- the lease must still be released.
        errors.append("candidate.finalize: " + _error(error))
    try:
        session.phone.finish_observation(None, finalize_owned=lambda: None)
    except BaseException as error:  # noqa: BLE001 -- record, never hide.
        errors.append("phone.finish: " + _error(error))
    journal = session.phone.document
    document = {
        "schema_version": 1,
        "scope": IOS_SESSION_SCOPE,
        "session_id": session.session_id,
        "device": journal.get("device"),
        "app_id": session.app_id,
        "app_tree_sha256": session.app_tree_sha256,
        "status": "released"
        if not errors and journal.get("status") == "released"
        else "failed",
        "cleanup_errors": errors,
        "phone": {
            "path": str(session.phone.path),
            "status": journal.get("status"),
        },
    }
    publish_new_json(session.attempt / "session.json", document)
    return document


def run_ios_scene(
    *,
    surface: Surface = "rn",
    device: str,
    app: Path,
    app_tree_sha256: str,
    app_id: str,
    executable: str,
    team: str,
    identity: str,
    fixture_contract: Path,
    fixture_profile: Path,
    fixture_port: str,
    fixture_resource_identity: str,
    output_root: Path,
    timeout: float,
    cleanup_seconds: float,
    authorize_install: bool,
    authorize_fixture_start: bool,
    cwd: Path,
    release_retained_app: bool = False,
    release_before_install: bool = False,
    run_id: str | None = None,
    scene: SceneEvidence = SCAN_SCENE,
    progress: ProgressReporter | None = None,
    session: IosSceneSession | None = None,
) -> Path:
    """Run one managed 18-scene RF test on a physical iPhone for RN or Tauri."""
    if surface not in IOS_SURFACE_SPECS:
        raise ValueError(f"unsupported iOS surface: {surface!r}")
    if not isinstance(scene, SceneEvidence):
        raise TypeError("an actual managed scene descriptor is required")
    if authorize_install is not True or authorize_fixture_start is not True:
        raise ValueError(
            "explicit App install and fixture startup authorization required"
        )
    if type(release_retained_app) is not bool:
        raise ValueError("release_retained_app must be an explicit bool")
    if type(release_before_install) is not bool:
        raise ValueError("release_before_install must be an explicit bool")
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
    validate_ios_inputs(
        device=device,
        app=app,
        app_tree_sha256=app_tree_sha256,
        app_id=app_id,
        executable=executable,
        team=team,
        identity=identity,
        output_root=output_root,
        cwd=cwd,
        deadline=deadline,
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
    driver_kind = IOS_SURFACE_SPECS[surface][0]
    run_id = str(uuid.uuid4()) if run_id is None else run_id
    _remaining(deadline)
    attempt = output_root / run_id
    attempt.mkdir(parents=True, mode=0o700, exist_ok=False)
    request = {
        "schema_version": 1,
        "scope": scene.scope("ios"),
        "run_id": run_id,
        "device": device,
        "app_id": app_id,
        "executable": executable,
        "app_tree_sha256": app_tree_sha256,
        "team": team,
        "identity": identity,
        "driver_kind": driver_kind,
        "fixture_resource_identity": fixture_resource_identity,
        "fixture_port": fixture_port,
        "service_uuid": service_uuid,
        "authorize_install": True,
        "authorize_fixture_start": True,
        "timeout": timeout,
        "cleanup_seconds": cleanup_seconds,
        "fixture_pid": os.getpid(),
        "fixture_pgid": os.getpgid(0),
        "session_id": None if session is None else session.session_id,
    }
    publish_new_json(attempt / "request.json", request)
    result: dict[str, Any] = {
        "schema_version": 1,
        "scope": scene.scope("ios"),
        "run_id": run_id,
        "platform": "ios",
        "device": device,
        "app_id": app_id,
        "session_id": None if session is None else session.session_id,
        "app_tree_sha256": app_tree_sha256,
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
    phone: IosRadioLease | None = None
    phone_acquired = False
    candidate: IosCandidateOwner | None = None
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
    try:
        if session is None:
            frozen = attempt / "candidate.app"
            with phase_scope(progress, "candidate.freeze"):
                _freeze_app(app, frozen, app_tree_sha256, deadline)
            with phase_scope(progress, "phone.display"):
                try:
                    result["phone_display"] = require_awake_display(
                        device, cwd=cwd, timeout=min(90.0, _remaining(deadline))
                    )
                except DisplayAsleepError as asleep:
                    result["phone_display"] = asleep.state
                    raise
            phone = IosRadioLease(
                device,
                run_id,
                attempt / "phone.json",
                scope=SCAN_OBSERVATION_SCOPE,
            )
            with phase_scope(progress, "phone.acquire"):
                phone.acquire()
            phone_acquired = True
            _remaining(deadline)
        else:
            frozen = session.frozen
            phone = session.phone
            phone_acquired = True
            result["phone_display"] = session.display

        lease_context = port_lease(
            fixture_port, purpose=f"BLeng formal {surface} iOS managed scene"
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
            candidate = IosCandidateOwner(
                app=frozen,
                expected_sha256=app_tree_sha256,
                bundle_id=app_id,
                executable=executable,
                phone=phone,
                device=device,
                run_id=run_id,
                attempt=attempt / "candidate",
                cwd=cwd,
                deadline=deadline,
                release_running=release_before_install,
            )
            with phase_scope(progress, "app.install-launch"):
                candidate.install_and_launch()
        else:
            candidate = session.candidate

        subscription, gatt, service_data, local_name = derive_scene_targets(plan, scene)
        manufacturer_data = advertising_manufacturer_data(plan)
        is_fresh_install = session is None or session.scenes_run == 0
        run_prepared_scene(
            scene_driver=InProcessIosSceneDriver(
                surface=surface,
                scene=scene,
                device=device,
                app_id=app_id,
                app_path=frozen,
                output=attempt / "driver",
                cwd=cwd,
                fresh_install=is_fresh_install,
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
            deadline=time.monotonic() + min(_remaining(deadline), MAX_SCENE_SECONDS),
            cleanup_seconds=cleanup_seconds,
            scene=scene,
            handoff=handoff,
            release_retained_app=release_retained_app,
            session_owned=session is not None,
            progress=progress,
        )
        if session is not None:
            session.scenes_run += 1
    except BaseException as error:  # noqa: BLE001 -- retire owned scopes before propagating interruptions.
        primary = error
        result["primary_error"] = _error(error)
        if isinstance(error, FixtureConstructionError):
            result["cleanup_errors"].append(
                "platform.prepare: resource unwind unverified: " + _error(error)
            )
        if lease_attempted and not lease_entered:
            lease_result.update(status="failed", error=_error(error))
            result["fixture_status"] = "failed"
        if (
            lease_attempted
            and not lease_entered
            and isinstance(error, BaseExceptionGroup)  # noqa: F821
        ):
            result["cleanup_errors"].append(
                "fixture.lease-acquire: broker unwind unverified: " + _error(error)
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

    def close_fixture() -> None:
        assert fixture is not None
        if fixture_started:
            fixture.settle_no_peer(deadline=cleanup_deadline)
            receipt = fixture.stop_advertising_and_close(deadline=cleanup_deadline)
            if (
                type(receipt) is not AdvertisingCloseReceipt
                or receipt.session_id != run_id
                or receipt.resource_identity != fixture_resource_identity
            ):
                raise RuntimeError("foreign passive fixture close receipt")
            result["fixture_close"] = asdict(receipt)
            result["fixture_status"] = "passed" if fixture_start_verified else "failed"
        else:
            fixture.close_resources()
            if start_attempted:
                raise RuntimeError(
                    "failed fixture startup has no verified advertising-inactive receipt"
                )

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
                phone_status={
                    "released": "passed",
                    "held": "borrowed",
                    "quarantined": "quarantined",
                }.get(inner["phone_journal"]["status"], "failed"),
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
        if candidate is not None and session is None:
            cleanup(
                "candidate.finalize",
                lambda: candidate.finalize(primary, deadline=cleanup_deadline),
            )
        if fixture is not None:
            cleanup("fixture.close", close_fixture)
    elif primary is not None and phone is not None:
        if result["phone_status"] == "not_acquired":
            if session is not None:
                result["phone_status"] = "borrowed"
            else:
                observed = phone.document["status"]
                result["phone_status"] = (
                    observed
                    if observed
                    in ("released", "held", "passed", "failed", "quarantined")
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
        and session is None
        and phone is not None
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
            result["phone_cleanup_errors"] = phone.finish_observation(
                primary, finalize_owned=authorize_release
            )
            result["phone_status"] = {
                "released": "passed",
                "quarantined": "quarantined",
            }.get(phone.document["status"], "failed")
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
            f"managed scan primary={result['primary_error']}; cleanup={result['cleanup_errors']}; phone={result['phone_status']}"
        )
        raise
    if interruption is not None:
        interruption.add_note(f"managed scan evidence: {path}")
        raise interruption
    return path


def build_ios_parser(surface: Surface = "rn") -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=f"Run one of the managed RF scenes on {surface.upper()} iOS (physical iPhone)."
    )
    parser.add_argument("--device", required=True)
    if surface == "rn":
        parser.add_argument("--app", type=Path, default=DEFAULT_RN_IOS_APP)
    else:
        parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--app-tree-sha256", required=True)
    parser.add_argument("--app-id", help="defaults to the App's CFBundleIdentifier")
    parser.add_argument("--executable", help="defaults to the App's CFBundleExecutable")
    parser.add_argument("--team", help="defaults to the local Apple Development team")
    parser.add_argument(
        "--identity", help="defaults to the local Apple Development identity name"
    )
    parser.add_argument("--fixture-contract", type=Path, required=True)
    parser.add_argument("--fixture-profile", type=Path, required=True)
    parser.add_argument("--fixture-port", required=True)
    parser.add_argument("--fixture-resource-identity", required=True)
    parser.add_argument("--output", type=Path, required=True)
    add_journal_argument(parser)
    parser.add_argument("--timeout", type=float, default=1800.0)
    parser.add_argument("--cleanup-seconds", type=float, default=CLEANUP_SECONDS)
    parser.add_argument("--authorize-install", action="store_true", required=True)
    parser.add_argument("--authorize-fixture-start", action="store_true", required=True)
    parser.add_argument("--release-before-install", action="store_true")
    parser.add_argument("--release-retained-app", action="store_true")
    parser.add_argument(
        "--scene",
        choices=tuple(SCENES),
        default=SCAN_SCENE.name,
    )
    return parser


def _resolved(args: argparse.Namespace) -> tuple[Path, str, str, str, str]:
    app = args.app.absolute()
    app_id, executable = _app_identity(app)
    signing = development_signing(args.device)
    return (
        app,
        args.app_id or app_id,
        args.executable or executable,
        args.team or signing["team"],
        args.identity or signing["identity"],
    )


def release_always(arguments: Sequence[str]) -> list[str]:
    per_scene = list(arguments)
    for flag in (RELEASE_FLAG, RECLAIM_FLAG):
        if flag not in per_scene:
            per_scene.append(flag)
    return per_scene


def _run_parsed(
    surface: Surface,
    args: argparse.Namespace,
    *,
    session: IosSceneSession | None,
) -> int:
    scene = SCENES[args.scene]
    tag = {
        "rn": "formal_ios_managed_scene",
        "tauri": "formal_tauri_ios_managed_scene",
        "flutter": "formal_flutter_ios_managed_scene",
    }[surface]
    prefix = {
        "rn": "formal_rn",
        "tauri": "formal_tauri_ios",
        "flutter": "formal_flutter_ios",
    }[surface]
    try:
        app, app_id, executable, team, identity = _resolved(args)
        with reporter(
            scene.name,
            prefix=prefix,
            output=args.output.absolute(),
            journal=args.progress_journal,
        ) as progress:
            result_path = run_ios_scene(
                surface=surface,
                device=args.device,
                app=app,
                app_tree_sha256=args.app_tree_sha256,
                app_id=app_id,
                executable=executable,
                team=team,
                identity=identity,
                fixture_contract=args.fixture_contract.absolute(),
                fixture_profile=args.fixture_profile.absolute(),
                fixture_port=args.fixture_port,
                fixture_resource_identity=args.fixture_resource_identity,
                output_root=args.output.absolute(),
                timeout=args.timeout,
                cleanup_seconds=args.cleanup_seconds,
                authorize_install=args.authorize_install,
                authorize_fixture_start=args.authorize_fixture_start,
                cwd=PROJECT_ROOT,
                release_retained_app=args.release_retained_app,
                release_before_install=args.release_before_install,
                scene=scene,
                progress=progress,
                session=session,
            )
        verified = verify_scan_bundle(
            result_path.parent,
            session_root=None if session is None else session.attempt,
        )
        if verified["scope"] != scene.scope("ios"):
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
    if passed and session is not None and scene.name == "connect-failure":
        # CoreBluetooth `cancelPeripheralConnection:` on shutdown is async over XPC to
        # `bluetoothd`. In a batched in-process sequence, allow the pending LE initiator
        # to finish tearing down before the next scene advertises the same peripheral.
        time.sleep(POST_CONNECT_FAILURE_SETTLE_SECONDS)
    return 0 if passed else 2


def run_ios_cli(surface: Surface, argv: Sequence[str] | None = None) -> int:
    args = build_ios_parser(surface).parse_args(argv)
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


def run_ios_sequence_cli(surface: Surface, argv: Sequence[str] | None = None) -> int:
    output, arguments = seq.parse(
        argv,
        description=f"Run managed RF scenes on {surface.upper()} iOS in one batched session.",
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
    if seq.flag_value(forwarded, "--device") is None:
        raise seq.SceneSequenceError("the sequence requires an explicit --device")
    seq.create_root(output)
    forwarded = release_always(forwarded)
    parse_args = list(forwarded)
    if seq.flag_value(parse_args, seq.OUTPUT_FLAG) is None:
        parse_args.extend([seq.OUTPUT_FLAG, str(output)])
    parsed = build_ios_parser(surface).parse_args(parse_args)
    if not (math.isfinite(parsed.timeout) and 0 < parsed.timeout <= MAX_TOTAL_SECONDS):
        raise ValueError(
            f"timeout must be finite, positive and at most {MAX_TOTAL_SECONDS} seconds"
        )
    app, app_id, executable, team, identity = _resolved(parsed)
    session_timeout = seq.session_budget(
        scenes,
        parsed.timeout,
        preparation_seconds=MINIMUM_SCENARIO_SECONDS + CLEANUP_SECONDS,
        max_total=MAX_TOTAL_SECONDS,
    )
    session = open_ios_session(
        device=parsed.device,
        app=app,
        app_tree_sha256=parsed.app_tree_sha256,
        app_id=app_id,
        executable=executable,
        team=team,
        identity=identity,
        output_root=output,
        timeout=session_timeout,
        authorize_install=parsed.authorize_install,
        authorize_fixture_start=parsed.authorize_fixture_start,
        cwd=PROJECT_ROOT,
        release_before_install=parsed.release_before_install,
    )
    document: dict[str, object] | None = None
    try:
        outcomes = seq.run_sequence(
            output=output,
            arguments=forwarded,
            order=scenes,
            run=lambda scene_argv: _run_parsed(
                surface,
                build_ios_parser(surface).parse_args(scene_argv),
                session=session,
            ),
            preparation_seconds=MINIMUM_SCENARIO_SECONDS + CLEANUP_SECONDS,
        )
    finally:
        document = close_ios_session(session)
    code = seq.report(outcomes, scenes, output)
    assert document is not None
    if document.get("status") != "released":
        print(f"session=failed status={document.get('status')}", file=sys.stderr)
        return 2
    try:
        verify_ios_session(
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
    "CLEANUP_SECONDS",
    "DEFAULT_RN_IOS_APP",
    "MAX_CLEANUP_SECONDS",
    "MAX_TOTAL_SECONDS",
    "MINIMUM_SCENARIO_SECONDS",
    "POST_CONNECT_FAILURE_SETTLE_SECONDS",
    "RECLAIM_FLAG",
    "RELEASE_FLAG",
    "IosSceneSession",
    "build_ios_parser",
    "close_ios_session",
    "open_ios_session",
    "release_always",
    "run_ios_cli",
    "run_ios_scene",
    "run_ios_sequence_cli",
    "validate_ios_inputs",
]
