"""Drive the Tauri Android app's bootstrap (and one scene) on a device.

The Tauri plugin owns the Android platform half (`integrations/tauri-plugin-bleng/android`), which
hands the platform seam the app's context; the plugin then assembles the owner (`platforms/android-rust`)
and records facts in a receipt. A host-pushed scene plan makes the app drive the real dashboard
through the plugin, the host and the Android backend. This tool is the host side of both contracts:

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

What it proves: the platform bootstrap installed the Rust Android backend into one owner, and — with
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
from dataclasses import dataclass
from pathlib import Path

from tools.scenes import handoffs

APP = "dev.blengine.workbench"
ACTIVITY = f"{APP}/.MainActivity"
PLAN_NAME = "bleng-scene.json"
BACKEND_MARKER = "bleng-scene-backend"
# The phone's own controller, through the Rust Android backend (`platforms/android-rust`). No
# marker is written for it: it is the only real backend.
REAL_BACKEND = "real"
FAKE_BACKEND = "fake"
BOOTSTRAP_RECEIPT = "files/bleng-bootstrap.txt"
SCENE_RECEIPT = "files/bleng-scene-receipt.json"
STAGED_PLAN = "/data/local/tmp/bleng-scene.json"
STAGED_BACKEND = "/data/local/tmp/bleng-scene-backend"

BOOTSTRAP_RE = re.compile(r"^bleng: bootstrap=(?P<verdict>\w+(?: .*)?)$", re.MULTILINE)
ADAPTER_RE = re.compile(r"^bleng: adapter=(?P<state>\S+)$", re.MULTILINE)
BACKEND_RE = re.compile(r"^bleng: backend=(?P<backend>[-\w]+)$", re.MULTILINE)
SCENE_RE = re.compile(
    r"^bleng: scene=(?P<verdict>[-\w]+)(?: code=(?P<code>\d+))?(?P<detail>.*)$",
    re.MULTILINE,
)

BOOTSTRAP_WAIT = 30.0
ADAPTER_WAIT = 15.0
SCENE_WAIT = 240.0
POLL = 0.5
# Where the scene executor writes a handoff request when the launch cannot name the fixture's
# directory: the phone cannot reach the host, so this tool carries the request and the ack.
HANDOFF_DIR = "files/handoff"
# How long one host action may take before the scene's own ack deadline would expire.
HANDOFF_WAIT = 25.0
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

    Only the in-memory backend writes this line, so its absence means the phone's own controller
    through the Rust backend — which is how a launch that lost its opt-in marker is caught instead
    of being reported as the backend it asked for.
    """
    match = BACKEND_RE.search(receipt)
    return match.group("backend") if match else None


@dataclass(frozen=True)
class SceneReport:
    """What the App said about the plan it was given.

    `code` is the plan's own exit code and is absent when the App never ran it; `detail` is the text
    after the verdict, which for a refusal is the reason.
    """

    verdict: str
    code: int | None
    detail: str

    @property
    def passed(self) -> bool:
        return self.verdict == "passed"


def scene_result(receipt: str) -> SceneReport | None:
    """The App's own last word about the plan, or `None` when it never gave one.

    `plan-error` is the case this shape exists for: the App refused a plan *before* running it
    (a step outside the vocabulary, a malformed document), so it writes a verdict with a reason
    and no exit code. Reading only `scene=<verdict> code=<n>` would turn that refusal into "no
    verdict", and a tool that treats "no verdict" as "nothing to do" reports a real-device run
    green without a single step having run.
    """
    matches = SCENE_RE.findall(receipt)
    if not matches:
        return None
    verdict, code, detail = matches[-1]
    return SceneReport(
        verdict=verdict,
        code=int(code) if code else None,
        detail=detail.strip(),
    )


def outcome(*, bootstrap: str, report: SceneReport | None, plan_given: bool) -> int:
    """The exit code: a pushed plan must be answered, and answered `passed`.

    Fail-closed on purpose. A plan with no verdict is an error, not an absent request: the app
    starts, records `bootstrap=installed adapter=…` and only then reads the plan, so silence
    after a push means the scene never ran.
    """
    if bootstrap != "installed":
        return 1
    if not plan_given:
        return 0
    if report is None:
        return 1
    return 0 if report.passed else 1


def push_plan(serial: str, plan: Path) -> None:
    _adb(serial, "push", str(plan), STAGED_PLAN)
    _run_as(serial, "cp", STAGED_PLAN, f"files/{PLAN_NAME}")


def set_backend(serial: str, backend: str) -> None:
    """Selects a non-default backend, and always clears a previous run's choice.

    The app cannot be given an environment variable, so a file beside the plan is the opt-in.
    Removing it on a radio run is not optional: a marker left behind would turn the next radio
    scene into another backend's run and make a real-evidence run silently meaningless.
    """
    marker = f"files/{BACKEND_MARKER}"
    _run_as(serial, "rm", "-f", marker, check=False)
    if backend == REAL_BACKEND:
        return
    with tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False) as handle:
        handle.write(f"{backend}\n")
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
        (directory / handoffs.Marker.SUBSCRIPTION_ENABLED).write_text(
            "ready\n", encoding="ascii"
        )
    except OSError as error:
        print(
            f"android_scene: cannot enable the subscription: {error}", file=sys.stderr
        )


