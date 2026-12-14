from __future__ import annotations

import argparse
import os
import re
import secrets
import signal
import subprocess
import sys
import time
from builtins import BaseExceptionGroup
from collections.abc import Callable
from pathlib import Path

from tests.peripherals.nrftest_fixture.direct_fixture import DirectFixture

from tools.local_config import resolve_local_value

from .direct_fixture import COORDINATION_MODES, require_v2_coordination, serve

PROJECT_ROOT = Path(__file__).resolve().parents[3]
PROFILE = (
    PROJECT_ROOT
    / "tests/peripherals/nrf52840/firmware/profiles/multifunction-rf-v2-a.json"
)
EXPECTED_CONTRACT = (
    PROJECT_ROOT
    / "tests/peripherals/nrf52840/firmware/contracts/multifunction-rf-v2-a.json"
)
WORK_ROOT = PROJECT_ROOT / ".work" / "peripheral" / "nrf52840"
PID_FILE = WORK_ROOT / "fixture.pid"
LOG_FILE = WORK_ROOT / "fixture.log"
READY_MARKER = "NRF52840_DIRECT_READY"
DEFAULT_READY_TIMEOUT = 45
DEFAULT_STOP_TIMEOUT = 15


class Nrf52840Error(RuntimeError):
    pass


def _require_fixture_request(request: Path | None) -> Path:
    if request is None:
        from tests.peripherals.nrftest_fixture.fixture_contract import load_contract

        load_contract(EXPECTED_CONTRACT)
        raise Nrf52840Error(
            "explicit immutable --fixture-request required; v2 contract alone is not live authorization"
        )
    return request


def _port(explicit: str | None = None) -> str | None:
    if explicit is not None:
        if not explicit or explicit != explicit.strip():
            raise Nrf52840Error(
                "explicit nRF52840 serial port must be non-empty and trimmed"
            )
        return explicit
    configured = resolve_local_value(
        "peripheral_nrf52840", "port", "BLENG_NRF52840_PORT", None
    )
    return configured.value


_PROCESS_RUNNING = "running"
_PROCESS_EXITED = "exited"
_PROCESS_MISMATCH = "mismatch"
_PROCESS_UNKNOWN = "unknown"


def _process_record() -> tuple[int, int, str | None] | None:
    try:
        fields = PID_FILE.read_text(encoding="utf-8").split()
        if len(fields) not in (1, 2, 3):
            raise ValueError("expected PID, optional PGID and launch ID")
        pid = int(fields[0])
        pgid = int(fields[1]) if len(fields) >= 2 else pid
        if pid <= 1 or pgid != pid:
            raise ValueError("expected a fixture process group leader")
    except FileNotFoundError:
        return None
    except (OSError, ValueError) as error:
        raise Nrf52840Error(f"invalid nRF52840 fixture pid file: {PID_FILE}") from error
    return pid, pgid, fields[2] if len(fields) == 3 else None


def _process_identity() -> tuple[int, int] | None:
    record = _process_record()
    return record[:2] if record is not None else None


def _fixture_state(pid: int, pgid: int) -> str:
    if pid <= 1 or pgid != pid or pgid == os.getpgrp():
        return _PROCESS_MISMATCH
    try:
        actual_pgid = os.getpgid(pid)
    except ProcessLookupError:
        try:
            os.killpg(pgid, 0)
        except ProcessLookupError:
            return _PROCESS_EXITED
        except PermissionError:
            return _PROCESS_UNKNOWN
        return _PROCESS_UNKNOWN
    except PermissionError:
        return _PROCESS_UNKNOWN
    except OSError as error:
        raise Nrf52840Error(
            f"cannot inspect nRF52840 fixture process group {pgid}"
        ) from error
    if actual_pgid != pgid:
        return _PROCESS_MISMATCH
    return _PROCESS_RUNNING


def _write_process_identity(pid: int, launch_id: str) -> tuple[int, int]:
    try:
        pgid = os.getpgid(pid)
    except ProcessLookupError as error:
        raise Nrf52840Error(
            f"nRF52840 fixture exited before its pid marker could be written: {pid}"
        ) from error
    except OSError as error:
        raise Nrf52840Error(
            f"could not inspect nRF52840 fixture process group: {pid}"
        ) from error
    if pgid != pid:
        raise Nrf52840Error(
            f"nRF52840 fixture did not create its own process group: pid={pid} pgid={pgid}"
        )
    identity = (pid, pgid)
    with PID_FILE.open("x", encoding="utf-8") as marker:
        marker.write(f"{pid} {pgid} {launch_id}\n")
    return identity


