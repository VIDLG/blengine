"""Failure-atomic orchestration for multiple standalone nRF52840 DK fixtures."""

from __future__ import annotations

import argparse
import json
import os
import secrets
import shutil
import subprocess
import sys
import tempfile
import time
from builtins import BaseExceptionGroup
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import cast

from nrftest import resource_lease
from nrftest.fixture import session as fixture_session

from tools.local_config import LOCAL_CONFIG_PATH, PROJECT_ROOT

from . import desktop_session, provider
from .direct_fixture import COORDINATION_MODES
from .inventory import LiveDevice as DeviceConfig
from .inventory import load_live_devices

DEFAULT_WORK_ROOT = PROJECT_ROOT / ".work" / "peripheral" / "nrf52840" / "multi"
DEFAULT_READY_TIMEOUT = provider.DEFAULT_READY_TIMEOUT
DEFAULT_STOP_TIMEOUT = provider.DEFAULT_STOP_TIMEOUT
STATE_NAME = "fixture-pair.json"
STATE_SCHEMA_VERSION = 1
MULTI_COORDINATION_MODES = (*COORDINATION_MODES, "persistent-peer-loss")

# A detached `start` exits while its children keep running in their own sessions. Holding the
# handles keeps the interpreter from warning about a still-running child; it never reaps them.
_DETACHED_KEEPALIVE: list[subprocess.Popen[str]] = []


class MultiFixtureError(RuntimeError):
    """Raised when a multi-DK fixture cannot be controlled safely."""


@dataclass
class _OwnedProcess:
    config: DeviceConfig
    log_path: Path
    process: subprocess.Popen[str]
    pid: int
    pgid: int
    launch_id: str | None = None


def load_devices(
    *, names: tuple[str, ...] = ("dk_a", "dk_b")
) -> tuple[DeviceConfig, ...]:
    """Load and validate explicit physical-DK mappings from ignored local config."""

    try:
        result = load_live_devices(
            LOCAL_CONFIG_PATH, names=names, project_root=PROJECT_ROOT
        )
    except (OSError, TypeError, ValueError) as error:
        raise MultiFixtureError(f"cannot read {LOCAL_CONFIG_PATH}: {error}") from error

    if len(set(names)) != len(names):
        raise MultiFixtureError("multi-DK device names must be distinct")
    ports = [device.port for device in result]
    profiles = [device.profile for device in result]

    if len(set(ports)) != len(ports):
        raise MultiFixtureError("multi-DK CDC ports must be distinct")
    if len(set(profiles)) != len(profiles):
        raise MultiFixtureError("multi-DK profiles must be distinct files")
    return result


def _validate_discovered_mappings(
    devices: tuple[DeviceConfig, ...], discovered: dict[str, str]
) -> None:
    for device in devices:
        actual = discovered.get(device.port)
        if actual is None:
            raise MultiFixtureError(
                f"{device.name} CDC port is not enumerated: {device.port} (probe_serial={device.probe_serial})"
            )
        if actual != device.probe_serial:
            raise MultiFixtureError(
                f"{device.name} CDC/probe mapping mismatch: port={device.port} reports serial={actual!r}, configured={device.probe_serial!r}"
            )


def validate_device_mappings(devices: tuple[DeviceConfig, ...]) -> None:
    """Fail closed unless each configured CDC port reports its configured USB serial."""

    try:
        from serial.tools import list_ports
    except ImportError as error:
        raise MultiFixtureError(
            "pyserial is required to validate nRF52840 USB mappings"
        ) from error
    discovered = {
        str(port.device): str(port.serial_number or "")
        for port in list_ports.comports()
    }
    _validate_discovered_mappings(devices, discovered)


def _fixture_command(device: DeviceConfig, fixture_request: Path) -> list[str]:
    return [
        sys.executable,
        "-m",
        "tests.peripherals.nrf52840.multi_fixture",
        "serve",
        "--port",
        device.port,
        "--profile",
        str(device.profile.absolute()),
        "--fixture-request",
        str(fixture_request.absolute()),
    ]