def _finish_coordination(directory: Path) -> str:
    """Acknowledge the disable and report whether the fixture applied a value."""
    applied = (directory / "value-applied").is_file()
    try:
        (directory / handoffs.Marker.SUBSCRIPTION_DISABLED).write_text(
            "ready\n", encoding="ascii"
        )
    except OSError:
        pass
    return "applied" if applied else "unknown"


def _serve_handoffs(serial: str, host_directory: Path) -> None:
    """Carry the App's handoff requests to the fixture and acknowledge each one.

    The phone cannot write a host directory, so the scene executor writes its request into its own
    sandbox and this loop performs the host action. One action is one request file, the fixture's
    ``<action>-applied`` marker is the fact that it happened, and the ack file is what lets the plan
    continue — a plan never races the radio.
    """
    _run_as(serial, "mkdir", "-p", HANDOFF_DIR, check=False)
    handled: set[str] = set()
    while True:
        listing = _run_as(serial, "ls", HANDOFF_DIR, check=False)
        for name in listing.split():
            if name in handled or name.endswith("-applied"):
                continue
            handled.add(name)
            print(f"android_handoff={name} requested at={_now_ms()}", flush=True)
            marker = host_directory / name
            try:
                host_directory.mkdir(parents=True, exist_ok=True)
                marker.write_text("ready\n", encoding="ascii")
            except OSError as error:
                print(
                    f"android_handoff={name}: cannot write {marker}: {error}",
                    file=sys.stderr,
                )
                return
            applied = host_directory / f"{name}-applied"
            deadline = time.monotonic() + HANDOFF_WAIT
            while not applied.is_file() and time.monotonic() < deadline:
                time.sleep(POLL)
            if not applied.is_file():
                print(
                    f"android_handoff={name}: the fixture never applied it",
                    file=sys.stderr,
                )
                return
            # The redirect must be part of the one remote command: `adb shell` joins arguments, so
            # passing `sh -c` separately lets the phone's shell perform the redirect as the wrong
            # user and the ack silently never lands.
            ack_command = (
                f"run-as {APP} sh -c 'echo ready > {HANDOFF_DIR}/{name}-applied'"
            )
            _adb(serial, "shell", ack_command, check=False)
            if name not in _run_as(serial, "ls", HANDOFF_DIR, check=False):
                print(
                    f"android_handoff={name}: the acknowledgement did not land",
                    file=sys.stderr,
                )
                return
            print(f"android_handoff={name} acknowledged at={_now_ms()}", flush=True)
        time.sleep(POLL)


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
    handoff: Path | None = None,
) -> int:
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
        # A plan left by an earlier run must not turn a bootstrap check into a scene run.
        _run_as(serial, "rm", "-f", f"files/{PLAN_NAME}", check=False)
    _adb(serial, "shell", "am", "force-stop", APP, check=False)
    _adb(serial, "shell", "am", "start", "-n", ACTIVITY)

    timer = None
    if handoff is not None:
        threading.Thread(
            target=_serve_handoffs, args=(serial, handoff), daemon=True
        ).start()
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
    if backend != REAL_BACKEND and backend_state(receipt) != backend:
        raise BackendNotApplied(
            f"the launch asked for the {backend} backend; "
            f"the receipt does not say backend={backend}"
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
        f"scene={scene.verdict if scene else 'not-requested'}"
    )
    if backend != REAL_BACKEND:
        summary += f" backend={backend}"
    if notification is not None:
        summary += f" notification={notification}"
    if background_after is not None:
        summary += f" background=away:{background_for:.0f}s"
    print(f"{summary} device={serial}")
    if scene is not None and scene.detail:
        # The plan never ran, or the App refused it: the reason is the whole product of the run.
        print(f"android_scene={scene.verdict}: {scene.detail}", file=sys.stderr)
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
        help="scene plan to drive after the bootstrap (e.g. tests/scenes/radio-gatt.json)",
    )
    parser.add_argument(
        "--backend",
        choices=(REAL_BACKEND, FAKE_BACKEND),
        default=REAL_BACKEND,
        help="`fake` installs the in-memory backend (no radio, no permission prompt); the "
        "default `real` uses the phone's own controller through the Rust Android backend "
        "(`platforms/android-rust`)",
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
    parser.add_argument(
        "--handoff",
        type=Path,
        default=None,
        help="fixture coordination directory this tool serves for the scene's `handoff` steps: "
        "the phone cannot write it, so each request is carried here and acknowledged back",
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
            args.handoff,
        )
    except (ReceiptMissing, subprocess.CalledProcessError) as error:
        print(f"android_bootstrap=missing detail={error}", file=sys.stderr)
        return 1
    except BackendNotApplied as error:
        print(f"android_backend=not-applied detail={error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
