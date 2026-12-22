"""Run the Android engine reload gate with an explicit, restored Bluetooth permission scope.

The formal App starts a `connectedDevice` foreground service once a session owns the radio; on
Android 14+ that service requires the Bluetooth runtime permissions, and a missing grant crashes
the App instead of failing the test. This entry captures the package's exact permission baseline,
grants the missing pair with root, read-backs both, runs the in-process instrumentation gate, and
restores the baseline. It never changes the radio, installs no other artifact and holds no fixture.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
import uuid
from pathlib import Path

from tools.platform.android.bluetooth_permissions import AndroidBluetoothPermissionScope

PROJECT_ROOT = Path(__file__).resolve().parents[2]

APP_ID = "dev.blengine.reactnative.host"
TEST_COMPONENT = (
    "dev.blengine.reactnative.host.test/androidx.test.runner.AndroidJUnitRunner"
)
TEST_CLASS = "dev.blengine.reactnative.host.BlengEngineReloadInstrumentedTest"


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--device", required=True)
    parser.add_argument("--app-id", default=APP_ID)
    parser.add_argument("--app-apk", type=Path, required=True)
    parser.add_argument("--test-apk", type=Path, required=True)
    parser.add_argument("--log", type=Path, required=True)
    parser.add_argument(
        "--output",
        type=Path,
        default=PROJECT_ROOT / ".work" / "rn-engine-reload",
        help="evidence root; one run-id directory is created under it",
    )
    parser.add_argument("--timeout", type=int, default=300)
    parser.add_argument(
        "--authorize-bluetooth-permissions", action="store_true", required=True
    )
    parser.add_argument("--use-root", action="store_true")
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    run_id = str(uuid.uuid4())
    evidence = args.output.absolute() / run_id
    evidence.mkdir(parents=True, exist_ok=True)

    scope = AndroidBluetoothPermissionScope(
        device=args.device,
        run_id=run_id,
        evidence_path=evidence / "permission-scope.json",
        package=args.app_id,
        # This lane owns permissions only: no radio lease, fixture or app lifecycle.
        phone_guard=lambda: None,
        use_root=args.use_root,
    )

    status = 1
    primary_error: BaseException | None = None
    cleanup_errors: list[str] = []
    try:
        scope.prep()
        command = [
            sys.executable,
            "-m",
            "tools.platform.android.run_instrumentation",
            "--device",
            "physical",
            "--serial",
            args.device,
            "--app-apk",
            str(args.app_apk.absolute()),
            "--test-apk",
            str(args.test_apk.absolute()),
            "--test-component",
            TEST_COMPONENT,
            "--test-class",
            TEST_CLASS,
            "--log",
            str(args.log.absolute()),
            "--timeout",
            str(args.timeout),
        ]
        status = subprocess.run(command, cwd=PROJECT_ROOT, check=False).returncode
        if status != 0:
            primary_error = RuntimeError(
                f"Android instrumentation exited with code {status}"
            )
    except BaseException as error:
        primary_error = error
        raise
    finally:
        cleanup_errors = scope.finish(primary_error)

    if cleanup_errors:
        print(
            "engine_reload_gate=cleanup_failed " + "; ".join(cleanup_errors),
            file=sys.stderr,
        )
        status = status or 2
    print(f"engine_reload_gate={'passed' if status == 0 else 'failed'} run_id={run_id}")
    return status


if __name__ == "__main__":
    raise SystemExit(main())