def _spawn(
    device: DeviceConfig,
    work_root: Path,
    fixture_request: Path,
    *,
    extra: Sequence[str] = (),
) -> _OwnedProcess:
    """Start one fixture in its own session; the owner waits for readiness."""
    work_root.mkdir(parents=True, exist_ok=True)
    launch_id = secrets.token_hex(16)
    log_path = work_root / f"{device.name}-{launch_id}.log"
    log = log_path.open("x", encoding="utf-8")
    try:
        process = subprocess.Popen(
            [
                *_fixture_command(device, fixture_request),
                f"--fixture-launch={launch_id}",
                *extra,
            ],
            cwd=PROJECT_ROOT,
            stdout=log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
            text=True,
        )
    finally:
        log.close()
    # start_new_session makes the child its group leader. Never adopt another PGID.
    return _OwnedProcess(device, log_path, process, process.pid, process.pid, launch_id)


def _wait_ready(
    owned: _OwnedProcess, timeout: int, session: fixture_session.FixtureSession
) -> None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if owned.process.poll() is not None:
            tail = owned.log_path.read_text(encoding="utf-8", errors="replace")[-2000:]
            raise MultiFixtureError(
                f"{owned.config.name} fixture exited before readiness:\n{tail}"
            )
        if provider.fixture_ready(owned.log_path):
            if (
                provider._fixture_state(owned.pid, owned.pgid)
                != provider._PROCESS_RUNNING
            ):
                raise MultiFixtureError(
                    f"{owned.config.name} process group changed before readiness"
                )
            try:
                fixture_session.verify_receipt(
                    session, fixture_identity=(owned.pid, owned.pgid)
                )
            except fixture_session.FixtureSessionError as error:
                raise MultiFixtureError(
                    f"{owned.config.name} live fixture receipt is invalid: {error}"
                ) from error
            return
        time.sleep(0.2)
    raise MultiFixtureError(
        f"{owned.config.name} fixture did not become ready within {timeout}s; see {owned.log_path}"
    )


def _stop_process(owned: _OwnedProcess, timeout: int = DEFAULT_STOP_TIMEOUT) -> None:
    try:
        provider.stop_fixture_group(
            owned.pid, owned.pgid, timeout, process=owned.process
        )
    except (provider.Nrf52840Error, OSError) as error:
        raise MultiFixtureError(f"{owned.config.name}: {error}") from error


def _stop_owned(owned: list[_OwnedProcess]) -> list[BaseException]:
    errors: list[BaseException] = []
    for item in reversed(owned):
        try:
            _stop_process(item)
        except BaseException as error:  # noqa: BLE001 - still release the other peers
            errors.append(error)
        else:
            owned.remove(item)
    return errors


