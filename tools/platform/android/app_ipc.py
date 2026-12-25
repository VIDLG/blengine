"""Drive the Tauri (or RN in-process) Android app on a physical device over ADB.

`run_harness_plan` is the fast, unified host transport for in-process mobile scene drivers:
1. clear stale handoff files and the run-scoped scene receipt,
2. push `bleng-scene.json` into the app's data directory (`run-as` for debuggable APKs,
   `su -c` for release APKs),
3. optionally cold-launch the activity (`launch=True`); in batched sessions (`launch=False`)
   the already-running app's plan watcher picks up the pushed plan directly,
4. serve sequenced in-band handoff requests (`handoff/<NNN>-<action>.req` -> `.ack`) and
   poll for the run-scoped receipt (`bleng-scene-receipt-<run_id>.json`) in one serialized
   ADB loop via `tools.platform.handoff_bridge`.

`run` (and the CLI) remain for standalone bootstrap and `--backend fake` smoke checks.
"""

from __future__ import annotations

import argparse
import contextlib
import json
import re
import subprocess
import sys
import tempfile
import time
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from tools.platform import handoff_bridge
from tools.platform.android import adb as android_adb
from tools.platform.handoff_bridge import plan_deadline, remaining, wait
from tools.scenes import receipts

APP = "dev.blengine.workbench"
ACTIVITY = f"{APP}/.MainActivity"
PLAN_NAME = receipts.TAURI.plan_name
BACKEND_MARKER = receipts.TAURI.marker_name
REAL_BACKEND = "real"
FAKE_BACKEND = "fake"
BOOTSTRAP_RECEIPT = receipts.TAURI.bootstrap_name
SCENE_RECEIPT = receipts.TAURI.scene_receipt
STAGED_PLAN = f"/data/local/tmp/{PLAN_NAME}"
STAGED_BACKEND = f"/data/local/tmp/{BACKEND_MARKER}"

_PREFIX = re.escape(receipts.PREFIX)
BOOTSTRAP_RE = re.compile(
    rf"^{_PREFIX}bootstrap=(?P<verdict>\w+(?: .*)?)$", re.MULTILINE
)
ADAPTER_RE = re.compile(rf"^{_PREFIX}adapter=(?P<state>\S+)$", re.MULTILINE)

BOOTSTRAP_WAIT = 30.0
ADAPTER_WAIT = 15.0
SCENE_WAIT = 240.0
POLL = handoff_bridge.FAST_POLL_SECONDS
HANDOFF_DIR = handoff_bridge.HANDOFF_DIR
MANAGED_HOST_ACTIONS = handoff_bridge.MANAGED_HOST_ACTIONS
BACKGROUND_ACTION = handoff_bridge.BACKGROUND_ACTION
ACTIVATE_ACTION = handoff_bridge.ACTIVATE_ACTION
_RECEIPT_SENTINEL = "__BLENG_RECEIPT_READY__"


class ReceiptMissing(RuntimeError):
    """The app ran but wrote no receipt (the launch or the push did not land)."""


class BackendNotApplied(RuntimeError):
    """The launch asked for the in-memory backend and another one was installed."""


def _adb(
    serial: str,
    *args: str,
    check: bool = True,
    timeout: float = 30.0,
    merge_stderr: bool = True,
) -> str:
    result = android_adb.run_command(
        android_adb.adb_command(serial, *args),
        timeout=timeout,
        check=False,
        merge_stderr=merge_stderr,
    )
    if check and result.returncode != 0:
        raise subprocess.CalledProcessError(
            result.returncode, result.args, result.stdout, result.stderr
        )
    return result.stdout


def _run_as(serial: str, *args: str, check: bool = True) -> str:
    return _adb(serial, "shell", "run-as", APP, *args, check=check)


def booted_serial() -> str:
    """The one attached device, refusing to guess when the choice is ambiguous."""
    result = android_adb.run_command(
        [str(android_adb.adb_executable()), "devices"], timeout=15.0, check=True
    )
    serials = [
        line.split("\t")[0]
        for line in result.stdout.splitlines()
        if line.endswith("\tdevice")
    ]
    if len(serials) != 1:
        raise SystemExit(
            f"expected exactly one attached device, found {len(serials)}; pass --serial"
        )
    return serials[0]


