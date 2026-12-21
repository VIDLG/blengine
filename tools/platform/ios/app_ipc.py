"""Drive the Tauri iOS workbench app on a physical iPhone over `xcrun devicectl`.

Mirror of `tools/platform/android/app_ipc.py` for physical iOS devices:

1. Push the merged harness plan (`Documents/bleng-scene.json`) into the app's container via
   `xcrun devicectl device copy to`, carrying `run_id` and `sequenced_handoffs: true`.
2. Either reuse the already-running formal candidate process (`launch=False`, which watches
   `Documents/bleng-scene.json` without restarting the app or changing its PID/boot_id) or
   launch the app with `BLENG_SCENE_PLAN` + run-scoped `BLENG_SCENE_RECEIPT`.
3. Poll `Documents/handoff/` for monotonic sequenced handoff requests (`001-publish.req`,
   `002-background.req`, `003-activate.req`, ...), execute each host action once, and push
   `<seq>-<action>.ack` back to `Documents/handoff/`. The in-app `scene.rs` executor deletes
   both `.req` and `.ack` itself, so the host never needs `devicectl` file deletion.
4. Pull the run-scoped receipt (`Documents/bleng-scene-receipt-<run_id>.json`) once the app
   writes a verdict.
"""

from __future__ import annotations

import json
import shutil
import subprocess
import tempfile
import threading
import time
from collections.abc import Callable
from pathlib import Path
from typing import Any

from tools.platform import handoff_bridge
from tools.platform.handoff_bridge import (
    FAST_POLL_SECONDS,
    dispatch_handoff_request,
    parse_request_name,
    plan_deadline,
    remaining,
    request_matches_run,
    wait,
)
from tools.scenes import handoffs, receipts

MANAGED_HOST_ACTIONS = handoff_bridge.MANAGED_HOST_ACTIONS
BACKGROUND_ACTION = handoff_bridge.BACKGROUND_ACTION
ACTIVATE_ACTION = handoff_bridge.ACTIVATE_ACTION

PLAN_NAME = f"Documents/{receipts.TAURI.plan_name}"
RECEIPT_NAME = f"Documents/{receipts.TAURI.scene_receipt}"
BOOTSTRAP_RECEIPT = f"Documents/{receipts.TAURI.bootstrap_name}"
HANDOFF_DIR = "Documents/handoff"
POLL = FAST_POLL_SECONDS
_PENDING_RECEIPT_INTERVAL = 0.5
BACKGROUND_HOST_BUNDLE_ID = "com.apple.Preferences"
POST_BACKGROUND_PUBLISH_SETTLE_SECONDS = 1.5


class IosDeviceSceneError(RuntimeError):
    """The physical iPhone Tauri scene could not be delivered or did not answer."""


def _devicectl(
    *args: str, check: bool = True, timeout: float = 60.0
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["xcrun", "devicectl", *args],
        check=check,
        capture_output=True,
        text=True,
        timeout=timeout,
    )


def install_app(device: str, app_path: Path, *, timeout: float = 120.0) -> None:
    """Install a signed Tauri iOS `.app` bundle on a physical iPhone."""
    _devicectl(
        "device", "install", "app", "--device", device, str(app_path), timeout=timeout
    )


def _devicectl_timeout_arg(timeout: float) -> str:
    # CoreDevice refuses `--timeout` values below 5 seconds.
    return str(max(5, int(timeout)))


def copy_to_container(
    device: str,
    bundle_id: str,
    source: Path,
    destination: str,
    *,
    timeout: float = 10.0,
    attempts: int = 3,
    deadline: float | None = None,
) -> None:
    last_error: BaseException | None = None
    for attempt in range(max(1, attempts)):
        sdk_timeout = _devicectl_timeout_arg(remaining(deadline, timeout))
        try:
            _devicectl(
                "device",
                "copy",
                "to",
                "--device",
                device,
                "--timeout",
                sdk_timeout,
                "--domain-type",
                "appDataContainer",
                "--domain-identifier",
                bundle_id,
                "--source",
                str(source),
                "--destination",
                destination,
                timeout=remaining(deadline, timeout + 2.0),
            )
            remaining(deadline)
            return
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
            last_error = error
            if attempt + 1 < attempts:
                wait(0.3 * (attempt + 1), deadline)
    assert last_error is not None
    raise last_error


