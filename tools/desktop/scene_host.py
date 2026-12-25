"""Shared macOS desktop scene host execution for thin UI/WebSocket smoke scenes.

Owns only BLEngine's Central-side window/daemon invocation (`run_host`);
full macOS CoreBluetooth BLE protocol/fault/recovery/dual-peer RF runs directly in Rust via
`tests/rf-rust` (`just rf::rust-apple`).
"""

from __future__ import annotations

import json
import os
import subprocess
from builtins import BaseExceptionGroup
from pathlib import Path

from tools.io import host_command
from tools.local_config import PROJECT_ROOT
from tools.scenes import dashboard, receipts


def run_host(
    root: Path, binary: Path, plan: dashboard.Document, *, browser: bool
) -> dashboard.Document:
    plan_path = root / "plan.json"
    output = root / "receipt.json"
    directory = str(root / "coordination" / "dk_a")
    env = {**os.environ, "BLENG_DESKTOP_BACKEND": "apple"}
    if browser:
        cwd = PROJECT_ROOT / "tests/consumers/desktop"
        command = ["pnpm", "run", "test", "-g", f"scene {plan['scene']}$"]
        env.update(
            BLENG_DESKTOP_BIN=str(binary),
            BLENG_DESKTOP_SCENES="radio",
            BLENG_RADIO_COORDINATION=directory,
            BLENG_DESKTOP_SCENE_RECEIPT=str(output),
            BLENG_DESKTOP_SCENE_RUN_ID=plan["run_id"],
        )
    else:
        cwd = PROJECT_ROOT
        command = [str(binary), "--scene", str(plan_path), "--scene-out", str(output)]
        env["BLENG_SCENE_COORDINATION"] = directory
    process = host_command.start(command, cwd=cwd, env=env)
    try:
        log, _ = process.communicate(timeout=150)
    except BaseException as primary:
        try:
            host_command.stop(process)
        except BaseException as cleanup:  # noqa: BLE001 - preserve interrupted host cleanup
            raise BaseExceptionGroup(
                "scene and host cleanup failed", [primary, cleanup]
            ) from None
        if isinstance(primary, subprocess.TimeoutExpired):
            (root / "host.log").write_bytes(primary.output or b"")
        raise
    (root / "host.log").write_bytes(log)
    if process.returncode:
        raise RuntimeError(
            f"scene host exited {process.returncode}, see {root / 'host.log'}"
        )
    result = json.loads(output.read_bytes())
    if browser:
        receipt = result.get("receipt")
        if (
            result.get("plan") != plan
            or not isinstance(receipt, dict)
            or receipt.get("scene") != plan["scene"]
            or receipt.get("run_id") != plan["run_id"]
        ):
            raise RuntimeError("browser ran a different scene")
        if (
            receipt.get("verdict") != "passed"
            or receipt.get("failure") is not None
            or type(receipt.get("steps_executed")) is not int
            or receipt.get("steps_executed") != len(plan["steps"])
        ):
            raise RuntimeError(
                f"browser receipt did not prove complete pass: "
                f"verdict={receipt.get('verdict')!r} "
                f"steps_executed={receipt.get('steps_executed')!r}"
            )
    else:
        dashboard.require_completion(
            plan, result, receipts.TAURI.driver_name, mode="dashboard"
        )
    return result
