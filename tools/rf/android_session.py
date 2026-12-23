"""Batched Android RF session lifecycle (`AndroidSceneSession`).

Mirrors `IosSceneSession` in `tools.react_native.bleng_ios_scan`: freezes the candidate APK,
acquires the phone lease, prepares the Android Bluetooth permission scope, and installs/launches
the candidate APK *once* for an entire scene sequence. Each scene still owns its own fixture
session, evidence root, and sealed bundle; `close_android_session` stops the app, restores
permissions, releases the phone lease once, and records phone release status for `tools.rf.evidence`.
"""

from __future__ import annotations

import math
import re
import time
import uuid
from collections import deque
from dataclasses import dataclass
from pathlib import Path
from traceback import format_exception_only
from typing import Any

from tools.io.capture import publish_new_json
from tools.io.evidence_io import freeze_file
from tools.platform.android import app_ipc as android_ipc
from tools.platform.android.bluetooth_permissions import (
    AndroidBluetoothPermissionScope,
)
from tools.platform.android.candidate import AndroidCandidateOwner, PinnedCleanup
from tools.platform.android.state_control import AndroidRadioController
from tools.rf.evidence import (
    ANDROID_SESSION_SCOPE,
    require_flutter_android_apk,
    require_release_apk,
    require_tauri_android_apk,
)

MAX_TOTAL_SECONDS = 2400
MAX_CLEANUP_SECONDS = 120
MINIMUM_SCENARIO_SECONDS = 30.0
DEFAULT_TAURI_APP_ID = android_ipc.APP
DEFAULT_TAURI_ACTIVITY = f"{android_ipc.APP}.MainActivity"

_SERIAL = re.compile(r"[A-Za-z0-9_.:-]+")
_PACKAGE = re.compile(r"[A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z][A-Za-z0-9_]*)+")
_ACTIVITY = re.compile(r"[A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z][A-Za-z0-9_$]*)+")
_SHA256 = re.compile(r"[0-9a-f]{64}")


def validate_android_inputs(
    *,
    device: str,
    app_id: str,
    activity: str,
    apk: Path,
    apk_sha256: str,
    output_root: Path,
    cwd: Path,
) -> None:
    """Refuse a run whose identities are not explicit, canonical and local."""
    if type(device) is not str or _SERIAL.fullmatch(device) is None:
        raise ValueError("an explicit canonical Android serial is required")
    if type(app_id) is not str or _PACKAGE.fullmatch(app_id) is None:
        raise ValueError("an explicit canonical Android package is required")
    if type(activity) is not str or _ACTIVITY.fullmatch(activity) is None:
        raise ValueError("an explicit fully qualified Android activity is required")
    if not isinstance(apk, Path) or not apk.is_absolute():
        raise ValueError("an absolute APK path is required")
    if apk.is_symlink() or not apk.is_file():
        raise ValueError(f"missing APK: {apk}")
    if apk.suffix != ".apk":
        raise ValueError("the candidate artifact must be an .apk")
    if type(apk_sha256) is not str or _SHA256.fullmatch(apk_sha256) is None:
        raise ValueError("reviewed lowercase APK SHA256 required")
    for name, path in (("output_root", output_root), ("cwd", cwd)):
        if not isinstance(path, Path) or not path.is_absolute() or path.is_symlink():
            raise ValueError(f"{name} must be an absolute non-symlink path")


# Android `AppScanStats` limits each UID to 5 `startScan` calls per 30 s window before
# silently downgrading the 6th start to opportunistic (zero callbacks). Fast in-process
# drivers can complete 5 recovery cycles in ~12 s, so pace scan starts against a 32 s
# UID-level sliding window without weakening the backend's own `ScanThrottle`.
_ANDROID_SCAN_LIMIT = 5
_ANDROID_SCAN_WINDOW_SECONDS = 32.0
_ANDROID_SCAN_STARTS: dict[tuple[str, str], deque[float]] = {}


