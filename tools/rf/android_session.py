"""Batched Android RF session lifecycle (`AndroidSceneSession`).

Mirrors `IosSceneSession` in `tools.react_native.bleng_ios_scan`: freezes the candidate APK,
acquires the phone lease, prepares the Android Bluetooth permission scope, and installs/launches
the candidate APK *once* for an entire scene sequence. Each scene still owns its own fixture
session, evidence root, and sealed bundle; `close_android_session` stops the app, restores
permissions, releases the phone lease once, and writes `session.json` for `verify_android_session`.
"""

from __future__ import annotations

import math
import time
import uuid
from collections import deque
from dataclasses import dataclass
from pathlib import Path
from traceback import format_exception_only
from typing import Any

from tools.io.capture import publish_new_json
from tools.io.evidence_io import freeze_file
from tools.platform.android.bluetooth_permissions import (
    AndroidBluetoothPermissionScope,
)
from tools.platform.android.candidate import AndroidCandidateOwner
from tools.platform.android.native_host import validate_android_inputs
from tools.platform.android.state_control import AndroidRadioController
from tools.rf.evidence import (
    ANDROID_SESSION_SCOPE,
    require_flutter_android_apk,
    require_release_apk,
    require_tauri_android_apk,
)

MAX_TOTAL_SECONDS = 2400
MAX_CLEANUP_SECONDS = 120

# Android `AppScanStats` limits each UID to 5 `startScan` calls per 30 s window before
# silently downgrading the 6th start to opportunistic (zero callbacks). Fast in-process
# drivers can complete 5 recovery cycles in ~12 s, so pace scan starts against a 32 s
# UID-level sliding window without weakening the backend's own `ScanThrottle`.
_ANDROID_SCAN_LIMIT = 5
_ANDROID_SCAN_WINDOW_SECONDS = 32.0
_ANDROID_SCAN_STARTS: dict[tuple[str, str], deque[float]] = {}


def pace_android_scan_start(device: str, app_id: str) -> None:
    key = (device, app_id)
    starts = _ANDROID_SCAN_STARTS.setdefault(key, deque())
    now = time.monotonic()
    while starts and now - starts[0] >= _ANDROID_SCAN_WINDOW_SECONDS:
        starts.popleft()
    if len(starts) >= _ANDROID_SCAN_LIMIT:
        wait = _ANDROID_SCAN_WINDOW_SECONDS - (now - starts[0])
        if wait > 0:
            time.sleep(wait)
        now = time.monotonic()
        while starts and now - starts[0] >= _ANDROID_SCAN_WINDOW_SECONDS:
            starts.popleft()
    starts.append(now)


@dataclass
class AndroidSceneSession:
    """One APK freeze/install/launch, one permission scope, and one phone lease for several scenes."""

    session_id: str
    app_id: str
    activity: str
    apk_sha256: str
    frozen: Path
    phone: AndroidRadioController
    permission_scope: AndroidBluetoothPermissionScope
    candidate: AndroidCandidateOwner
    attempt: Path
    deadline: float
    scenes_run: int = 0


def _error(error: BaseException) -> str:
    return "".join(format_exception_only(error, show_group=True)).strip()