def _wait_for_exit(
    pid: int, pgid: int, timeout: int, *, process: subprocess.Popen[str] | None = None
) -> bool:
    deadline = time.monotonic() + timeout
    while True:
        if process is not None:
            process.poll()  # Reap our own child before probing the group.
        state = _fixture_state(pid, pgid)
        if state == _PROCESS_EXITED:
            return True
        if state == _PROCESS_MISMATCH:
            raise Nrf52840Error(
                f"fixture process group mismatch while stopping pid={pid}"
            )
        if time.monotonic() >= deadline:
            return False
        time.sleep(0.2)


def _verify_launch(pid: int, launch_id: str | None) -> None:
    # A recycled session leader can match both the recorded PID and PGID.
    if not launch_id or re.fullmatch(r"[0-9a-f]{32}", launch_id) is None:
        raise Nrf52840Error(f"no valid launch ID for live fixture pid={pid}")
    try:
        result = subprocess.run(
            ["/bin/ps", "-ww", "-p", str(pid), "-o", "command="],
            capture_output=True,
            timeout=3,
            check=False,
        )
        if (
            result.returncode
            or f"--fixture-launch={launch_id}".encode() not in result.stdout.split()
            or os.getpgid(pid) != pid
        ):
            raise Nrf52840Error(f"fixture launch identity mismatch for pid={pid}")
    except (OSError, subprocess.TimeoutExpired) as error:
        raise Nrf52840Error(f"cannot verify fixture launch pid={pid}") from error


def stop_fixture_group(
    pid: int,
    pgid: int,
    timeout: int = DEFAULT_STOP_TIMEOUT,
    *,
    process: subprocess.Popen[str] | None = None,
    launch_id: str | None = None,
    check_record: Callable[[], None] | None = None,
) -> None:
    """Verify ownership before each signal and require the entire group to exit."""
    for sig in (signal.SIGTERM, signal.SIGKILL):
        reaped = process is not None and process.poll() is not None
        state = _fixture_state(pid, pgid)
        if state == _PROCESS_EXITED:
            return
        if (
            state != _PROCESS_RUNNING
            or reaped
            or (process is not None and process.pid != pid)
        ):
            raise Nrf52840Error(
                f"cannot safely stop fixture process group pid={pid} pgid={pgid} state={state}"
            )
        if check_record is not None:
            check_record()
        if process is None:
            _verify_launch(pid, launch_id)
        try:
            os.killpg(pgid, sig)
        except (ProcessLookupError, PermissionError) as error:
            if _fixture_state(pid, pgid) == _PROCESS_EXITED:
                return
            raise Nrf52840Error(
                f"cannot signal fixture process group {pgid} with {sig.name}"
            ) from error
        if _wait_for_exit(pid, pgid, timeout, process=process):
            return
    raise Nrf52840Error(f"fixture process group {pgid} did not exit after SIGKILL")


def _alive(pid: int) -> bool:
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def _tail_log(lines: int = 30) -> str:
    if not LOG_FILE.is_file():
        return "<fixture log is missing>"
    content = LOG_FILE.read_text(encoding="utf-8", errors="replace").splitlines()
    return "\n".join(content[-lines:])


def fixture_ready(log_path: Path) -> bool:
    try:
        with log_path.open(encoding="utf-8", errors="replace") as log:
            return any(
                line.rstrip("\n") == READY_MARKER or line.startswith(READY_MARKER + " ")
                for line in log
            )
    except FileNotFoundError:
        return False


def _wait_ready(
    pid: int,
    timeout: int,
    *,
    process: subprocess.Popen[str] | None = None,
) -> None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        # Reap owned children before trusting PID liveness or an old READY marker.
        if process is not None:
            running = process.poll() is None and _alive(pid)
        else:
            running = (
                _process_identity() == (pid, pid)
                and _fixture_state(pid, pid) == _PROCESS_RUNNING
            )
        if not running:
            raise Nrf52840Error(
                "nRF52840 fixture exited before readiness:\n" + _tail_log()
            )
        if fixture_ready(LOG_FILE):
            print("nrf52840_fixture=ready")
            return
        time.sleep(0.2)
    raise Nrf52840Error(
        f"nRF52840 fixture did not become ready within {timeout}s:\n" + _tail_log()
    )