def pace_android_scan_start(
    device: str, app_id: str, *, deadline: float | None = None, reserve: bool = True
) -> None:
    """Wait for capacity. Before a short DK window, only IPC reserves the scan."""
    if deadline is not None and (
        type(deadline) not in (int, float) or not math.isfinite(deadline)
    ):
        raise ValueError("finite absolute scan deadline required")
    key = (device, app_id)
    starts = _ANDROID_SCAN_STARTS.setdefault(key, deque())
    now = time.monotonic()
    while starts and now - starts[0] >= _ANDROID_SCAN_WINDOW_SECONDS:
        starts.popleft()
    if len(starts) >= _ANDROID_SCAN_LIMIT:
        wait = _ANDROID_SCAN_WINDOW_SECONDS - (now - starts[0])
        if deadline is not None and now + wait >= deadline:
            raise TimeoutError("Android scan pacing would exceed the scene deadline")
        if wait > 0:
            time.sleep(wait)
        now = time.monotonic()
        while starts and now - starts[0] >= _ANDROID_SCAN_WINDOW_SECONDS:
            starts.popleft()
    if deadline is not None and now >= deadline:
        raise TimeoutError("Android scan pacing exceeded the scene deadline")
    if reserve:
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


def _finish_phone(
    phone: AndroidRadioController,
    candidate: AndroidCandidateOwner | None,
    permissions: AndroidBluetoothPermissionScope | None,
    primary: BaseException | None,
    *,
    deadline: float,
    pinned_cleanup: PinnedCleanup | None = None,
) -> list[str]:
    def finalize_owned() -> None:
        # The controller checks ownership before this callback and retains the
        # lock if it raises. Always attempt restoration even if the App moved.
        failures: list[str] = []
        if candidate is not None:
            try:
                candidate.finalize(
                    primary,
                    deadline=deadline,
                    release_retained=True,
                    pinned_cleanup=pinned_cleanup,
                )
            except BaseException as error:  # noqa: BLE001 -- still restore permissions
                failures.append("candidate.finalize: " + _error(error))
        if permissions is not None:
            try:
                if permissions.finished:
                    if permissions.document["status"] != "passed":
                        failures.append(
                            f"permissions.restore: {permissions.document['status']}"
                        )
                else:
                    failures.extend(
                        f"permissions.restore: {item}"
                        for item in permissions.finish(primary)
                    )
            except BaseException as error:  # noqa: BLE001 -- quarantine on interruption
                failures.append("permissions.restore: " + _error(error))
        if failures:
            raise RuntimeError("\n".join(failures))

    try:
        errors = phone.finish_app_observation(primary, finalize_owned=finalize_owned)
    except BaseException as error:  # noqa: BLE001 -- retain the startup failure or close receipt
        return ["phone.finish: " + _error(error)]
    return [f"phone.finish: {item}" for item in errors]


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
            # Root authorization covers test-host permissions and scene IPC only.
            use_root=False,
            driver_runs_in_app_process=True,
        )
        # Grant Bluetooth permissions after installing the APK (works on fresh phones
        # where the package was not yet installed) and before cold-launching the activity.
        candidate.install_and_launch(before_launch=permission_scope.prep)
    except BaseException as exc:
        for failure in _finish_phone(
            phone,
            candidate,
            permission_scope,
            exc,
            deadline=time.monotonic() + MAX_CLEANUP_SECONDS,
        ):
            exc.add_note(failure)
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
    session: AndroidSceneSession,
    *,
    cleanup_seconds: float = MAX_CLEANUP_SECONDS,
    primary_error: BaseException | None = None,
    pinned_cleanup: PinnedCleanup | None = None,
) -> dict[str, Any]:
    """Finalize the App, restore permissions, and release the session lease once."""
    errors = _finish_phone(
        session.phone,
        session.candidate,
        session.permission_scope,
        primary_error,
        deadline=time.monotonic() + cleanup_seconds,
        pinned_cleanup=pinned_cleanup,
    )
    journal = session.phone.document
    expected_journal_status = "passed" if primary_error is None else "failed"
    document = {
        "schema_version": 1,
        "scope": ANDROID_SESSION_SCOPE,
        "session_id": session.session_id,
        "device": journal.get("device"),
        "app_id": session.app_id,
        "apk_sha256": session.apk_sha256,
        "status": "released"
        if not errors and journal.get("status") == expected_journal_status
        else "failed",
        "cleanup_errors": errors,
        "phone": {
            "path": str(session.phone.path),
            "status": journal.get("status"),
        },
    }
    try:
        publish_new_json(session.attempt / "session.json", document)
    except BaseException as publication:
        for failure in errors:
            publication.add_note(failure)
        raise
    return document