def verdict(receipt: str) -> str:
    match = BOOTSTRAP_RE.search(receipt)
    if match is None:
        raise ReceiptMissing("no bootstrap line in the receipt")
    return match.group("verdict")


def adapter_state(receipt: str) -> str | None:
    matches = ADAPTER_RE.findall(receipt)
    return matches[-1] if matches else None


@dataclass(frozen=True)
class SceneReport:
    """What the App said about the plan it was given."""

    verdict: str
    detail: str

    @property
    def passed(self) -> bool:
        return self.verdict == "passed"


def scene_result(document: dict | None) -> SceneReport | None:
    """The App's own last word about the plan, or `None` when it never gave one."""
    if document is None:
        return None
    verdict_value = receipts.verdict(document)
    if verdict_value is None:
        return None
    return SceneReport(verdict=verdict_value, detail=receipts.failure(document) or "")


def read_scene_receipt(
    serial: str, *, receipt_name: str = SCENE_RECEIPT
) -> dict | None:
    """The scene receipt currently on the device, parsed, or `None` when it is absent."""
    text = _run_as(serial, "cat", receipt_name, check=False)
    if not text.strip():
        return None
    try:
        document = json.loads(text)
    except json.JSONDecodeError:
        return None
    return document if isinstance(document, dict) else None


def marker_consumed(serial: str) -> bool:
    """Whether the plugin took the single-use owner marker."""
    return not _run_as(serial, "cat", BACKEND_MARKER, check=False).strip()


def outcome(*, bootstrap: str, report: SceneReport | None, plan_given: bool) -> int:
    """The exit code: a pushed plan must be answered, and answered `passed`."""
    if bootstrap != "installed":
        return 1
    if not plan_given:
        return 0
    if report is None:
        return 1
    return 0 if report.passed else 1


def push_plan(serial: str, plan: Path) -> None:
    _adb(serial, "push", str(plan), STAGED_PLAN)
    try:
        _run_as(serial, "cp", STAGED_PLAN, PLAN_NAME)
    finally:
        with contextlib.suppress(
            OSError, subprocess.SubprocessError, android_adb.AdbError
        ):
            _adb(serial, "shell", "rm", "-f", STAGED_PLAN, check=False, timeout=10.0)


def set_backend(
    serial: str,
    backend: str,
    *,
    app_id: str = APP,
    use_run_as: bool | None = None,
    deadline: float | None = None,
) -> None:
    """Select a non-default backend, and always clear a previous run's choice."""
    resolved_run_as = (
        _can_run_as(serial, app_id, deadline=deadline)
        if use_run_as is None
        else use_run_as
    )
    marker = BACKEND_MARKER
    _app_shell(
        serial,
        app_id,
        f"rm -f {_sh_quote(marker)}",
        use_run_as=resolved_run_as,
        check=False,
        deadline=deadline,
    )
    if backend == REAL_BACKEND:
        return
    with tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False) as handle:
        handle.write(f"{backend}\n")
        local = Path(handle.name)
    try:
        _adb(
            serial, "push", str(local), STAGED_BACKEND, timeout=remaining(deadline, 30)
        )
        copy_cmd = f"cp {_sh_quote(STAGED_BACKEND)} {_sh_quote(marker)}"
        if not resolved_run_as:
            copy_cmd += f" && chown $(stat -c %u:%g .) {_sh_quote(marker)}"
        _app_shell(
            serial,
            app_id,
            copy_cmd,
            use_run_as=resolved_run_as,
            check=True,
            deadline=deadline,
        )
    finally:
        local.unlink(missing_ok=True)
        if deadline is None or time.monotonic() < deadline:
            with contextlib.suppress(
                OSError,
                subprocess.SubprocessError,
                TimeoutError,
                android_adb.AdbError,
            ):
                _adb(
                    serial,
                    "shell",
                    "rm",
                    "-f",
                    STAGED_BACKEND,
                    check=False,
                    timeout=remaining(deadline, 10),
                )