def direct_serve(
    coordination_path: str | None = None,
    coordination_mode: str = "notification",
    fixture_request: Path | None = None,
    *,
    port: str | None = None,
) -> None:
    fixture_request = _require_fixture_request(fixture_request)
    port = _port(port)
    if port is None:
        raise Nrf52840Error(
            "direct nRF fixture requires peripheral_nrf52840.port or "
            + "BLENG_NRF52840_PORT"
        )
    from tests.peripherals.nrftest_fixture.fixture_session import load_session

    plan = load_session(fixture_request)
    serve(
        port,
        plan.profile_path,
        Path(coordination_path) if coordination_path else None,
        coordination_mode,
        fixture_session=plan,
    )


def direct_start(
    coordination_path: str | None = None,
    coordination_mode: str = "notification",
    fixture_request: Path | None = None,
    *,
    port: str | None = None,
) -> None:
    require_v2_coordination(coordination_mode, coordination_path)
    fixture_request = _require_fixture_request(fixture_request)
    selected_port = _port(port)
    if coordination_mode == "desktop-write-reject":
        from tests.peripherals.nrftest_fixture.fixture_session import load_session

        from .cancellation_control import require_multifunction
        from .desktop_fault import REQUIRED_CAPABILITIES, load_control

        assert coordination_path is not None
        require_multifunction(
            load_session(fixture_request),
            required_capabilities=REQUIRED_CAPABILITIES,
        )
        _ = load_control(Path(coordination_path))
    record = _process_record()
    if record is not None:
        pid, pgid, _ = record
        state = _fixture_state(pid, pgid)
        if state == _PROCESS_RUNNING:
            raise Nrf52840Error(
                "cannot reuse a running nRF52840 fixture for a live-attested "
                f"session: pid={pid} pgid={pgid}; stop it explicitly first"
            )
        if state != _PROCESS_EXITED:
            raise Nrf52840Error(
                f"cannot safely reuse nRF52840 fixture pid={pid} pgid={pgid}: {state}; "
                f"retaining {PID_FILE}"
            )
        if _process_record() != record:
            raise Nrf52840Error("fixture identity changed before startup")
        PID_FILE.unlink()
    if selected_port is None:
        raise Nrf52840Error("nRF52840 serial port is not configured")
    WORK_ROOT.mkdir(parents=True, exist_ok=True)
    LOG_FILE.unlink(missing_ok=True)
    launch_id = secrets.token_hex(16)
    log = LOG_FILE.open("w", encoding="utf-8")
    try:
        process = subprocess.Popen(
            [
                sys.executable,
                "-u",
                "-m",
                "tests.peripherals.nrf52840.provider",
                "direct-serve",
                f"--fixture-launch={launch_id}",
                "--port",
                selected_port,
                "--fixture-request",
                str(fixture_request.resolve()),
                *(
                    [
                        "--coordination-path",
                        coordination_path,
                        "--coordination-mode",
                        coordination_mode,
                    ]
                    if coordination_path
                    else []
                ),
            ],
            cwd=PROJECT_ROOT,
            stdout=log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
            text=True,
        )
    finally:
        log.close()
    spawned_identity = None
    try:
        spawned_identity = _write_process_identity(process.pid, launch_id)
        _wait_ready(process.pid, DEFAULT_READY_TIMEOUT, process=process)
    except BaseException as error:
        try:
            if spawned_identity is None:
                stop_fixture_group(process.pid, process.pid, process=process)
            else:
                stop(expected_identity=spawned_identity, process=process)
        except BaseException as cleanup_error:  # noqa: BLE001 - preserve interruptions in either stage
            raise BaseExceptionGroup(
                "direct fixture startup and cleanup failed", [error, cleanup_error]
            ) from None
        raise
    print(f"nrf52840_fixture_pid={spawned_identity[0]}")
    print(f"nrf52840_fixture_pgid={spawned_identity[1]}")


def doctor() -> None:
    port = _port()
    if port is None:
        raise Nrf52840Error(
            "nRF52840 doctor requires peripheral_nrf52840.port in ignored "
            + "blengine.local.toml or BLENG_NRF52840_PORT"
        )
    if not PROFILE.is_file():
        raise Nrf52840Error(f"missing canonical nRF52840 profile: {PROFILE}")
    try:
        result = DirectFixture.doctor(port, PROFILE)
    except Exception as error:
        if isinstance(error, Nrf52840Error):
            raise
        raise Nrf52840Error(f"nRF52840 doctor failed: {error}") from error
    print("nrf52840_doctor=passed")
    print(f"nrf52840_profile={result.profile_id}")
    print(f"nrf52840_supported_services=0x{result.supported_services:08x}")
    print(f"nrf52840_role_handles={result.role_handles}")