class MultiFixtureController:
    """Own exactly one process group, log, and BTP session per configured DK."""

    def __init__(
        self,
        devices: tuple[DeviceConfig, ...] | None = None,
        *,
        work_root: Path = DEFAULT_WORK_ROOT,
        ready_timeout: int = DEFAULT_READY_TIMEOUT,
        allow_single_device: bool = False,
    ) -> None:
        self.devices: tuple[DeviceConfig, ...] = (
            devices if devices is not None else load_devices()
        )
        if len(self.devices) < 1:
            raise MultiFixtureError("at least one nRF52840 device is required")
        if len(self.devices) < 2 and not allow_single_device:
            raise MultiFixtureError(
                "the multi-DK gate requires at least two devices; "
                "pass allow_single_device only for a profile-aware single-DK control"
            )
        self.work_root: Path = work_root
        self.ready_timeout: int = ready_timeout
        self._owned: list[_OwnedProcess] = []

    @property
    def owned(self) -> tuple[_OwnedProcess, ...]:
        return tuple(self._owned)

    def _start_device(
        self,
        device: DeviceConfig,
        *,
        session: fixture_session.FixtureSession,
        coordination_root: Path | None = None,
        coordination_mode: str = "notification",
    ) -> None:
        if any(owned.config.name == device.name for owned in self._owned):
            raise MultiFixtureError(f"{device.name} fixture is already running")
        extra: list[str] = []
        if coordination_root is not None:
            extra.extend(
                (
                    "--coordination-path",
                    str(coordination_root / device.name),
                    "--coordination-mode",
                    coordination_mode,
                )
            )
        owned = _spawn(device, self.work_root, session.request_path, extra=extra)
        self._owned.append(owned)
        try:
            _wait_ready(owned, self.ready_timeout, session)
        except BaseException as error:
            try:
                self.stop_device(device.name)
            except BaseException as cleanup_error:  # noqa: BLE001 - preserve interrupted cleanup with readiness failure
                raise BaseExceptionGroup(
                    "fixture readiness and cleanup failed", [error, cleanup_error]
                ) from None
            raise
        print(
            f"nrf52840_multi_fixture=ready device={device.name} profile={device.profile.name} log={owned.log_path}",
            flush=True,
        )

    def start(
        self,
        *,
        fixture_requests: Mapping[str, Path] | None = None,
        coordination_root: Path | None = None,
        coordination_mode: str = "notification",
        coordination_device: str | None = None,
    ) -> None:
        """Coordinate all peers by default, or leave unaffected peers in their normal event loop."""
        if self._owned:
            raise MultiFixtureError("multi-DK fixture controller is already started")
        if coordination_mode not in MULTI_COORDINATION_MODES:
            raise MultiFixtureError(
                f"unsupported coordination mode: {coordination_mode}"
            )
        if coordination_mode != "notification" and coordination_root is None:
            raise MultiFixtureError(f"{coordination_mode} requires coordination_root")
        if coordination_device is not None:
            self._configured_device(coordination_device)
            if coordination_root is None:
                raise MultiFixtureError(
                    "coordination_device requires coordination_root"
                )
        sessions = _validate_session_requests(self.devices, fixture_requests)
        validate_device_mappings(self.devices)
        self.work_root.mkdir(parents=True, exist_ok=True)
        if coordination_root is not None:
            coordination_root.mkdir(parents=True, exist_ok=True)
        try:
            for device in self.devices:
                self._start_device(
                    device,
                    session=sessions[device.name],
                    coordination_root=(
                        coordination_root
                        if coordination_device in (None, device.name)
                        else None
                    ),
                    coordination_mode=coordination_mode,
                )
            self.check_health()
        except BaseException as error:
            errors = _stop_owned(self._owned)
            if errors:
                raise BaseExceptionGroup(
                    "multi-DK startup and cleanup failed", [error, *errors]
                ) from None
            raise

    def check_health(self) -> None:
        """Fail immediately when an owned fixture exits during a gate."""
        for owned in self._owned:
            returncode = owned.process.poll()
            if returncode is None:
                continue
            tail = owned.log_path.read_text(encoding="utf-8", errors="replace")[-2000:]
            raise MultiFixtureError(
                f"{owned.config.name} fixture exited with status {returncode}:\n{tail}"
            )

    def _configured_device(self, name: str) -> DeviceConfig:
        for device in self.devices:
            if device.name == name:
                return device
        raise MultiFixtureError(f"unknown multi-DK device: {name}")

    def stop_device(self, name: str) -> None:
        """Stop exactly one owned fixture and release its controller slot."""
        owned = next((item for item in self._owned if item.config.name == name), None)
        if owned is None:
            raise MultiFixtureError(f"{name} fixture is not running")
        _stop_process(owned)
        self._owned.remove(owned)

    def stop(self) -> None:
        errors = _stop_owned(self._owned)
        if len(errors) == 1:
            raise errors[0]
        if errors:
            raise BaseExceptionGroup("multi-DK cleanup failed", errors)


