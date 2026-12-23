"""Run one declarative scene inside a *bundled* Tauri window and judge its receipt.

Why a launch through LaunchServices: macOS keys a Bluetooth grant to the **responsible client
identity**, not to a process. A binary spawned from a terminal inherits the terminal's grant, a
launchd job has its own, and a `.app` has another (`docs/testing/desktop.md`). So the only way to
prove that a *bundle* can use the radio — without a person looking at a window and reading the
adapter row — is to let LaunchServices start the bundle and have the workbench's own scene
executor report what the pinned surface showed:

```sh
open -g -W -n "$APP" --args --scene <plan.json> --scene-out <receipt.json>
```

`open` returns 0 once the app *launched*, not when the scene passed, so the receipt is the
verdict: a missing receipt means the scene never finished (a pending Bluetooth consent dialog is
the usual cause), and any step with `ok: false` is a failure.

This runs the app with the real `apple` backend by default because the bundle is built with
`--features apple-backend` (`just tauri workbench-bundle`); no environment variable is needed,
and none can be passed this way.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

from tools.scenes.receipts import is_zero_shutdown_resources

DEFAULT_TIMEOUT_SECONDS = 150.0


class BundleSceneError(RuntimeError):
    """The bundled app did not produce a passing receipt."""


def validate(
    receipt: object,
    *,
    expected_scene: str | None = None,
    expected_steps: int | None = None,
) -> list[str]:
    """Every step must pass, verdict must be passed, failure absent, and resources zero."""
    if not isinstance(receipt, dict):
        return ["the receipt is not a JSON object"]
    failures: list[str] = []
    if expected_scene is not None and receipt.get("scene") != expected_scene:
        failures.append(
            f"the receipt scene {receipt.get('scene')!r} does not match {expected_scene!r}"
        )
    if receipt.get("verdict") != "passed":
        failures.append(
            f"the receipt verdict is {receipt.get('verdict')!r}, not 'passed'"
        )
    if receipt.get("failure") is not None:
        failures.append(f"the receipt carries a failure: {receipt.get('failure')}")
    if not is_zero_shutdown_resources(receipt.get("resources")):
        failures.append("the receipt has missing or nonzero shutdown resources")
    steps = receipt.get("steps")
    if not isinstance(steps, list) or not steps:
        failures.append("the receipt carries no steps")
        return failures
    if expected_steps is not None and len(steps) != expected_steps:
        failures.append(
            f"the receipt recorded {len(steps)} step(s), expected {expected_steps}"
        )
    for position, step in enumerate(steps):
        if not isinstance(step, dict):
            failures.append(f"step {position} is not an object")
        elif step.get("ok") is not True:
            failures.append(
                f"step {step.get('index', position)} ({step.get('op', '?')}) did not pass"
            )
    return failures


def run(
    app: Path,
    scene: Path,
    receipt: Path,
    timeout: float = DEFAULT_TIMEOUT_SECONDS,
    runner=subprocess.run,
) -> dict:
    """Launch `app` through LaunchServices, run `scene`, and return the validated receipt."""
    app = Path(app).resolve()
    scene = Path(scene).resolve()
    receipt = Path(receipt).resolve()
    if not app.is_dir():
        raise BundleSceneError(f"the app bundle does not exist: {app}")
    if not scene.is_file():
        raise BundleSceneError(f"the scene plan does not exist: {scene}")
    try:
        plan = json.loads(scene.read_text(encoding="utf-8"))
    except ValueError as error:
        raise BundleSceneError(f"the scene plan is not valid JSON: {error}") from error
    if (
        not isinstance(plan, dict)
        or not isinstance(plan.get("steps"), list)
        or not plan["steps"]
    ):
        raise BundleSceneError(f"the scene plan has no steps: {scene}")
    expected_scene = plan.get("scene") if isinstance(plan.get("scene"), str) else None
    expected_steps = len(plan["steps"])
    receipt.parent.mkdir(parents=True, exist_ok=True)
    receipt.unlink(missing_ok=True)

    command = [
        "open",
        "-g",  # do not steal focus: a scene needs the window, not the foreground
        "-W",  # wait for the app to exit, so the receipt is complete when we read it
        "-n",  # a new instance, never a recycled running app with different arguments
        str(app),
        "--args",
        "--scene",
        str(scene),
        "--scene-out",
        str(receipt),
    ]
    try:
        runner(command, check=True, timeout=timeout)
    except subprocess.TimeoutExpired as error:
        raise BundleSceneError(
            f"the bundled app did not exit within {timeout:g}s "
            "(a Bluetooth consent dialog waiting for a person is the usual cause)"
        ) from error
    except subprocess.CalledProcessError as error:
        raise BundleSceneError(
            f"`open` failed with exit code {error.returncode}"
        ) from error

    if not receipt.is_file():
        raise BundleSceneError(
            f"the bundled app exited without writing a receipt: {receipt}"
        )
    try:
        document = json.loads(receipt.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise BundleSceneError(
            f"the bundled app wrote an unreadable or invalid receipt {receipt}: {error}"
        ) from error
    failures = validate(
        document, expected_scene=expected_scene, expected_steps=expected_steps
    )
    if failures:
        raise BundleSceneError("; ".join(failures))
    return document


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--app", required=True, type=Path, help="the .app bundle to launch"
    )
    parser.add_argument("--scene", required=True, type=Path, help="the scene plan JSON")
    parser.add_argument(
        "--scene-out", required=True, type=Path, help="where the app writes its receipt"
    )
    parser.add_argument("--timeout", type=float, default=DEFAULT_TIMEOUT_SECONDS)
    arguments = parser.parse_args(argv)
    try:
        document = run(
            arguments.app,
            arguments.scene,
            arguments.scene_out,
            timeout=arguments.timeout,
        )
    except BundleSceneError as error:
        print(f"bundle_scene=failed reason={error}", file=sys.stderr)
        return 1
    print(
        f"bundle_scene={document.get('scene')} steps={len(document.get('steps', []))} "
        f"result=passed receipt={arguments.scene_out}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