def _can_run_as(serial: str, app_id: str, *, deadline: float | None = None) -> bool:
    result = android_adb.run_command(
        android_adb.adb_command(serial, "shell", "run-as", app_id, "true"),
        timeout=remaining(deadline, 15),
        check=False,
    )
    return result.returncode == 0


def _sh_quote(text: str) -> str:
    return "'" + text.replace("'", "'\\''") + "'"


def _app_shell(
    serial: str,
    app_id: str,
    command: str,
    *,
    use_run_as: bool,
    check: bool = False,
    deadline: float | None = None,
    merge_stderr: bool = True,
) -> str:
    """Execute one shell command inside `app_data_dir()` (debug via `run-as`, release via `su`)."""
    if use_run_as:
        return _adb(
            serial,
            "shell",
            f"run-as {_sh_quote(app_id)} sh -c {_sh_quote(command)}",
            check=check,
            timeout=remaining(deadline, 30),
            merge_stderr=merge_stderr,
        )
    data_dir = f"/data/user/0/{app_id}"
    return _adb(
        serial,
        "shell",
        f"su -c {_sh_quote(f'cd {_sh_quote(data_dir)} && {{ {command}; }}')}",
        check=check,
        timeout=remaining(deadline, 30),
        merge_stderr=merge_stderr,
    )


def _now_ms() -> int:
    return int(time.time() * 1000)


POST_BACKGROUND_PUBLISH_SETTLE_SECONDS = 1.5


def _background_app(serial: str, seconds: float, *, deadline: float) -> None:
    """Send the app to background and wait `seconds` without resuming it."""
    _adb(
        serial,
        "shell",
        "input",
        "keyevent",
        "KEYCODE_HOME",
        check=True,
        timeout=remaining(deadline, 30),
    )
    print(f"android_background=home seconds={seconds:.1f} at={_now_ms()}", flush=True)
    wait(seconds, deadline)


def _activate_app(serial: str, activity: str = ACTIVITY, *, deadline: float) -> None:
    _adb(
        serial,
        "shell",
        "am",
        "start",
        "-n",
        _sh_quote(activity),
        check=True,
        timeout=remaining(deadline, 30),
    )
    print(f"android_activate=resumed at={_now_ms()}", flush=True)


def _ack_app_handoff(
    serial: str,
    app_id: str,
    req_name: str,
    ack_name: str,
    *,
    use_run_as: bool,
    remove_req: bool,
    deadline: float | None = None,
) -> None:
    tmp_ack = f"{HANDOFF_DIR}/{ack_name}.tmp"
    final_ack = f"{HANDOFF_DIR}/{ack_name}"
    parts = [f"mkdir -p {HANDOFF_DIR}"]
    if not use_run_as:
        parts.append(f"chown $(stat -c %u:%g .) {HANDOFF_DIR}")
    if remove_req:
        parts.append(f"rm -f {HANDOFF_DIR}/{req_name}")
    parts.append(f"printf 'ready\\n' > {tmp_ack}")
    if not use_run_as:
        parts.append(f"chown $(stat -c %u:%g .) {tmp_ack}")
    parts.append(f"mv {tmp_ack} {final_ack}")
    _app_shell(
        serial,
        app_id,
        " && ".join(parts),
        use_run_as=use_run_as,
        check=True,
        deadline=deadline,
    )