def _fixture_session_for(
    request: Path | None, port: str, profile: Path
) -> fixture_session.FixtureSession:
    if not isinstance(request, Path):
        raise MultiFixtureError("an immutable --fixture-request is required")
    try:
        plan = fixture_session.load_session(request)
    except (fixture_session.FixtureSessionError, OSError, ValueError) as error:
        raise MultiFixtureError(f"fixture request is invalid: {error}") from error
    if plan.port != port:
        raise MultiFixtureError(
            f"fixture request port {plan.port} does not match {port}"
        )
    if plan.receipt_path.exists() or plan.receipt_path.is_symlink():
        raise MultiFixtureError("fixture request already has a live receipt")
    try:
        same_profile = plan.profile_path.read_bytes() == profile.read_bytes()
    except OSError as error:
        raise MultiFixtureError(f"cannot compare session profile: {error}") from error
    if not same_profile:
        raise MultiFixtureError(
            f"fixture request was frozen from a different profile than {profile}"
        )
    return plan


def _validate_session_request(
    device: DeviceConfig, request: Path
) -> fixture_session.FixtureSession:
    try:
        plan = _fixture_session_for(request, device.port, device.profile)
        identity = resource_lease.canonical_identity("jlink", device.probe_serial)
    except (MultiFixtureError, resource_lease.ResourceLeaseError) as error:
        raise MultiFixtureError(f"{device.name}: {error}") from error
    if plan.resource_identity != identity:
        raise MultiFixtureError(
            f"{device.name} fixture request identity {plan.resource_identity} does not match {identity}"
        )
    return plan


def _validate_session_requests(
    devices: tuple[DeviceConfig, ...], fixture_requests: Mapping[str, Path] | None
) -> dict[str, fixture_session.FixtureSession]:
    """Validate the whole set before USB enumeration or the first child launch."""
    requests = dict(fixture_requests or {})
    names = {device.name for device in devices}
    if len(names) != len(devices):
        raise MultiFixtureError("multi-DK device names must be distinct")
    if unknown := requests.keys() - names:
        raise MultiFixtureError(
            "fixture request names not configured: " + ", ".join(sorted(unknown))
        )
    if missing := names - requests.keys():
        raise MultiFixtureError(
            "missing fixture request for " + ", ".join(sorted(missing))
        )
    sessions = {
        device.name: _validate_session_request(device, requests[device.name])
        for device in devices
    }
    if len({plan.resource_identity for plan in sessions.values()}) != len(devices):
        raise MultiFixtureError(
            "multi-DK fixture requests must name distinct physical devices"
        )
    return sessions


def serve(
    port: str,
    profile: Path,
    fixture_request: Path | None = None,
    *,
    coordination_path: Path | None = None,
    coordination_mode: str = "notification",
) -> None:
    """Run the child only with the frozen profile and its live-attested session."""
    from .direct_fixture import serve as serve_direct

    session = _fixture_session_for(fixture_request, port, profile)
    if resource_lease.identity_for_port(port) != session.resource_identity:
        raise MultiFixtureError("fixture request identity does not match the USB port")
    if coordination_mode == "persistent-peer-loss":
        from . import multi_fixture_peer_loss

        if coordination_path is None:
            raise MultiFixtureError("peer loss requires a coordination directory")
        multi_fixture_peer_loss.serve(session, coordination_path, provider.READY_MARKER)
        return
    serve_direct(
        port,
        session.profile_path,
        coordination_path,
        coordination_mode,
        fixture_session=session,
    )