def open_android_session(
    *,
    device: str,
    app_id: str,
    activity: str,
    apk: Path,
    apk_sha256: str,
    output_root: Path,
    timeout: float,
    authorize_install: bool,
    authorize_fixture_start: bool,
    authorize_bluetooth_permissions: bool,
    use_root: bool,
    cwd: Path,
    tauri_apk: bool = False,
    flutter_apk: bool = False,
) -> AndroidSceneSession:
    """Freeze, grant permissions, install, launch, and lease once for a whole batched Android sequence."""
    if not (authorize_install is True and authorize_fixture_start is True):
        raise ValueError(
            "explicit App install and fixture startup authorization required"
        )
    if authorize_bluetooth_permissions is not True:
        raise ValueError(
            "explicit BLUETOOTH_SCAN/CONNECT permission authorization required"
        )
    if type(use_root) is not bool:
        raise ValueError("root must be an explicit bool")
    if (
        type(timeout) not in (int, float)
        or not math.isfinite(timeout)
        or not 0 < timeout <= MAX_TOTAL_SECONDS
    ):
        raise ValueError(
            f"timeout must be finite, positive and at most {MAX_TOTAL_SECONDS} seconds"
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
    session_id = str(uuid.uuid4())
    attempt = output_root / "session" / session_id
    attempt.mkdir(parents=True, mode=0o700, exist_ok=False)
    frozen = attempt / "candidate.apk"
    freeze_file(
        apk,
        frozen,
        expected_sha256=apk_sha256,
        deadline=deadline,
        expected_name="candidate.apk",
    )
    if tauri_apk:
        require_tauri_android_apk(frozen, deadline)
    elif flutter_apk:
        require_flutter_android_apk(frozen, deadline)
    else:
        require_release_apk(frozen, deadline)

    phone = AndroidRadioController(device, session_id, attempt / "phone.json")
    phone.acquire()
    permission_scope: AndroidBluetoothPermissionScope | None = None
    candidate: AndroidCandidateOwner | None = None
    try:
        (attempt / "platform").mkdir(mode=0o700, exist_ok=True)
        permission_scope = AndroidBluetoothPermissionScope(
            device=device,
            run_id=session_id,
            evidence_path=attempt / "platform/permission-scope.json",
            package=app_id,
            phone_guard=phone.require_owner,
            use_root=use_root,
        )
        permission_scope.prep()
        candidate = AndroidCandidateOwner(
            apk=frozen,
            expected_sha256=apk_sha256,
            package=app_id,
            activity=activity,
            phone=phone,
            serial=device,
            run_id=session_id,
            session_id=session_id,
            attempt=attempt / "candidate",
            cwd=cwd,
            deadline=deadline,
            test_only=False,
            use_root=use_root,
            driver_runs_in_app_process=True,
        )
        candidate.install_and_launch()
    except BaseException as exc:
        cleanup_deadline = time.monotonic() + MAX_CLEANUP_SECONDS
        if candidate is not None:
            try:
                candidate.finalize(
                    exc, deadline=cleanup_deadline, release_retained=True
                )
            except BaseException:  # noqa: BLE001, S110
                pass
        if permission_scope is not None and not permission_scope.finished:
            try:
                permission_scope.finish(exc)
            except BaseException:  # noqa: BLE001, S110
                pass
        try:
            phone.finish_app_observation(exc, finalize_owned=lambda: None)
        except BaseException:  # noqa: BLE001, S110
            pass
        raise

    return AndroidSceneSession(
        session_id=session_id,
        app_id=app_id,
        activity=activity,
        apk_sha256=apk_sha256,
        frozen=frozen,
        phone=phone,
        permission_scope=permission_scope,
        candidate=candidate,
        attempt=attempt,
        deadline=deadline,
    )


def close_android_session(
    session: AndroidSceneSession, *, cleanup_seconds: float = MAX_CLEANUP_SECONDS
) -> dict[str, Any]:
    """Stop the session's App, restore permissions, and release its lease once."""
    deadline = time.monotonic() + cleanup_seconds
    errors: list[str] = []
    try:
        session.candidate.finalize(None, deadline=deadline, release_retained=True)
    except BaseException as error:  # noqa: BLE001
        errors.append("candidate.finalize: " + _error(error))
    if not session.permission_scope.finished:
        try:
            perm_errors = session.permission_scope.finish(None)
            if perm_errors:
                errors.extend(f"permissions.restore: {item}" for item in perm_errors)
        except BaseException as error:  # noqa: BLE001
            errors.append("permissions.restore: " + _error(error))
    try:
        phone_errors = session.phone.finish_app_observation(
            None, finalize_owned=lambda: None
        )
        if phone_errors:
            errors.extend(f"phone.finish: {item}" for item in phone_errors)
    except BaseException as error:  # noqa: BLE001
        errors.append("phone.finish: " + _error(error))
    journal = session.phone.document
    document = {
        "schema_version": 1,
        "scope": ANDROID_SESSION_SCOPE,
        "session_id": session.session_id,
        "device": journal.get("device"),
        "app_id": session.app_id,
        "apk_sha256": session.apk_sha256,
        "status": "released"
        if not errors and journal.get("status") == "passed"
        else "failed",
        "cleanup_errors": errors,
        "phone": {
            "path": str(session.phone.path),
            "status": journal.get("status"),
        },
    }
    publish_new_json(session.attempt / "session.json", document)
    return document