def copy_from_container(
    device: str,
    bundle_id: str,
    source: str,
    destination: Path,
    *,
    check: bool = False,
    timeout: float = 10.0,
    deadline: float | None = None,
) -> bool:
    try:
        result = _devicectl(
            "device",
            "copy",
            "from",
            "--device",
            device,
            "--timeout",
            _devicectl_timeout_arg(remaining(deadline, timeout)),
            "--domain-type",
            "appDataContainer",
            "--domain-identifier",
            bundle_id,
            "--source",
            source,
            "--destination",
            str(destination),
            check=check,
            timeout=remaining(deadline, timeout + 2.0),
        )
        remaining(deadline)
    except subprocess.TimeoutExpired:
        if check:
            raise
        return False
    return result.returncode == 0


def launch_app(
    device: str,
    bundle_id: str,
    *,
    env: dict[str, str] | None = None,
    terminate_existing: bool = False,
    timeout: float = 60.0,
) -> None:
    """Launch or activate an iOS app via `devicectl`.

    Defaults to `terminate_existing=False` so activating a running formal app never kills
    its process or invalidates its pinned PID / `boot_id`.
    """
    argv = ["device", "process", "launch", "--device", device]
    if terminate_existing:
        argv.append("--terminate-existing")
    if env:
        argv.extend(["--environment-variables", json.dumps(env)])
    argv.append(bundle_id)
    _devicectl(*argv, timeout=timeout)


def activate_app(device: str, bundle_id: str, *, timeout: float = 30.0) -> None:
    """Bring an already-running app back to the foreground without restarting it."""
    launch_app(device, bundle_id, env=None, terminate_existing=False, timeout=timeout)


def background_app(
    device: str, seconds: float, *, timeout: float = 30.0, deadline: float | None = None
) -> None:
    """Move our app to the background by activating Settings, and hold for `seconds`.

    Leaves our app backgrounded so subsequent host `publish` actions happen while backgrounded;
    `activate_app` restores our app to the foreground when the plan requests `activate`.
    """
    _devicectl(
        "device",
        "process",
        "launch",
        "--device",
        device,
        BACKGROUND_HOST_BUNDLE_ID,
        check=True,
        timeout=remaining(deadline, timeout),
    )
    wait(seconds, deadline)


def _ack_handoff(
    device: str, bundle_id: str, ack_name: str, scratch: Path, *, deadline: float | None
) -> None:
    ack_file = scratch / ack_name
    ack_file.write_text("ready\n", encoding="ascii")
    last_error: BaseException | None = None
    for attempt in range(3):
        try:
            copy_to_container(
                device,
                bundle_id,
                ack_file,
                f"{HANDOFF_DIR}/{ack_name}",
                attempts=1,
                deadline=deadline,
            )
            return
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as exc:
            last_error = exc
            if attempt < 2:
                wait(0.25, deadline)
    assert last_error is not None
    raise last_error


def _sequenced_requests(steps: list[Any]) -> tuple[str, ...]:
    """Predict only one-request-per-handoff plans, never compound background actions."""
    requests = []
    for step in steps:
        if not isinstance(step, dict) or step.get("op") == BACKGROUND_ACTION:
            return ()
        if step.get("op") != "handoff":
            continue
        action = step.get("action")
        if not isinstance(action, str) or action not in MANAGED_HOST_ACTIONS:
            return ()
        requests.append(f"{len(requests) + 1:03}-{action}.req")
    return tuple(requests)