def parse_fixture_requests(values: Sequence[str]) -> dict[str, Path]:
    """Parse repeated `NAME=PATH` options into one frozen request per device."""
    requests: dict[str, Path] = {}
    for value in values:
        name, separator, path = value.partition("=")
        if not separator or name not in {"dk_a", "dk_b"} or not path.strip():
            raise MultiFixtureError(
                f"fixture request must be dk_a=PATH or dk_b=PATH, not {value!r}"
            )
        if name in requests:
            raise MultiFixtureError(f"duplicate fixture request for {name}")
        requests[name] = Path(path).expanduser()
    return requests


def _state_path(work_root: Path) -> Path:
    return work_root / STATE_NAME


def _write_state(work_root: Path, owned: Sequence[_OwnedProcess]) -> None:
    document = {
        "schema_version": STATE_SCHEMA_VERSION,
        "devices": [
            {
                "name": item.config.name,
                "pid": item.pid,
                "pgid": item.pgid,
                "launch_id": item.launch_id,
                "port": item.config.port,
                "profile": str(item.config.profile),
                "log": str(item.log_path),
            }
            for item in owned
        ],
    }
    # Publish the complete record without replacing a concurrent owner's state.
    with tempfile.NamedTemporaryFile(
        mode="w", dir=work_root, encoding="utf-8"
    ) as temporary:
        json.dump(document, temporary, indent=2, sort_keys=True)
        temporary.write("\n")
        temporary.flush()
        os.link(temporary.name, _state_path(work_root))


def _read_state(work_root: Path) -> list[dict[str, object]]:
    path = _state_path(work_root)
    try:
        document = json.loads(path.read_bytes())
    except (OSError, ValueError) as error:
        raise MultiFixtureError(
            f"cannot read fixture pair state {path}: {error}"
        ) from error
    if (
        not isinstance(document, dict)
        or document.get("schema_version") != STATE_SCHEMA_VERSION
        or not isinstance(document.get("devices"), list)
        or not document["devices"]
    ):
        raise MultiFixtureError(f"fixture pair state is malformed: {path}")
    entries: list[dict[str, object]] = []
    for entry in document["devices"]:
        if (
            not isinstance(entry, dict)
            or not isinstance(entry.get("name"), str)
            or type(entry.get("pid")) is not int
            or type(entry.get("pgid")) is not int
            or entry["pid"] <= 1
            or entry["pgid"] <= 1
            or (
                entry.get("launch_id") is not None
                and not isinstance(entry["launch_id"], str)
            )
        ):
            raise MultiFixtureError(f"fixture pair state entry is invalid: {path}")
        entries.append(entry)
    return entries


def start_detached(
    *,
    work_root: Path = DEFAULT_WORK_ROOT,
    ready_timeout: int = DEFAULT_READY_TIMEOUT,
    fixture_requests: Mapping[str, Path] | None = None,
) -> None:
    """Start every configured DK as one pair, then exit while the peers keep advertising.

    The peers are the point of this mode: a two-peer scene needs both DKs discoverable at
    the same time, and the single-fixture provider keeps one pid file. This writes a state
    file so `stop`/`status` can address exactly the processes it started.
    """
    state_path = _state_path(work_root)
    if state_path.exists():
        raise MultiFixtureError(
            f"a fixture pair is already recorded at {state_path}; stop it first"
        )
    if not fixture_requests:
        raise MultiFixtureError(
            "a fixture pair requires a fixture request for each device"
        )
    devices = load_devices()
    if len(devices) < 2:
        raise MultiFixtureError("a fixture pair needs two configured devices")
    sessions = _validate_session_requests(devices, fixture_requests)
    validate_device_mappings(devices)
    owned: list[_OwnedProcess] = []
    try:
        for device in devices:
            owned.append(_spawn(device, work_root, sessions[device.name].request_path))
        for item in owned:
            _wait_ready(item, ready_timeout, sessions[item.config.name])
        _write_state(work_root, owned)
    except BaseException as error:
        errors = _stop_owned(owned)
        if errors:
            try:
                _write_state(work_root, owned)
            except BaseException as state_error:  # noqa: BLE001 - retain startup and cleanup failures too
                errors.append(state_error)
            raise BaseExceptionGroup(
                "fixture pair startup and cleanup failed", [error, *errors]
            ) from None
        raise
    _DETACHED_KEEPALIVE.extend(item.process for item in owned)
    for item in owned:
        print(
            f"nrf52840_fixture_pair=ready device={item.config.name} pid={item.pid} log={item.log_path}",
            flush=True,
        )
    print(
        f"nrf52840_fixture_pair=started devices={len(owned)} state={state_path}",
        flush=True,
    )