def run_harness_plan(
    *,
    serial: str,
    plan: dict[str, Any],
    timeout: float,
    deadline: float | None = None,
    on_handoff: Callable[[str], None],
    app_id: str = APP,
    activity: str = ACTIVITY,
    backend: str = REAL_BACKEND,
    launch: bool = True,
    use_root: bool | None = None,
) -> dict[str, Any]:
    """Push a merged harness-mode plan into `app_data_dir()`, serve handoffs, and read receipt.

    When `launch=False`, reuses the already-running candidate process (batched session or
    already-launched `AndroidCandidateOwner`); the in-app watcher picks up `bleng-scene.json`
    and writes the run-scoped receipt `bleng-scene-receipt-<run_id>.json`.
    """
    deadline = plan_deadline(timeout, deadline)
    use_run_as = _can_run_as(serial, app_id, deadline=deadline)
    if not use_run_as and use_root is False:
        raise android_adb.AdbError(
            f"run-as refused for {app_id} and root fallback was not authorized (--use-root)"
        )
    run_id = plan.get("run_id") if isinstance(plan.get("run_id"), str) else None
    receipt_name = receipts.TAURI.receipt_for(run_id)
    cleanup_targets = [HANDOFF_DIR, PLAN_NAME, receipt_name]
    if launch:
        cleanup_targets.extend([BOOTSTRAP_RECEIPT, SCENE_RECEIPT])
    setup_cmd = (
        "rm -rf "
        + " ".join(_sh_quote(target) for target in cleanup_targets)
        + f" && mkdir -p {_sh_quote(HANDOFF_DIR)}"
    )
    if not use_run_as:
        setup_cmd += f" && chown $(stat -c %u:%g .) {_sh_quote(HANDOFF_DIR)}"
    _app_shell(
        serial,
        app_id,
        setup_cmd,
        use_run_as=use_run_as,
        check=True,
        deadline=deadline,
    )
    if backend != REAL_BACKEND:
        set_backend(
            serial, backend, app_id=app_id, use_run_as=use_run_as, deadline=deadline
        )
    elif launch:
        _app_shell(
            serial,
            app_id,
            f"rm -f {_sh_quote(BACKEND_MARKER)}",
            use_run_as=use_run_as,
            check=False,
            deadline=deadline,
        )

    staged_plan = f"/data/local/tmp/{app_id}-{PLAN_NAME}"
    with tempfile.NamedTemporaryFile(
        "w", suffix=".json", encoding="utf-8", delete=False
    ) as handle:
        json.dump(plan, handle, indent=2)
        handle.write("\n")
        local_plan = Path(handle.name)
    try:
        _adb(
            serial,
            "push",
            str(local_plan),
            staged_plan,
            timeout=remaining(deadline, 30),
        )
        copy_cmd = f"cp {_sh_quote(staged_plan)} {_sh_quote(PLAN_NAME + '.tmp')}"
        if not use_run_as:
            copy_cmd += f" && chown $(stat -c %u:%g .) {_sh_quote(PLAN_NAME + '.tmp')}"
        copy_cmd += f" && mv {_sh_quote(PLAN_NAME + '.tmp')} {_sh_quote(PLAN_NAME)}"
        _app_shell(
            serial,
            app_id,
            copy_cmd,
            use_run_as=use_run_as,
            check=True,
            deadline=deadline,
        )
    finally:
        local_plan.unlink(missing_ok=True)
        if time.monotonic() < deadline:
            with contextlib.suppress(
                OSError,
                subprocess.SubprocessError,
                TimeoutError,
                android_adb.AdbError,
            ):
                _adb(
                    serial,
                    "shell",
                    "rm",
                    "-f",
                    _sh_quote(staged_plan),
                    check=False,
                    timeout=remaining(deadline, 10),
                )

    remaining(deadline)
    if launch:
        _adb(
            serial,
            "shell",
            "am",
            "force-stop",
            _sh_quote(app_id),
            check=False,
            timeout=remaining(deadline, 30),
        )
        _adb(
            serial,
            "shell",
            "am",
            "start",
            "-n",
            _sh_quote(activity),
            timeout=remaining(deadline, 30),
        )

    handled_sequenced: set[str] = set()
    raw_steps = plan.get("steps")
    expected = (
        handoff_bridge.expected_sequenced_requests(raw_steps)
        if (
            run_id
            and plan.get("sequenced_handoffs") is True
            and isinstance(raw_steps, list)
        )
        else ()
    )
    poll_cmd = (
        f"ls {_sh_quote(HANDOFF_DIR)} 2>/dev/null || true; "
        f"[ -f {_sh_quote(receipt_name)} ] && echo {_RECEIPT_SENTINEL} || true"
    )

    def remove_plan() -> None:
        # The next plan clears stale files before staging. Do not issue device
        # commands past the scene deadline, even for this best-effort removal.
        if time.monotonic() < deadline:
            _app_shell(
                serial,
                app_id,
                f"rm -rf {PLAN_NAME} {HANDOFF_DIR}",
                use_run_as=use_run_as,
                check=False,
                deadline=deadline,
            )

    try:
        document: dict[str, Any] | None = None
        while time.monotonic() < deadline:
            before = len(handled_sequenced)
            output = _app_shell(
                serial,
                app_id,
                poll_cmd,
                use_run_as=use_run_as,
                check=True,
                deadline=deadline,
                merge_stderr=False,
            )
            tokens = output.split()
            receipt_ready = _RECEIPT_SENTINEL in tokens
            names = [token for token in tokens if token != _RECEIPT_SENTINEL]

            for name in sorted(names):
                if name.endswith((handoff_bridge.handoffs.ACK_SUFFIX, ".ack")):
                    continue
                sequenced = handoff_bridge.SEQUENCED_REQ_RE.fullmatch(name)
                if sequenced is not None and name in handled_sequenced:
                    continue
                action, ack_name = handoff_bridge.parse_request_name(name)
                remove_req = sequenced is None
                is_supported = (
                    action == BACKGROUND_ACTION
                    or action == ACTIVATE_ACTION
                    or action in MANAGED_HOST_ACTIONS
                )
                if not is_supported and not (expected and name.endswith(".req")):
                    continue
                raw_body = _app_shell(
                    serial,
                    app_id,
                    f"cat {_sh_quote(f'{HANDOFF_DIR}/{name}')} 2>/dev/null || true",
                    use_run_as=use_run_as,
                    check=True,
                    deadline=deadline,
                    merge_stderr=False,
                )
                if not handoff_bridge.request_matches_run(raw_body, run_id):
                    continue
                if (
                    expected
                    and (ack_name is not None or name.endswith(".req"))
                    and (
                        len(handled_sequenced) >= len(expected)
                        or name != expected[len(handled_sequenced)]
                    )
                ):
                    raise RuntimeError(f"unexpected sequenced Android handoff: {name}")
                if not is_supported:
                    continue
                print(f"android_handoff={action} requested at={_now_ms()}", flush=True)
                handoff_bridge.dispatch_handoff_request(
                    action=action,
                    raw_body=raw_body,
                    on_handoff=on_handoff,
                    on_background=lambda seconds: _background_app(
                        serial, seconds, deadline=deadline
                    ),
                    on_activate=lambda: _activate_app(
                        serial, activity=activity, deadline=deadline
                    ),
                    post_publish_settle=lambda: wait(
                        POST_BACKGROUND_PUBLISH_SETTLE_SECONDS, deadline
                    ),
                    deadline=deadline,
                )
                remaining(deadline)
                _ack_app_handoff(
                    serial,
                    app_id,
                    name,
                    ack_name,
                    use_run_as=use_run_as,
                    remove_req=remove_req,
                    deadline=deadline,
                )
                if sequenced is not None:
                    handled_sequenced.add(name)
                print(
                    f"android_handoff={action} acknowledged at={_now_ms()}", flush=True
                )

            advanced = bool(expected) and len(handled_sequenced) > before
            if advanced and len(handled_sequenced) == len(expected):
                # Re-poll for unexpected requests after the last ACK even if a verdict is ready.
                continue

            if receipt_ready:
                text = _app_shell(
                    serial,
                    app_id,
                    f"cat {_sh_quote(receipt_name)} 2>/dev/null || true",
                    use_run_as=use_run_as,
                    check=True,
                    deadline=deadline,
                    merge_stderr=False,
                )
                if text.strip():
                    try:
                        parsed = json.loads(text)
                    except json.JSONDecodeError:
                        parsed = None
                    if (
                        isinstance(parsed, dict)
                        and scene_result(parsed) is not None
                        and (run_id is None or parsed.get("run_id") == run_id)
                    ):
                        document = parsed
                        break

            wait(POLL, deadline)
        if document is None:
            raise ReceiptMissing(
                f"the Android harness did not write {receipt_name} within {timeout:.0f}s"
            )
    except BaseException as primary:
        try:
            remove_plan()
        except Exception as cleanup:  # noqa: BLE001 -- keep the host action error primary.
            primary.add_note(f"Android IPC cleanup failed: {cleanup}")
        raise
    remove_plan()
    remaining(deadline)
    return document


