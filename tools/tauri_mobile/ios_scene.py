"""Drive the Tauri iOS workbench app with a scene plan, in-process, on a simulator.

The Tauri iOS app can run the **shared** scene executor (`src/scene.rs`, the same plan
vocabulary and the same pinned `data-testid` surface the desktop window and Android use).
There is no adb-style file push on iOS, so the host:

1. writes the plan into the app's data container as `Documents/bleng-scene.json`,
2. launches the app with `BLENG_SCENE_PLAN` (and `BLENG_SCENE_BACKEND=fake`, because a
   simulator has no Bluetooth) plus the bootstrap receipt name,
3. reads `Documents/bleng-scene-receipt.json` back once it has a verdict.

What it proves: a command crossed the webview, the plugin, the host and the backend inside the
app's own process, with no WebDriver/WDA server and no tunnel. What it does **not** prove: any
radio behaviour — the simulator has no `bluetoothd`; only a physical device can answer RF.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import time
from pathlib import Path

from tools.scenes import receipts
from tools.tauri_mobile import ios_bootstrap

DIST_PATH = Path("frontends/dashboard/dist")
PLAN_NAME = f"Documents/{receipts.TAURI.plan_name}"
RECEIPT_NAME = f"Documents/{receipts.TAURI.scene_receipt}"
BOOTSTRAP_RECEIPT = f"Documents/{receipts.TAURI.bootstrap_name}"
POLL = 0.25


class SceneMissing(RuntimeError):
    """The app launched but wrote no scene receipt."""


def launch_environment(backend: str) -> dict[str, str]:
    """The `simctl` environment: `SIMCTL_CHILD_*` reaches the app without the prefix."""
    return {
        **os.environ,
        "SIMCTL_CHILD_BLENG_SCENE_PLAN": PLAN_NAME,
        "SIMCTL_CHILD_BLENG_SCENE_BACKEND": backend,
        "SIMCTL_CHILD_BLENG_BOOTSTRAP_RECEIPT": BOOTSTRAP_RECEIPT,
    }


def summarize(receipt: dict) -> tuple[str, int, str | None]:
    """`(verdict, step count, failure detail)` from a scene receipt document."""
    verdict = receipt.get("verdict")
    steps = receipt.get("steps")
    failure = receipt.get("failure")
    if not isinstance(verdict, str) or not isinstance(steps, list):
        raise SceneMissing(f"unreadable scene receipt: {receipt!r}")
    return verdict, len(steps), failure if isinstance(failure, str) else None


def stale_reason(app: Path | None = None, dist: Path = DIST_PATH) -> str | None:
    """Why the built app cannot be trusted for this dashboard, or `None`.

    The app embeds `dist/` at build time. A dashboard rebuilt after the app was built means a
    scene would drive the previous UI — the fake-witness shape this lane exists to refuse.
    """
    app = app or ios_bootstrap.app_path()
    if not app.is_dir() or not dist.is_dir():
        return None
    index = dist / "index.html"
    if not index.is_file():
        return None
    if app.stat().st_mtime < index.stat().st_mtime:
        return (
            f"{app} is older than {index}; rebuild the app "
            "(cargo tauri ios build … --features apple-backend)"
        )
    return None


def _wait_for_receipt(path: Path, timeout: float) -> dict:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if path.is_file():
            try:
                document = json.loads(path.read_text(encoding="utf-8"))
            except ValueError:
                document = None
            if isinstance(document, dict) and "verdict" in document:
                return document
        time.sleep(POLL)
    raise SceneMissing(f"{path} was not written with a verdict")


def run_scene(
    device: str, identifier: str, plan: Path, backend: str, timeout: float
) -> dict:
    """Install (idempotently), push the plan, launch, and return the receipt document."""
    app = ios_bootstrap.app_path()
    if not app.is_dir():
        raise SystemExit(f"{app} does not exist; build it first (see APP.md)")
    stale = stale_reason(app)
    if stale is not None:
        raise SystemExit(stale)
    if not plan.is_file():
        raise SystemExit(f"{plan} does not exist")

    subprocess.run(
        ["xcrun", "simctl", "install", device, str(app)],
        check=True,
        capture_output=True,
        text=True,
    )
    container = Path(
        subprocess.run(
            ["xcrun", "simctl", "get_app_container", device, identifier, "data"],
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip()
    )
    (container / PLAN_NAME).write_text(
        plan.read_text(encoding="utf-8"), encoding="utf-8"
    )
    (container / RECEIPT_NAME).unlink(missing_ok=True)

    subprocess.run(
        ["xcrun", "simctl", "terminate", device, identifier],
        check=False,
        capture_output=True,
        text=True,
    )
    subprocess.run(
        ["xcrun", "simctl", "launch", device, identifier],
        check=True,
        capture_output=True,
        text=True,
        env=launch_environment(backend),
    )
    return _wait_for_receipt(container / RECEIPT_NAME, timeout)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plan", type=Path, required=True, help="scene plan JSON")
    parser.add_argument(
        "--backend",
        default="fake",
        choices=["fake"],
        help="the app's in-memory backend (the simulator has no radio)",
    )
    parser.add_argument(
        "--device", default=None, help="simulator UDID (default: the booted one)"
    )
    parser.add_argument(
        "--app-id", default=None, help="bundle identifier (default: tauri.conf)"
    )
    parser.add_argument(
        "--timeout", type=float, default=180.0, help="seconds to wait for a verdict"
    )
    args = parser.parse_args(argv)

    device = args.device or ios_bootstrap.booted_device()
    identifier = args.app_id or ios_bootstrap.app_identifier()
    try:
        receipt = run_scene(device, identifier, args.plan, args.backend, args.timeout)
        verdict, steps, failure = summarize(receipt)
    except (SceneMissing, subprocess.CalledProcessError) as error:
        print(f"ios_scene=missing detail={error}", file=sys.stderr)
        return 1

    scene = receipt.get("scene", args.plan.stem)
    if verdict == "passed":
        print(
            f"ios_scene=passed plan={scene} backend={args.backend} "
            f"steps={steps} device={device}"
        )
        return 0
    print(
        f"ios_scene=failed plan={scene} backend={args.backend} "
        f"steps={steps} detail={failure or 'no detail'} device={device}"
    )
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
