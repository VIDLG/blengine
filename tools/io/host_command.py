"""The one place this repository runs a bounded host command.

Every tool here needs the same three things: a canonical argv, a finite budget, and a
typed failure that says the process never produced an answer. Platform layers (adb, the
iOS tooling, host SDK tools such as aapt2) add their own argv shape, receipts and policy
on top of this; they do not re-implement process creation or termination.

A non-zero exit is the tool's answer and is returned as-is unless `check` was requested.
A process that cannot start is `HostCommandError`; a process that did not finish inside
its budget raises `subprocess.TimeoutExpired`, which keeps any output it produced.
"""

from __future__ import annotations

import contextlib
import os
import signal
import subprocess
import time
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parents[2]


class HostCommandError(RuntimeError):
    """Raised when a host command cannot start safely."""


def run(
    command: list[str],
    *,
    cwd: Path | None = PROJECT_ROOT,
    timeout: float,
    check: bool = False,
    merge_stderr: bool = True,
    env: dict[str, str] | None = None,
) -> subprocess.CompletedProcess[str]:
    """Run one command with a finite budget and process-group teardown on timeout."""
    try:
        process = subprocess.Popen(
            command,
            cwd=cwd,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT if merge_stderr else subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            start_new_session=os.name == "posix",
            env=env,
        )
    except OSError as error:
        raise HostCommandError(
            f"command failed to start: {' '.join(command)}"
        ) from error
    if os.name == "posix":
        process._bleng_new_session = True  # type: ignore[attr-defined]
    try:
        try:
            stdout, stderr = process.communicate(timeout=timeout)
        except subprocess.TimeoutExpired as first_timeout:
            stop(process, grace=2.0)
            try:
                stdout, stderr = process.communicate(timeout=1.0)
            except subprocess.TimeoutExpired as second_timeout:
                stdout = (
                    second_timeout.output
                    if second_timeout.output is not None
                    else first_timeout.output
                )
                stderr = (
                    None
                    if merge_stderr
                    else (
                        second_timeout.stderr
                        if second_timeout.stderr is not None
                        else first_timeout.stderr
                    )
                )
            raise subprocess.TimeoutExpired(
                command, timeout, output=stdout, stderr=stderr
            ) from None
        except BaseException as primary:
            try:
                stop(process, grace=2.0)
            except Exception as cleanup:  # noqa: BLE001 - preserve caller interrupt
                primary.add_note(f"host_command cleanup failed: {cleanup}")
            raise
    finally:
        for stream in (
            getattr(process, "stdout", None),
            getattr(process, "stderr", None),
        ):
            if stream is not None:
                with contextlib.suppress(OSError):
                    stream.close()
    result = subprocess.CompletedProcess(
        args=command,
        returncode=process.returncode,
        stdout=stdout,
        stderr=stderr,
    )
    if check and result.returncode:
        detail = (result.stdout or "")[-1500:]
        if not merge_stderr and result.stderr:
            detail = (detail + "\n" + result.stderr)[-1500:]
        raise HostCommandError(
            f"command failed (exit={result.returncode}): {' '.join(command)}; {detail}"
        )
    return result


def start(
    command: list[str],
    *,
    cwd: Path | None = PROJECT_ROOT,
    env: dict[str, str] | None = None,
) -> subprocess.Popen[bytes]:
    """Start a long-running command whose output the caller streams."""
    try:
        process = subprocess.Popen(
            command,
            cwd=cwd,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            start_new_session=os.name == "posix",
            env=env,
        )
    except OSError as error:
        raise HostCommandError(
            f"command failed to start: {' '.join(command)}"
        ) from error
    if os.name == "posix":
        process._bleng_new_session = True  # type: ignore[attr-defined]
    return process


def _group_alive(pgid: int) -> bool:
    if os.name != "posix" or type(pgid) is not int or pgid <= 0:
        return False
    try:
        os.killpg(pgid, 0)
        return True
    except PermissionError:
        return True
    except ProcessLookupError:
        return False


def stop(process: subprocess.Popen, *, grace: float = 5.0) -> None:
    """Stop a command this host started, boundedly: TERM, a grace period, KILL, a wait.

    A command started by `start` or `run` leads its own process group, so both signals also reach
    any descendants it spawned (even if the direct leader already exited while descendants kept
    pipes open); any other process is signalled alone. A process that survives SIGKILL for another
    grace period is reported, never waited on forever.
    """
    owns_group = _owns_process_group(process)
    leader_alive = process.poll() is None
    if not leader_alive and not (owns_group and _group_alive(process.pid)):
        return
    _signal(process, signal.SIGTERM, owns_group=owns_group)
    deadline = time.monotonic() + grace
    if leader_alive and not _exits(process, grace):
        _signal(process, signal.SIGKILL, owns_group=owns_group)
        # The one wait that reports: a process still alive after SIGKILL is a real failure.
        process.wait(timeout=grace)
        return
    if owns_group:
        while _group_alive(process.pid) and time.monotonic() < deadline:
            time.sleep(min(0.05, max(0.0, deadline - time.monotonic())))
        if _group_alive(process.pid):
            _signal(process, signal.SIGKILL, owns_group=True)


def _owns_process_group(process: subprocess.Popen) -> bool:
    pid = process.pid
    if os.name != "posix" or type(pid) is not int or pid <= 0:
        return False
    if getattr(process, "_bleng_new_session", False):
        return True
    try:
        return os.getpgid(pid) == pid
    except ProcessLookupError:
        return False


def _signal(process: subprocess.Popen, number: int, *, owns_group: bool) -> None:
    try:
        if owns_group:
            os.killpg(process.pid, number)
        elif number == signal.SIGTERM:
            process.terminate()
        else:
            process.kill()
    except (OSError, ProcessLookupError, ValueError):
        pass  # it left between the poll and the signal, which is the wanted outcome


def _exits(process: subprocess.Popen, seconds: float) -> bool:
    try:
        process.wait(timeout=seconds)
        return True
    except subprocess.TimeoutExpired:
        return False


__all__ = ["PROJECT_ROOT", "HostCommandError", "run", "start", "stop"]
