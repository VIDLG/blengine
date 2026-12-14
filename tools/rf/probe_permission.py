"""Android connected CONNECT revocation under a managed candidate and phone lease."""

from __future__ import annotations

import re
import time
from pathlib import Path

from tools.io.capture import publish_new_json
from tools.platform.android import adb
from tools.platform.android.permission_control import (
    CONNECT,
    AndroidPermissionController,
    AndroidProcessIdentity,
)
from tools.rf.android_session import AndroidSceneSession


class PermissionExit(Exception):
    """Stop IPC before ACKing a process whose exact reason-8 exit we observed."""


def process_start(
    session: AndroidSceneSession, device: str, output: Path
) -> AndroidProcessIdentity:
    session.phone.require_owner()
    original = session.candidate.identity
    if original is None or original.package != session.app_id:
        raise RuntimeError("missing bound Android process")
    remaining = session.deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError("process start observation budget exhausted")
    events = adb.run_command(
        adb.adb_command(
            device,
            "logcat",
            "-b",
            "events",
            "-d",
            "-v",
            "epoch",
            "-s",
            "am_proc_start:I",
        ),
        timeout=min(10, remaining),
        check=True,
    ).stdout
    session.phone.require_owner()
    starts = re.findall(
        rf"(?m)^\s*(\d+)\.(\d{{3}})\s+[^\n]+am_proc_start: \[0,{original.pid},"
        rf"{original.uid},{re.escape(session.app_id)},",
        events,
    )
    if len(starts) != 1:
        raise RuntimeError("ambiguous or absent am_proc_start for bound process")
    identity: AndroidProcessIdentity = {
        "pid": original.pid,
        "uid": original.uid,
        "user_id": 0,
        "process_name": session.app_id,
        "start_ticks": original.start_ticks,
        "native_started_unix_ms": int("".join(starts[0])),
    }
    publish_new_json(
        output / "system-start.json", dict(source="am_proc_start", **identity)
    )
    return identity


def revoke(
    controller: AndroidPermissionController,
    identity: AndroidProcessIdentity,
    deadline: float,
) -> None:
    # Reserve the full controller window before mutation. No IPC ACK, host kill,
    # relaunch or grant is allowed between the revoke and the OS exit observation.
    if deadline - time.monotonic() < 10:
        raise TimeoutError("insufficient budget for permission death proof")
    denied = controller.revoke_connected(identity)
    record = controller.await_permission_death(identity)
    if (
        denied.get(CONNECT) is not False
        or not controller.death_confirmed
        or record.get("reason") != 8
        or record.get("reason_name") != "PERMISSION CHANGE"
    ):
        raise RuntimeError("missing connected permission exit proof")
    raise PermissionExit