def status() -> None:
    identity = _process_identity()
    if identity is None:
        print("nrf52840_fixture=stopped")
        return
    pid, pgid = identity
    state = _fixture_state(pid, pgid)
    if state == _PROCESS_EXITED:
        print("nrf52840_fixture=exited")
        print(f"nrf52840_fixture_log={LOG_FILE}")
        return
    if state != _PROCESS_RUNNING:
        raise Nrf52840Error(
            f"cannot verify nRF52840 fixture pid={pid} pgid={pgid}: {state}"
        )
    print("nrf52840_fixture=running")
    print(f"nrf52840_fixture_pid={pid}")
    print(f"nrf52840_fixture_pgid={pgid}")
    ready = fixture_ready(LOG_FILE)
    print(f"nrf52840_fixture_ready={str(ready).lower()}")
    print(f"nrf52840_fixture_log={LOG_FILE}")


def stop(
    expected_identity: tuple[int, int] | None = None,
    *,
    process: subprocess.Popen[str] | None = None,
) -> None:
    record = _process_record()
    if record is None:
        if expected_identity is not None:
            raise Nrf52840Error(
                "cannot safely stop spawned nRF52840 fixture: identity marker is missing"
            )
        print("nrf52840_fixture=stopped")
        return
    pid, pgid, launch_id = record
    if expected_identity is not None and (pid, pgid) != expected_identity:
        raise Nrf52840Error(
            "cannot safely stop spawned nRF52840 fixture: identity changed; "
            f"expected={expected_identity[0]} {expected_identity[1]} "
            f"found={pid} {pgid}"
        )

    def check_record() -> None:
        if _process_record() != record:
            raise Nrf52840Error("fixture identity changed while stopping")

    try:
        stop_fixture_group(
            pid, pgid, process=process, launch_id=launch_id, check_record=check_record
        )
        check_record()
    except Nrf52840Error as error:
        raise Nrf52840Error(f"{error}; retaining {PID_FILE}") from error
    PID_FILE.unlink()
    print("nrf52840_fixture=stopped")


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Control the external nRF52840 Peripheral fixture"
    )
    subparsers = parser.add_subparsers(dest="command", required=True)
    _ = subparsers.add_parser("start", help="retired; use direct-start")
    _ = subparsers.add_parser("status")
    _ = subparsers.add_parser("doctor")
    for command in ("direct-start", "direct-serve"):
        direct = subparsers.add_parser(command)
        if command == "direct-serve":
            direct.add_argument("--fixture-launch", help=argparse.SUPPRESS)
        direct.add_argument("--port")
        direct.add_argument("--coordination-path")
        direct.add_argument("--fixture-request", type=Path)
        direct.add_argument(
            "--coordination-mode", choices=COORDINATION_MODES, default="notification"
        )
    _ = subparsers.add_parser("ready")
    _ = subparsers.add_parser("stop")
    stop_owned_parser = subparsers.add_parser("stop-owned")
    _ = stop_owned_parser.add_argument("--pid", type=int, required=True)
    _ = stop_owned_parser.add_argument("--pgid", type=int, required=True)
    return parser.parse_args()


def main() -> int:
    args = parse_args()
    try:
        if args.command == "start":
            raise Nrf52840Error(
                "legacy transitional RF start is unavailable; use the attested v2 direct provider"
            )
        elif args.command == "ready":
            identity = _process_identity()
            if identity is None:
                raise Nrf52840Error("nRF52840 fixture is not running")
            _wait_ready(identity[0], DEFAULT_READY_TIMEOUT)
        elif args.command == "status":
            status()
        elif args.command == "doctor":
            doctor()
        elif args.command == "direct-start":
            direct_start(
                args.coordination_path,
                args.coordination_mode,
                fixture_request=args.fixture_request,
                port=args.port,
            )
        elif args.command == "direct-serve":
            direct_serve(
                args.coordination_path,
                args.coordination_mode,
                fixture_request=args.fixture_request,
                port=args.port,
            )
        elif args.command == "stop-owned":
            stop(expected_identity=(args.pid, args.pgid))
        elif args.command == "stop":
            stop()
        else:
            raise Nrf52840Error(f"unsupported command: {args.command}")
    except (OSError, ValueError, RuntimeError) as error:
        print(f"nRF52840 fixture error: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
