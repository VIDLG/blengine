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

from tools.platform.android import sdk as android_sdk
from tools.platform.android.bluetooth_permissions import AndroidBluetoothPermissionScope
from tools.platform.android.state_control import AndroidRadioController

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

    phone = AndroidRadioController(args.device, run_id, evidence / "phone.json")
    scope = AndroidBluetoothPermissionScope(
        device=args.device,
        run_id=run_id,
        evidence_path=evidence / "permission-scope.json",
        package=args.app_id,
        phone_guard=phone.require_owner,
        use_root=args.use_root,
    )
    phone.acquire()

    status = 1
    primary_error: BaseException | None = None
    cleanup_errors: list[str] = []
    try:
        # Ensure the app package exists before reading/granting its permission baseline on a
        # fresh device, while keeping the phone lease held across installation and teardown.
        phone.require_owner()
        with (evidence / "install-app.log").open("w", encoding="utf-8") as install_log:
            android_sdk.install_apk(
                args.device,
                args.app_apk.absolute(),
                log=install_log,
                test_only=False,
                use_root=args.use_root,
                grant=False,
                require_owner=phone.require_owner,
                cwd=PROJECT_ROOT,
            )
        scope.prep()
        command = [
            sys.executable,
            "-m",
            "tools.platform.android.run_instrumentation",
            "--device",
            "physical",
            "--serial",
            args.device,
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

        def _finalize_scope() -> None:
            scope_errors = scope.finish(primary_error)
            if scope_errors:
                raise RuntimeError("; ".join(scope_errors))

        cleanup_errors = list(
            phone.finish_app_observation(primary_error, finalize_owned=_finalize_scope)
        )
        if cleanup_errors:
            detail = "; ".join(cleanup_errors)
            print(
                f"engine_reload_gate=cleanup_failed {detail}",
                file=sys.stderr,
            )
            if primary_error is not None:
                primary_error.add_note(f"engine_reload cleanup failed: {detail}")

    if cleanup_errors:
        status = status or 2
    print(f"engine_reload_gate={'passed' if status == 0 else 'failed'} run_id={run_id}")
    return status


if __name__ == "__main__":
    raise SystemExit(main())