def run(
    serial: str,
    plan: Path | None,
    wait: float,
    backend: str = REAL_BACKEND,
) -> int:
    """Standalone bootstrap and fake-backend smoke check for the Tauri Android APK."""
    _run_as(
        serial,
        "rm",
        "-rf",
        HANDOFF_DIR,
        BOOTSTRAP_RECEIPT,
        SCENE_RECEIPT,
        check=False,
    )
    set_backend(serial, backend)
    if plan is not None:
        push_plan(serial, plan)
    else:
        _run_as(serial, "rm", "-f", PLAN_NAME, check=False)
    _adb(serial, "shell", "am", "force-stop", APP, check=False)
    _adb(serial, "shell", "am", "start", "-n", ACTIVITY)

    deadline = time.monotonic() + BOOTSTRAP_WAIT
    receipt = ""
    while time.monotonic() < deadline:
        receipt = _run_as(serial, "cat", BOOTSTRAP_RECEIPT, check=False)
        if "bootstrap=" in receipt:
            break
        time.sleep(POLL)
    if "bootstrap=" not in receipt:
        raise ReceiptMissing("the bootstrap receipt was never written")

    if backend != REAL_BACKEND and not marker_consumed(serial):
        raise BackendNotApplied(
            f"the launch asked for the {backend} backend; the plugin did not consume "
            f"{BACKEND_MARKER}"
        )

    deadline = time.monotonic() + ADAPTER_WAIT
    while "adapter=" not in receipt and time.monotonic() < deadline:
        time.sleep(POLL)
        receipt = _run_as(serial, "cat", BOOTSTRAP_RECEIPT, check=False)

    document = None
    if plan is not None:
        deadline = time.monotonic() + wait
        while time.monotonic() < deadline:
            document = read_scene_receipt(serial)
            if scene_result(document) is not None:
                break
            time.sleep(POLL)

    adapter = adapter_state(receipt) or "not-observed"
    scene = scene_result(document)
    summary = (
        f"android_bootstrap={verdict(receipt)} adapter={adapter} "
        f"scene={scene.verdict if scene else 'not-requested'}"
    )
    if backend != REAL_BACKEND:
        summary += f" backend={backend}"
    print(f"{summary} device={serial}")
    if scene is not None and scene.detail:
        print(f"android_scene={scene.verdict}: {scene.detail}", file=sys.stderr)
    if scene is not None and document is not None:
        steps = receipts.steps(document) or []
        start = document.get("started_at_ms")
        duration = document.get("duration_ms")
        if isinstance(start, int) and isinstance(duration, int):
            print(f"android_scene_window={start}-{start + duration}")
        for step in steps:
            if not isinstance(step, dict):
                continue
            observed = step.get("observed") or step.get("failure")
            print(f"  {step.get('op')} ok={step.get('ok')} {str(observed)[:180]}")
    code = outcome(
        bootstrap=verdict(receipt), report=scene, plan_given=plan is not None
    )
    if plan is not None and scene is None:
        print(
            "android_scene=missing: the plan was pushed and the App never answered it "
            "(a stale install can reject a plan it cannot parse)",
            file=sys.stderr,
        )
    return code


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--serial", default=None, help="adb serial (default: the only device)"
    )
    parser.add_argument(
        "--plan",
        type=Path,
        default=None,
        help="scene plan to drive after the bootstrap (e.g. tests/scenes/scan.json)",
    )
    parser.add_argument(
        "--backend",
        choices=(REAL_BACKEND, FAKE_BACKEND),
        default=REAL_BACKEND,
        help="`fake` installs the in-memory backend (no radio, no permission prompt); the "
        "default `real` uses the phone's own controller through the Rust Android backend "
        "(`backends/android`)",
    )
    parser.add_argument(
        "--wait",
        type=float,
        default=SCENE_WAIT,
        help="seconds to wait for the scene verdict after the bootstrap",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    serial = args.serial or booted_serial()
    try:
        return run(
            serial,
            args.plan,
            args.wait,
            backend=args.backend,
        )
    except (ReceiptMissing, BackendNotApplied) as error:
        print(f"android_scene=error: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
