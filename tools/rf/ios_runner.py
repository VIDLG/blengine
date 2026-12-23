"""Batched iOS RF session lifecycle (`IosSceneSession`) for RN, Flutter, and Tauri."""

from __future__ import annotations

import math
import plistlib
import re
import shutil
import time
import uuid
from dataclasses import dataclass
from pathlib import Path
from traceback import format_exception_only
from typing import Any

from tools.io import evidence_io
from tools.io.capture import publish_new_json
from tools.platform.ios.app_artifact import fingerprint
from tools.platform.ios.candidate import IosCandidateOwner
from tools.platform.ios.device import canonical_physical_udid
from tools.platform.ios.display import require_awake_display
from tools.platform.ios.preflight import RN_HOST_SCHEME
from tools.platform.ios.radio_lease import SCAN_OBSERVATION_SCOPE, IosRadioLease
from tools.rf.evidence import IOS_SESSION_SCOPE, MAX_JSON_BYTES

PROJECT_ROOT = Path(__file__).resolve().parents[2]

MAX_TOTAL_SECONDS = 2700
MAX_CLEANUP_SECONDS = 120
MINIMUM_SCENARIO_SECONDS = 120.0
CLEANUP_SECONDS = 90.0
RELEASE_FLAG = "--release-retained-app"
RECLAIM_FLAG = "--release-before-install"

DEFAULT_RN_IOS_APP = (
    PROJECT_ROOT
    / "tests/consumers/react-native-bleng/ios/build/device-derived"
    / f"Build/Products/Debug-iphoneos/{RN_HOST_SCHEME}.app"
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


def app_identity(app: Path) -> tuple[str, str]:
    info = plistlib.loads(evidence_io.read_small(app / "Info.plist", MAX_JSON_BYTES))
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
    if fingerprint(source, require_current=lambda: _remaining(deadline)) != expected:
        raise RuntimeError("candidate App tree differs from the reviewed fingerprint")
    _remaining(deadline)
    try:
        shutil.copytree(source, destination, symlinks=True)
    except (OSError, shutil.Error) as error:
        raise RuntimeError(
            f"candidate App tree could not be frozen: {error}"
        ) from error
    if (
        fingerprint(destination, require_current=lambda: _remaining(deadline))
        != expected
    ):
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
    device = canonical_physical_udid(device)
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
            owned_candidate = candidate
            owned_exc = exc

            def finalize_owned() -> None:
                owned_candidate.finalize(
                    owned_exc, deadline=cleanup_deadline, release_retained=True
                )
        else:

            def finalize_owned() -> None:
                return None

        try:
            for failure in phone.finish_observation(exc, finalize_owned=finalize_owned):
                exc.add_note(failure)
        except BaseException as cleanup_err:  # noqa: BLE001 -- preserve the admission failure
            exc.add_note(f"phone.finish: {cleanup_err}")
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
    session: IosSceneSession,
    *,
    cleanup_seconds: float = MAX_CLEANUP_SECONDS,
    primary_error: BaseException | None = None,
) -> dict[str, Any]:
    """Terminate the session's App and release its lease once, recording the release."""
    deadline = time.monotonic() + cleanup_seconds
    errors: list[str] = []
    try:
        errors.extend(
            session.phone.finish_observation(
                primary_error,
                finalize_owned=lambda: session.candidate.finalize(
                    primary_error, deadline=deadline, release_retained=True
                ),
            )
        )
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
    publish_new_json(session.attempt / "phone-release.json", document)
    return document
