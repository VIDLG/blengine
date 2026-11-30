"""Drive the Tauri Android app's bootstrap (and one scene) on a device.

The Android app installs its BLE owner from Kotlin (`BlengBootstrap.kt` → `src/android.rs`) and
records facts in a receipt; a host-pushed scene plan makes it drive the real dashboard through the
plugin, the host and the Android backend. This tool is the host side of both contracts:

1. push `bleng-scene.json` into the app's files directory, when a plan was given,
2. with `--backend fake`, also push the marker that selects the in-memory backend instead of the
   phone's radio (the same plan files the macOS and iOS lanes run),
2. clear the previous receipts and start the activity,
3. with `--coordination`, tell the fixture after ~30 s that the app has subscribed (its
   `subscription-enabled` marker makes it set the value that notifies), and acknowledge the
   disable when the scene ends,
4. read the receipt lines back (`bootstrap=…`, `adapter=…`, `scene=…`, `notification=…`) and, for
   a scene, the JSON receipt with every step's observation.

`run-as` is used instead of root: the debug build is debuggable, so the app's own uid can copy the
plan in and read the receipts out. Nothing here installs, grants permissions or changes device
state beyond starting the app; the recipe does the install, and permissions are a human/adb step.

What it proves: the platform bootstrap assembled the Kotlin backend into one Rust image, and — with
a plan — that a command crossed the webview, the plugin and the host to the radio and back. What it
does not prove by itself: which peer answered; that is in the scene receipt's observations.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

APP = "dev.blengine.workbench"
ACTIVITY = f"{APP}/.MainActivity"
PLAN_NAME = "bleng-scene.json"
BACKEND_MARKER = "bleng-scene-backend"
BOOTSTRAP_RECEIPT = "files/bleng-bootstrap.txt"
SCENE_RECEIPT = "files/bleng-scene-receipt.json"
STAGED_PLAN = "/data/local/tmp/bleng-scene.json"
STAGED_BACKEND = "/data/local/tmp/bleng-scene-backend"

BOOTSTRAP_RE = re.compile(r"^bleng: bootstrap=(?P<verdict>\w+(?: .*)?)$", re.MULTILINE)
ADAPTER_RE = re.compile(r"^bleng: adapter=(?P<state>\S+)$", re.MULTILINE)
BACKEND_RE = re.compile(r"^bleng: backend=(?P<backend>\w+)$", re.MULTILINE)
SCENE_RE = re.compile(
    r"^bleng: scene=(?P<verdict>\w+) code=(?P<code>\d+)$", re.MULTILINE
)

BOOTSTRAP_WAIT = 30.0
ADAPTER_WAIT = 15.0
SCENE_WAIT = 240.0
POLL = 0.5
# Seconds after the launch before the fixture is told the app has subscribed. Scan (5 s) +
# connect + discovery + subscribe normally finish well inside this; the scene then waits long
# enough that a slow start is still covered.
ENABLE_AFTER = 30.0


class ReceiptMissing(RuntimeError):
    """The app ran but wrote no receipt (the launch or the push did not land)."""


class BackendNotApplied(RuntimeError):
    """The launch asked for the in-memory backend and another one was installed."""


def _adb(serial: str, *args: str, check: bool = True) -> str:
    result = subprocess.run(
        ["adb", "-s", serial, *args], capture_output=True, text=True, check=False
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
    serials = [
        line.split("\t")[0]
        for line in subprocess.run(
            ["adb", "devices"], capture_output=True, text=True, check=True
        ).stdout.splitlines()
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


def backend_state(receipt: str) -> str | None:
    """Which backend installed the owner, as the app itself reported it.

    Only the fake path writes this line, so its absence means a platform backend — which is how
    a launch that lost its opt-in marker is caught instead of being reported as a fake run.
    """
    match = BACKEND_RE.search(receipt)
    return match.group("backend") if match else None


def scene_result(receipt: str) -> tuple[str, int] | None:
    match = SCENE_RE.search(receipt)
    if match is None:
        return None
    return match.group("verdict"), int(match.group("code"))


def push_plan(serial: str, plan: Path) -> None:
    _adb(serial, "push", str(plan), STAGED_PLAN)
    _run_as(serial, "cp", STAGED_PLAN, f"files/{PLAN_NAME}")


def set_backend(serial: str, backend: str) -> None:
    """Selects the in-memory backend, and always clears a previous run's choice.

    The app cannot be given an environment variable, so a file beside the plan is the opt-in.
    Removing it on a radio run is not optional: a marker left behind would turn the next radio
    scene into a fake one and make a real-evidence run silently meaningless.
    """
    marker = f"files/{BACKEND_MARKER}"
    _run_as(serial, "rm", "-f", marker, check=False)
    if backend != "fake":
        return
    with tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False) as handle:
        handle.write("fake\n")
        local = Path(handle.name)
    try:
        _adb(serial, "push", str(local), STAGED_BACKEND)
        _run_as(serial, "cp", STAGED_BACKEND, marker)
    finally:
        local.unlink(missing_ok=True)


def _enable_subscription(directory: Path) -> None:
    """Tell the fixture the app has subscribed, so it sets the value that notifies."""
    try:
        directory.mkdir(parents=True, exist_ok=True)
        (directory / "subscription-enabled").write_text("ready\n", encoding="ascii")
    except OSError as error:
        print(
            f"android_scene: cannot enable the subscription: {error}", file=sys.stderr
        )


def _finish_coordination(directory: Path) -> str:
    """Acknowledge the disable and report whether the fixture applied a value."""
    applied = (directory / "value-applied").is_file()
    try:
        (directory / "subscription-disabled").write_text("ready\n", encoding="ascii")
    except OSError:
        pass
    return "applied" if applied else "unknown"


def _now_ms() -> int:
    return int(time.time() * 1000)


def _background_cycle(
    serial: str, after: float, duration: float, coordination: Path | None
) -> None:
    """Send the app home, let the fixture notify, then bring it back.

    The App has no foreground service (the RN lane has one), so this deliberately measures the
    plain platform behaviour: what a backgrounded process still receives, and what it only
    drains on resume.
    """
    time.sleep(after)
    _adb(serial, "shell", "input", "keyevent", "KEYCODE_HOME", check=False)
    print(f"android_background=home at={_now_ms()}", flush=True)
    if coordination is not None:
        _enable_subscription(coordination)
        print(f"android_background=subscription-enabled at={_now_ms()}", flush=True)
    time.sleep(duration)
    _adb(serial, "shell", "am", "start", "-n", ACTIVITY, check=False)
    print(f"android_background=resumed at={_now_ms()}", flush=True)


def run(
    serial: str,
    plan: Path | None,
    wait: float,
    coordination: Path | None = None,
    enable_after: float = ENABLE_AFTER,
    background_after: float | None = None,
    background_for: float = 10.0,
    backend: str = "real",
) -> int:
    _run_as(serial, "rm", "-f", BOOTSTRAP_RECEIPT, SCENE_RECEIPT, check=False)
    set_backend(serial, backend)
    if plan is not None:
        push_plan(serial, plan)
    else:
        # A plan left by an earlier run must not turn a bootstrap check into a scene run.
        _run_as(serial, "rm", "-f", f"files/{PLAN_NAME}", check=False)
    _adb(serial, "shell", "am", "force-stop", APP, check=False)
    _adb(serial, "shell", "am", "start", "-n", ACTIVITY)

    timer = None
    if background_after is not None:
        worker = threading.Thread(
            target=_background_cycle,
            args=(serial, background_after, background_for, coordination),
            daemon=True,
        )
        worker.start()
    elif coordination is not None:
        timer = threading.Timer(
            enable_after, _enable_subscription, args=(coordination,)
        )
        timer.daemon = True
        timer.start()

    deadline = time.monotonic() + BOOTSTRAP_WAIT
    receipt = ""
    while time.monotonic() < deadline:
        receipt = _run_as(serial, "cat", BOOTSTRAP_RECEIPT, check=False)
        if "bootstrap=" in receipt:
            break
        time.sleep(POLL)
    if "bootstrap=" not in receipt:
        raise ReceiptMissing("the bootstrap receipt was never written")

    # The opt-in marker is a file beside the plan, so a stale process or a lost push can leave a
    # "fake" launch driving the phone's controller. The app writes which backend it installed; a
    # run that asked for the in-memory one and did not get it is invalid, not a failed scene.
    if backend == "fake" and backend_state(receipt) != "fake":
        raise BackendNotApplied(
            "the launch asked for the in-memory backend; the receipt does not say backend=fake"
        )

    # The adapter answer is the platform's first observation, written a moment after install.
    deadline = time.monotonic() + ADAPTER_WAIT
    while "adapter=" not in receipt and time.monotonic() < deadline:
        time.sleep(POLL)
        receipt = _run_as(serial, "cat", BOOTSTRAP_RECEIPT, check=False)

    if plan is not None:
        deadline = time.monotonic() + wait
        while time.monotonic() < deadline:
            receipt = _run_as(serial, "cat", BOOTSTRAP_RECEIPT, check=False)
            if scene_result(receipt) is not None:
                break
            time.sleep(POLL)

    adapter = adapter_state(receipt) or "not-observed"
    scene = scene_result(receipt)
    notification = None
    if coordination is not None:
        if timer is not None:
            timer.cancel()
        notification = _finish_coordination(coordination)
    summary = (
        f"android_bootstrap={verdict(receipt)} adapter={adapter} "
        f"scene={scene[0] if scene else 'not-requested'}"
    )
    if backend == "fake":
        summary += " backend=fake"
    if notification is not None:
        summary += f" notification={notification}"
    if background_after is not None:
        summary += f" background=away:{background_for:.0f}s"
    print(f"{summary} device={serial}")
    if scene is not None:
        detail = _run_as(serial, "cat", SCENE_RECEIPT, check=False)
        try:
            document = json.loads(detail)
            steps = document["steps"]
        except (json.JSONDecodeError, KeyError):
            return 1
        start = document.get("started_at_ms")
        duration = document.get("duration_ms")
        if isinstance(start, int) and isinstance(duration, int):
            print(f"android_scene_window={start}-{start + duration}")
        for step in steps:
            observed = step.get("observed") or step.get("detail")
            print(f"  {step['op']} ok={step['ok']} {str(observed)[:180]}")
    return (
        0
        if verdict(receipt) == "installed" and (scene is None or scene[0] == "passed")
        else 1
    )


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--serial", default=None, help="adb serial (default: the only device)"
    )
    parser.add_argument(
        "--plan",
        type=Path,
        default=None,
        help="scene plan to drive after the bootstrap (e.g. tests/scenes/radio-gatt.json)",
    )
    parser.add_argument(
        "--backend",
        choices=("real", "fake"),
        default="real",
        help="`fake` installs the in-memory backend (no radio, no permission prompt); "
        "default `real` uses the phone's controller",
    )
    parser.add_argument(
        "--wait",
        type=float,
        default=SCENE_WAIT,
        help="seconds to wait for the scene verdict after the bootstrap",
    )
    parser.add_argument(
        "--coordination",
        type=Path,
        default=None,
        help="fixture coordination directory; enables the subscription after --enable-after",
    )
    parser.add_argument(
        "--enable-after",
        type=float,
        default=ENABLE_AFTER,
        help="seconds after launch before the subscription marker is written (default: 30)",
    )
    parser.add_argument(
        "--background-after",
        type=float,
        default=None,
        help="send the app home this many seconds after launch (enables the background lane)",
    )
    parser.add_argument(
        "--background-for",
        type=float,
        default=10.0,
        help="seconds to keep the app in the background before resuming it",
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
            args.coordination,
            args.enable_after,
            args.background_after,
            args.background_for,
            args.backend,
        )
    except (ReceiptMissing, subprocess.CalledProcessError) as error:
        print(f"android_bootstrap=missing detail={error}", file=sys.stderr)
        return 1
    except BackendNotApplied as error:
        print(f"android_backend=not-applied detail={error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