def stop_detached(
    *, work_root: Path = DEFAULT_WORK_ROOT, stop_timeout: int = DEFAULT_STOP_TIMEOUT
) -> None:
    """Stop exactly the recorded pair; refuse a process group that changed identity."""
    state_path = _state_path(work_root)
    if not state_path.exists():
        print("nrf52840_fixture_pair=absent", flush=True)
        return
    entries = _read_state(work_root)

    def check_record() -> None:
        if _read_state(work_root) != entries:
            raise MultiFixtureError(
                f"fixture pair identity changed while stopping: {state_path}"
            )

    errors: list[str] = []
    for entry in entries:
        try:
            provider.stop_fixture_group(
                cast(int, entry["pid"]),
                cast(int, entry["pgid"]),
                stop_timeout,
                launch_id=cast(str | None, entry.get("launch_id")),
                check_record=check_record,
            )
        except (provider.Nrf52840Error, MultiFixtureError, OSError) as error:
            errors.append(f"{entry['name']}: {error}")
    if errors:
        raise MultiFixtureError(
            "; ".join(errors)
            + f"; keeping {state_path} so a live process is not forgotten"
        )
    check_record()
    state_path.unlink()
    print(f"nrf52840_fixture_pair=stopped devices={len(entries)}", flush=True)


def status_detached(*, work_root: Path = DEFAULT_WORK_ROOT) -> int:
    """Report the recorded pair without signalling it; non-zero if any peer is gone."""
    state_path = _state_path(work_root)
    if not state_path.exists():
        print("nrf52840_fixture_pair=absent", flush=True)
        return 0
    entries = _read_state(work_root)
    running = 0
    for entry in entries:
        name = cast(str, entry["name"])
        pid = cast(int, entry["pid"])
        alive = (
            provider._fixture_state(pid, cast(int, entry["pgid"]))
            == provider._PROCESS_RUNNING
        )
        running += 1 if alive else 0
        print(
            f"nrf52840_fixture_pair device={name} pid={pid} running={alive} log={entry.get('log')}",
            flush=True,
        )
    print(f"nrf52840_fixture_pair devices={len(entries)} running={running}", flush=True)
    return 0 if running == len(entries) else 1


