"""Run a single signed Settings XCTest without installing or launching the target app."""

from __future__ import annotations

import math
import plistlib
import re
import subprocess
import tempfile
import time
import uuid
from collections.abc import Callable
from pathlib import Path

from tools.io.capture import publish_new_json
from tools.platform.ios import app_ipc, preflight
from tools.platform.ios.app_artifact import fingerprint

# The signed test can wait 90s for OFF and again for ON in deferred cleanup.
# Never launch a cycle with only a fraction of its restoration window left.
_XCTEST_SECONDS = 260
_INSTALL_SECONDS = 30
SETTINGS_SECONDS = 40 + _INSTALL_SECONDS + _XCTEST_SECONDS
TARGET = preflight.RN_UI_TEST_TARGET
ACTIONS = {
    "inspect-radio": "testInspectRadio",
    "cycle-radio": "testCycleRadio",
    "inspect-permission": "testInspectPermission",
    "cycle-permission": "testCyclePermission",
}


def _manifest(runner: str, app: str, action: str, run_id: str) -> bytes:
    if action not in ACTIONS or str(uuid.UUID(run_id)) != run_id:
        raise ValueError("invalid Settings probe identity")
    # UseDestinationArtifacts prevents XCTest replacing the managed Release app
    # with the Debug product from build-for-testing midway through an active link.
    return plistlib.dumps(
        {
            TARGET: {
                "BlueprintName": TARGET,
                "ProductModuleName": TARGET,
                "IsUITestBundle": True,
                "IsXCTRunnerHostedTestBundle": True,
                "UseDestinationArtifacts": True,
                "TestHostBundleIdentifier": runner,
                "UITargetAppBundleIdentifier": app,
                "TestBundleDestinationRelativePath": f"__TESTHOST__/PlugIns/{TARGET}.xctest",
                "TestingEnvironmentVariables": {},
                "EnvironmentVariables": {
                    "BLENG_RUN_ID": run_id,
                    "BLENG_SYSTEM_PROBE": action,
                },
                "OnlyTestIdentifiers": [f"{TARGET}/{ACTIONS[action]}"],
                "ParallelizationEnabled": False,
                "SystemAttachmentLifetime": "deleteOnSuccess",
            },
            "__xctestrun_metadata__": {"FormatVersion": 1},
        }
    )


def run_settings(
    device: str,
    run_id: str,
    action: str,
    xctestrun: Path,
    output: Path,
    require_owner: Callable[[], None],
    *,
    deadline: float,
) -> None:
    def remaining() -> float:
        require_owner()
        seconds = deadline - time.monotonic()
        if not math.isfinite(seconds) or seconds <= 0:
            raise TimeoutError("Settings deadline exceeded")
        return seconds

    def guard() -> None:
        remaining()

    if remaining() <= _XCTEST_SECONDS:
        raise TimeoutError("insufficient Settings budget for preflight and restoration")
    signing = preflight.development_signing(device)
    app = preflight.rn_device_bundle_id(signing)
    runner_id = app + ".xctrunner"
    manifest = _manifest(runner_id, app, action, run_id)
    guard()
    inventory = preflight._ui_test_runner_inventory(
        device, xctestrun.resolve(strict=True), signing["team"]
    )
    runner = Path(inventory["runner_artifact"]["path"])
    if (
        inventory["expected_runner_bundle_id"] != runner_id
        or runner.name != f"{TARGET}-Runner.app"
    ):
        raise RuntimeError("unexpected Settings runner identity")
    guard()
    digest = fingerprint(runner, require_current=guard)
    install_budget = remaining() - _XCTEST_SECONDS
    if install_budget <= 0:
        raise TimeoutError("insufficient Settings budget for install and restoration")
    app_ipc.install_app(device, runner, timeout=min(_INSTALL_SECONDS, install_budget))
    guard()
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "Settings.xctestrun"
        path.write_bytes(manifest)
        if remaining() < _XCTEST_SECONDS:
            raise TimeoutError("insufficient Settings budget for XCTest restoration")
        result = subprocess.run(
            [
                "xcodebuild",
                "test-without-building",
                "-xctestrun",
                str(path),
                "-destination",
                f"platform=iOS,id={device}",
                "-parallel-testing-enabled",
                "NO",
                "-collect-test-diagnostics",
                "never",
                "-resultBundlePath",
                str(Path(directory) / "settings.xcresult"),
                f"-only-testing:{TARGET}/{TARGET}/{ACTIONS[action]}",
            ],
            stdin=subprocess.DEVNULL,
            start_new_session=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            timeout=_XCTEST_SECONDS,
            check=False,
        )
    guard()
    stages = re.findall(rf"BLENG_SETTING {run_id} {action} ([a-z-]+)", result.stdout)
    expected = ["initial-on"]
    if action.startswith("cycle-"):
        expected += ["observed-off", "restored-on"]
    publish_new_json(
        output / "settings.json",
        {
            "action": action,
            "run_id": run_id,
            "runner_sha256": digest,
            "stages": stages,
            "exit": result.returncode,
        },
    )
    if result.returncode != 0 or stages != expected:
        errors = [
            line[-350:]
            for line in result.stdout.splitlines()
            if any(
                word in line
                for word in (
                    "BLENG_UI ",
                    "error:",
                    "Error Domain",
                    "failed",
                    "Failure",
                    "skipped",
                    "Testing failed",
                    "threw error",
                )
            )
        ]
        raise RuntimeError(
            f"Settings {action} exit={result.returncode}, observed={stages}, diagnostics={errors[:4]}"
        )