def _poll_ios_handoffs_once(
    device: str,
    bundle_id: str,
    *,
    on_handoff: Callable[[str], None],
    on_background: Callable[[float], None] | None,
    on_activate: Callable[[], None] | None,
    local_handoff: Path,
    handled: set[str],
    scratch: Path,
    run_id: str | None = None,
    deadline: float | None = None,
    expected: tuple[str, ...] = (),
) -> None:
    """Pull `Documents/handoff/` once, execute any new host request once, and push its ack."""
    shutil.rmtree(local_handoff, ignore_errors=True)
    local_handoff.mkdir(parents=True, exist_ok=True)
    pulled = copy_from_container(
        device, bundle_id, HANDOFF_DIR, local_handoff, check=False, deadline=deadline
    )
    if not pulled:
        return
    entries = sorted(
        path
        for path in local_handoff.rglob("*")
        if path.is_file()
        and not path.name.endswith(handoffs.ACK_SUFFIX)
        and not path.name.endswith(".ack")
    )
    bg_fn = (
        on_background
        if on_background is not None
        else lambda seconds: background_app(device, seconds, deadline=deadline)
    )
    act_fn = (
        on_activate
        if on_activate is not None
        else lambda: activate_app(device, bundle_id, timeout=remaining(deadline, 30))
    )
    for entry in entries:
        name = entry.name
        if name in handled:
            continue
        raw_body = entry.read_text(encoding="utf-8", errors="replace")
        if not request_matches_run(raw_body, run_id):
            continue
        action, ack_name = parse_request_name(name)
        if (
            expected
            and (ack_name is not None or name.endswith(".req"))
            and (len(handled) >= len(expected) or name != expected[len(handled)])
        ):
            raise IosDeviceSceneError("unexpected sequenced iOS handoff")
        dispatched = dispatch_handoff_request(
            action=action,
            raw_body=raw_body,
            on_handoff=on_handoff,
            on_background=bg_fn,
            on_activate=act_fn,
            post_publish_settle=lambda: wait(
                POST_BACKGROUND_PUBLISH_SETTLE_SECONDS, deadline
            ),
            deadline=deadline,
        )
        if dispatched:
            handled.add(name)
            remaining(deadline)
            _ack_handoff(device, bundle_id, ack_name, scratch, deadline=deadline)


def _serve_ios_handoffs(
    device: str,
    bundle_id: str,
    *,
    on_handoff: Callable[[str], None],
    on_background: Callable[[float], None] | None,
    on_activate: Callable[[], None] | None,
    stop: threading.Event,
    errors: list[BaseException],
    scratch: Path,
    run_id: str | None = None,
) -> None:
    """Poll `Documents/handoff/` on the iPhone, run each host action once, and push its ack."""
    local_handoff = scratch / "pulled-handoff"
    handled: set[str] = set()
    while not stop.is_set():
        try:
            _poll_ios_handoffs_once(
                device,
                bundle_id,
                on_handoff=on_handoff,
                on_background=on_background,
                on_activate=on_activate,
                local_handoff=local_handoff,
                handled=handled,
                scratch=scratch,
                run_id=run_id,
            )
        except BaseException as exc:  # noqa: BLE001
            errors.append(exc)
            return
        time.sleep(POLL)


def receipt_container_path(run_id: str | None) -> str:
    """Run-scoped receipt path so `devicectl` never confuses a stale receipt with a new run."""
    if run_id:
        return f"Documents/bleng-scene-receipt-{run_id}.json"
    return RECEIPT_NAME