def readiness(
    *, work_root: Path = DEFAULT_WORK_ROOT, ready_timeout: int = DEFAULT_READY_TIMEOUT
) -> None:
    """Prove one fresh, one-shot session per DK and require clean child exits."""

    work_root.mkdir(parents=True, exist_ok=True)
    run_root = Path(tempfile.mkdtemp(prefix="readiness-", dir=work_root))
    try:
        controller = MultiFixtureController(
            work_root=run_root,
            ready_timeout=ready_timeout,
        )
        sessions = {
            device.name: desktop_session.mint(
                desktop_session.resolve_inputs(
                    LOCAL_CONFIG_PATH, device.name.removeprefix("dk_")
                ),
                root=run_root,
                advertising_policy="one-shot",
            )
            for device in controller.devices
        }
        controller.start(
            fixture_requests={
                name: plan.request_path for name, plan in sessions.items()
            }
        )
        owned = controller.owned
        controller.stop()
        # The live check used the request loaded at startup. Bind the final proof to
        # the original mint, including any changes during startup or shutdown.
        for peer in owned:
            if peer.process.returncode != 0:
                raise MultiFixtureError(
                    f"{peer.config.name} fixture exit failed ({peer.process.returncode}), see {peer.log_path}"
                )
            fixture_session.verify_receipt(
                sessions[peer.config.name], fixture_identity=(peer.pid, peer.pgid)
            )
        shutil.rmtree(run_root)
    except BaseException:
        print(
            f"nrf52840_multi_readiness=failed logs={run_root}",
            file=sys.stderr,
            flush=True,
        )
        raise
    print(
        f"nrf52840_multi_readiness=passed devices={len(controller.devices)}",
        flush=True,
    )


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)
    serve_parser = subparsers.add_parser("serve")
    _ = serve_parser.add_argument("--fixture-launch", help=argparse.SUPPRESS)
    _ = serve_parser.add_argument("--port", required=True)
    _ = serve_parser.add_argument("--profile", type=Path, required=True)
    _ = serve_parser.add_argument("--fixture-request", type=Path, required=True)
    _ = serve_parser.add_argument("--coordination-path", type=Path)
    _ = serve_parser.add_argument(
        "--coordination-mode", choices=MULTI_COORDINATION_MODES, default="notification"
    )
    readiness_parser = subparsers.add_parser("readiness")
    _ = readiness_parser.add_argument(
        "--work-root", type=Path, default=DEFAULT_WORK_ROOT
    )
    _ = readiness_parser.add_argument(
        "--ready-timeout", type=int, default=DEFAULT_READY_TIMEOUT
    )
    start_parser = subparsers.add_parser("start")
    _ = start_parser.add_argument("--work-root", type=Path, default=DEFAULT_WORK_ROOT)
    _ = start_parser.add_argument(
        "--ready-timeout", type=int, default=DEFAULT_READY_TIMEOUT
    )
    _ = start_parser.add_argument(
        "--fixture-request",
        action="append",
        required=True,
        metavar="NAME=PATH",
        help="one frozen session per device (dk_a=PATH and dk_b=PATH)",
    )
    stop_parser = subparsers.add_parser("stop")
    _ = stop_parser.add_argument("--work-root", type=Path, default=DEFAULT_WORK_ROOT)
    _ = stop_parser.add_argument(
        "--stop-timeout", type=int, default=DEFAULT_STOP_TIMEOUT
    )
    status_parser = subparsers.add_parser("status")
    _ = status_parser.add_argument("--work-root", type=Path, default=DEFAULT_WORK_ROOT)
    return parser.parse_args()


def main() -> int:
    args = parse_args()
    try:
        command = cast(str, args.command)
        if command == "serve":
            serve(
                cast(str, args.port),
                cast(Path, args.profile),
                cast(Path, args.fixture_request),
                coordination_path=cast(Path | None, args.coordination_path),
                coordination_mode=cast(str, args.coordination_mode),
            )
            return 0
        if command == "start":
            start_detached(
                work_root=cast(Path, args.work_root),
                ready_timeout=cast(int, args.ready_timeout),
                fixture_requests=parse_fixture_requests(
                    cast(list[str], args.fixture_request)
                ),
            )
            return 0
        if command == "stop":
            stop_detached(
                work_root=cast(Path, args.work_root),
                stop_timeout=cast(int, args.stop_timeout),
            )
            return 0
        if command == "status":
            return status_detached(work_root=cast(Path, args.work_root))
        if command == "readiness":
            readiness(
                work_root=cast(Path, args.work_root),
                ready_timeout=cast(int, args.ready_timeout),
            )
            return 0
        raise MultiFixtureError(f"unsupported command: {command}")
    except (
        MultiFixtureError,
        provider.Nrf52840Error,
        desktop_session.DesktopSessionError,
        fixture_session.FixtureSessionError,
        resource_lease.ResourceLeaseError,
        OSError,
        ValueError,
    ) as error:
        print(f"nRF52840 multi fixture error: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