def run_harness_plan(
    *,
    device: str,
    bundle_id: str,
    plan: dict[str, Any],
    timeout: float,
    deadline: float | None = None,
    on_handoff: Callable[[str], None],
    on_background: Callable[[float], None] | None = None,
    on_activate: Callable[[], None] | None = None,
    app_path: Path | None = None,
    launch: bool = True,
) -> dict[str, Any]:
    """Stage a merged harness-mode plan onto a physical iPhone, serve handoffs, and read receipt.

    When `launch=False`, assumes the formal candidate process is already running (installed and
    launched by `IosCandidateOwner`) and watching `Documents/bleng-scene.json` without restart.
    All `devicectl` container copies run sequentially on one loop so concurrent house_arrest
    sessions never contend on the same app container.
    """
    deadline = plan_deadline(timeout, deadline)
    if app_path is not None:
        install_app(device, app_path, timeout=remaining(deadline, 120))

    run_id = plan.get("run_id") if isinstance(plan.get("run_id"), str) else None
    remote_receipt = receipt_container_path(run_id)

    with tempfile.TemporaryDirectory(prefix="bleng-tauri-ios-") as tmp:
        scratch = Path(tmp)
        plan_file = scratch / receipts.TAURI.plan_name
        plan_file.write_text(json.dumps(plan, indent=2) + "\n", encoding="utf-8")
        copy_to_container(device, bundle_id, plan_file, PLAN_NAME, deadline=deadline)
        remaining(deadline)

        if launch:
            launch_app(
                device,
                bundle_id,
                env={
                    "BLENG_SCENE_PLAN": PLAN_NAME,
                    "BLENG_SCENE_RECEIPT": remote_receipt,
                    "BLENG_BOOTSTRAP_RECEIPT": BOOTSTRAP_RECEIPT,
                },
                terminate_existing=True,
                timeout=remaining(deadline, 60),
            )

        local_handoff = scratch / "pulled-handoff"
        handled: set[str] = set()
        raw_steps = plan.get("steps")
        has_handoffs = not isinstance(raw_steps, list) or any(
            isinstance(step, dict) and step.get("op") in {BACKGROUND_ACTION, "handoff"}
            for step in raw_steps
        )
        expected = ()
        if (
            run_id
            and plan.get("sequenced_handoffs") is True
            and isinstance(raw_steps, list)
            and on_background is None
            and on_activate is None
        ):
            expected = _sequenced_requests(raw_steps)
        next_receipt = time.monotonic() + _PENDING_RECEIPT_INTERVAL
        receipt_local = scratch / Path(remote_receipt).name
        document: dict[str, Any] | None = None
        while time.monotonic() < deadline:
            before = len(handled)
            if has_handoffs:
                _poll_ios_handoffs_once(
                    device,
                    bundle_id,
                    on_handoff=on_handoff,
                    on_background=on_background,
                    on_activate=on_activate,
                    local_handoff=local_handoff,
                    handled=handled,
                    scratch=scratch,
                    run_id=run_id,
                    deadline=deadline,
                    expected=expected,
                )
            left = remaining(deadline)
            advanced = bool(expected) and len(handled) > before
            if advanced and len(handled) == len(expected):
                # Poll for unexpected requests after the last ACK, even if a verdict is ready.
                continue
            if (
                len(handled) < len(expected)
                and left > _PENDING_RECEIPT_INTERVAL
                and time.monotonic() < next_receipt
            ):
                if not advanced:
                    wait(POLL, deadline)
                continue
            receipt_local.unlink(missing_ok=True)
            if (
                copy_from_container(
                    device,
                    bundle_id,
                    remote_receipt,
                    receipt_local,
                    check=False,
                    deadline=deadline,
                )
                and receipt_local.is_file()
            ):
                try:
                    parsed = json.loads(receipt_local.read_text(encoding="utf-8"))
                except ValueError:
                    parsed = None
                if (
                    isinstance(parsed, dict)
                    and receipts.verdict(parsed) is not None
                    and (run_id is None or parsed.get("run_id") == run_id)
                ):
                    document = parsed
                    break
            # A failed App may never send the next request. ACKs must not reset this bound.
            next_receipt = time.monotonic() + _PENDING_RECEIPT_INTERVAL
            if not advanced:
                wait(POLL, deadline)
        if document is None:
            raise IosDeviceSceneError(
                f"the iOS harness did not write {remote_receipt} within {timeout:.0f}s"
            )
        remaining(deadline)
        return document
