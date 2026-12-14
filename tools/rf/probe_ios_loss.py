"""Opt-in RN iOS Settings cycles against a single persistent DK A."""

from __future__ import annotations

import argparse
import sys
import time
import uuid
from collections.abc import Sequence
from contextlib import ExitStack
from copy import deepcopy
from dataclasses import asdict
from pathlib import Path
from typing import cast

from tests.peripherals.nrftest_fixture import fixture_session, resource_lease
from tests.peripherals.nrftest_fixture import profile as nrf_profile

from tests.peripherals.nrf52840 import desktop_session
from tools.io import evidence_io
from tools.io.capture import publish_new_json
from tools.platform.ios import app_ipc, sdk, settings_probe
from tools.platform.ios.app_artifact import fingerprint
from tools.rf import ios_runner, probe, probe_fixture, targets
from tools.rf.fixture import preflight_fixture
from tools.rf.ios_runner import IosSceneSession
from tools.rf.plans import build_harness_plan
from tools.rf.probe import Document
from tools.rf.receipt import require_receipt
from tools.scenes import receipts

_OPEN_SECONDS = 30
_RECOVER_SECONDS = 45
_CLOSE_SECONDS = 10
# Inventory, foreground activation and a fresh native challenge precede ACK.
_REACTIVATE_SECONDS = 60
_ACK_SECONDS = 40  # Three 12s CoreDevice copies plus retry delays.
# The phone starts its timer before we see the request. Charge staging, open
# and the initial ownership checks from IPC entry, even on a delayed poll.
_HANDOFF_SECONDS = (
    _OPEN_SECONDS
    + 30
    + settings_probe.SETTINGS_SECONDS
    + _REACTIVATE_SECONDS
    + _ACK_SECONDS
)
_IPC_SECONDS = _OPEN_SECONDS + _HANDOFF_SECONDS + _RECOVER_SECONDS + _CLOSE_SECONDS + 15
_MIN_SESSION_SECONDS = _IPC_SECONDS + 20 + ios_runner.MAX_CLEANUP_SECONDS


def _arguments(argv: Sequence[str] | None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="python -m tools.rf.probe_ios_loss", allow_abbrev=False
    )
    parser.add_argument("--surface", choices=("rn",), required=True)
    parser.add_argument("--platform", choices=("ios",), required=True)
    parser.add_argument("--probe", choices=("radio", "permission"), required=True)
    parser.add_argument("--device", required=True)
    parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--app-tree-sha256", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--timeout", type=float, default=_MIN_SESSION_SECONDS + 100)
    parser.add_argument("--dk-a-identity", required=True)
    parser.add_argument("--xctestrun", type=Path, required=True)
    parser.add_argument("--authorize-install", action="store_true", required=True)
    parser.add_argument("--authorize-fixture-start", action="store_true", required=True)
    parser.add_argument(
        "--authorize-settings-cycle", action="store_true", required=True
    )
    args = parser.parse_args(argv)
    if not _MIN_SESSION_SECONDS < args.timeout <= 2400:
        parser.error(
            f"timeout must exceed {_MIN_SESSION_SECONDS}s and be at most 2400s"
        )
    args.output = args.output.absolute()
    args.xctestrun = args.xctestrun.absolute()
    if not args.xctestrun.is_file():
        parser.error("--xctestrun requires an existing test run file")
    return args


def build_plan(run_id: str, profile: nrf_profile.ProfilePlan | None = None) -> Document:
    if not isinstance(run_id, str) or not run_id.strip():
        raise ValueError("system probe requires a run_id")
    if profile is None:
        profile = nrf_profile.multifunction_profile("a")
    return build_harness_plan(
        "ios-system-loss",
        run_id=run_id,
        sequenced_handoffs=True,
        steps=[
            {
                "op": "systemProbe",
                "phase": "open",
                "target": targets.probe_target(profile),
                "timeout_ms": _OPEN_SECONDS * 1000,
            },
            {
                "op": "handoff",
                "action": "hold-verify",
                "timeout_ms": _HANDOFF_SECONDS * 1000,
            },
            {
                "op": "systemProbe",
                "phase": "recover",
                "timeout_ms": _RECOVER_SECONDS * 1000,
            },
            {
                "op": "systemProbe",
                "phase": "close",
                "timeout_ms": _CLOSE_SECONDS * 1000,
            },
        ],
    )


def verify_receipt(
    plan: Document, receipt: Document, profile: nrf_profile.ProfilePlan | None = None
) -> None:
    run_id = plan.get("run_id")
    if not isinstance(run_id, str) or not run_id.strip():
        raise RuntimeError("invalid system probe run_id")
    expected_plan = build_plan(run_id, profile)
    if plan.get("sequenced_handoffs") is not True or plan != expected_plan:
        raise RuntimeError("invalid iOS system probe plan")
    steps = expected_plan["steps"]
    expected_hex = steps[0]["target"]["expectedHex"]
    require_receipt(
        receipt, driver=receipts.REACT_NATIVE.driver_for("ios"), steps=len(steps)
    )
    if (
        type(receipt.get("schema_version")) is not int
        or receipt["schema_version"] != receipts.SCHEMA_VERSION
        or receipt.get("run_id") != plan["run_id"]
        or receipt.get("scene") != plan["scene"]
        or receipt.get("verdict") != "passed"
        or receipt.get("failure") is not None
    ):
        raise RuntimeError("failed or mismatched iOS system probe receipt")
    observations = []
    for index, (step, record) in enumerate(zip(steps, receipt["steps"], strict=True)):
        if (
            not isinstance(record, dict)
            or type(record.get("index")) is not int
            or record["index"] != index
            or record.get("op") != step["op"]
            or record.get("step") != step
            or record.get("ok") is not True
            or record.get("failure") is not None
            or not isinstance(record.get("observed"), dict)
        ):
            raise RuntimeError(f"invalid system probe step {index}")
        observed = record["observed"]
        if observed.get("phase") != step.get("phase"):
            raise RuntimeError(f"wrong system probe phase at step {index}")
        observations.append(observed)
    opened, hold, recovered, closed = observations
    # The host attests samePeripheral even when adoption changes the scan key.
    for read in (opened, recovered):
        if not (
            isinstance(read.get("link"), str)
            and read["link"].strip()
            and read.get("hex") == expected_hex
        ):
            raise RuntimeError("missing system probe peer or read-only value")
    if (
        hold.get("handoff") != "hold-verify"
        or recovered.get("terminal") != "unrequested"
        or recovered.get("differentConnection") is not True
        or closed.get("zero") is not True
    ):
        raise RuntimeError(
            "missing handoff, link retirement, fresh connection or resource-zero proof"
        )
    adapter = recovered.get("adapter")
    if (
        not isinstance(adapter, list)
        or not adapter
        or not all(isinstance(event, dict) for event in adapter)
    ):
        raise RuntimeError("missing adapter history")
    if (
        not any(
            event.get("state") in ("poweredOff", "unavailable")
            for event in adapter[:-1]
        )
        or adapter[-1].get("state") != "poweredOn"
        or adapter[-1].get("scanAuthorization") != "authorized"
        or adapter[-1].get("connectionAuthorization") != "authorized"
    ):
        raise RuntimeError("missing ordered adapter loss and authorized recovery")


def _prepare_a(
    stack: ExitStack, args: argparse.Namespace
) -> tuple[fixture_session.FixtureSession, resource_lease.DeviceLease]:
    # prepare_peers selects one-shot advertising for a single slot. Recovery
    # needs the same verified fixture to advertise again after the first link ends.
    identity = args.dk_a_identity
    kind, serial = identity.split(":", 1)
    if resource_lease.canonical_identity(kind, serial) != identity:
        raise ValueError("canonical DK A identity required")
    inputs = desktop_session.resolve_inputs(desktop_session.LOCAL_CONFIG_PATH, "a")
    if resource_lease.identity_for_port(inputs.port) != identity:
        raise RuntimeError("DK A port differs from authorization")
    preflight_fixture(
        fixture_contract=inputs.contract,
        fixture_profile=inputs.profile,
        service_uuid=inputs.service_uuid,
    )
    lease = stack.enter_context(
        resource_lease.port_lease(inputs.port, purpose="managed iOS system loss dk_a")
    )
    lease.require(kind, serial)
    target = fixture_session.prepare_session(
        inputs.contract,
        inputs.profile,
        args.output / "a",
        port=inputs.port,
        service_uuid=inputs.service_uuid,
        advertising_policy="persistent",
    )
    if target.resource_identity != identity or lease.identity != identity:
        raise RuntimeError("DK A USB identity drift")
    return target, lease


def _present(session: IosSceneSession, name: str, deadline: float) -> bool:
    """Read-only inventory while the native challenge responder may be suspended."""
    candidate = session.candidate
    identity = candidate.identity
    if (
        identity is None
        or identity.run_id != session.session_id
        or identity.bundle_id != session.app_id
    ):
        raise RuntimeError("missing or foreign pinned iOS identity")

    def guard() -> None:
        session.phone.require_owner()
        ios_runner._remaining(deadline)

    # Like candidate.finalize, check the frozen receipts under the caller's
    # budget. The scan deadline may have expired by the time cleanup runs.
    guard()
    candidate._check_receipts(guard)
    path = session.attempt / f"{name}.json"
    if path.exists() or path.is_symlink():
        raise RuntimeError("refusing existing process inventory")
    command = sdk.devicectl_processes(identity.device, path)
    sdk.run_logged(
        command,
        cwd=ios_runner.PROJECT_ROOT,
        log=path.with_suffix(".log"),
        timeout=min(10, ios_runner._remaining(deadline)),
    )
    guard()
    candidate._check_receipts(guard)
    inventory, _ = sdk._identity_official(
        path, "devicectl.device.info.processes", identity.device, command[1:]
    )
    rows = inventory.get("runningProcesses")
    if (
        inventory.get("deviceIdentifier") != identity.device_identifier
        or not isinstance(rows, list)
        or not rows
    ):
        raise RuntimeError("foreign or empty iOS process inventory")
    expected = Path(sdk._identity_executable_path(identity.executable, file_url=True))
    seen = set()
    present = False
    for row in rows:
        pid = row.get("processIdentifier") if isinstance(row, dict) else None
        if type(pid) is not int or pid <= 0 or pid in seen:
            raise RuntimeError("ambiguous iOS process inventory")
        seen.add(pid)
        executable = Path(
            sdk._identity_executable_path(row.get("executable"), file_url=True)
        )
        if (
            pid == identity.pid
            and executable == expected
            and row.get("bundleIdentifier", session.app_id) == session.app_id
        ):
            present = True
        elif (
            pid == identity.pid
            or row.get("bundleIdentifier") == session.app_id
            or executable.name == expected.name
            or expected.parent in executable.parents
        ):
            raise RuntimeError("pinned iOS App replaced or ambiguous")
    return present


def _finish(
    session: IosSceneSession, result: Document, primary: BaseException | None
) -> None:
    deadline = time.monotonic() + ios_runner.MAX_CLEANUP_SECONDS

    def finalize() -> None:
        if result.get("settings_started") and not _present(
            session, "cleanup-processes", deadline
        ):
            identity = session.candidate.identity
            if identity is None:
                raise RuntimeError("missing pinned App during cleanup")

            def cleanup_guard() -> None:
                session.phone.require_owner()
                ios_runner._remaining(deadline)

            if (
                fingerprint(session.frozen, require_current=cleanup_guard)
                != session.app_tree_sha256
            ):
                raise RuntimeError("frozen iOS candidate changed during absence proof")
            session.candidate._check_receipts(cleanup_guard)
            cleanup_guard()
            publish_new_json(
                session.attempt / "absence.json",
                {
                    "scope": "ios-system-loss-absence",
                    "run_id": result["run_id"],
                    "session_id": session.session_id,
                    "identity": asdict(identity),
                    "inventory": "cleanup-processes.json",
                    "absent": True,
                },
            )
            session.candidate.retire()
            result["classification"] = f"{result['probe']}_process_death"
            result["process_absence_confirmed"] = True
            return
        if result.get("absent_before_activation"):
            raise RuntimeError("App reappeared after process death")
        session.candidate.finalize(primary, deadline=deadline, release_retained=True)

    errors = session.phone.finish_observation(primary, finalize_owned=finalize)
    result["cleanup_errors"].extend(errors)
    if session.phone.document.get("status") != "released":
        result["cleanup_errors"].append("phone lease was not released")


def _unexpected(*_args: object) -> None:
    raise RuntimeError("unexpected iOS lifecycle handoff")


def _execute(args: argparse.Namespace, result: Document) -> None:
    run_id = result["run_id"]
    with ExitStack() as stack:
        target, lease = _prepare_a(stack, args)
        profile = fixture_session.load_session_profile(
            target.contract, target.profile_path
        )
        plan = build_plan(run_id, profile)
        publish_new_json(args.output / "plan.json", plan)
        result["fixtures"] = {"a": target.session_id}
        session = cast(IosSceneSession, probe._open(args, probe.HOSTS["rn"]))
        try:
            result["session_id"] = session.session_id
            session.phone.require_owner()
            session.candidate.require_scan_handoff(
                phone=session.phone,
                run_id=run_id,
                app_id=session.app_id,
                deadline=session.deadline,
            )
            checkpoint = session.candidate.bind_native(
                require_owner=session.phone.require_owner, deadline=session.deadline
            )

            work_deadline = session.deadline - ios_runner.MAX_CLEANUP_SECONDS

            def guard() -> None:
                session.phone.require_owner()
                session.candidate.require_scan_authority()
                ios_runner._remaining(work_deadline)

            guard()
            checkpoint(deadline=work_deadline)
            peer = probe_fixture.start_peer(target, lease, work_deadline, guard)

            def close_peer() -> None:
                try:
                    peer.close(args.output / "a-close.json")
                except Exception as error:  # noqa: BLE001 -- preserve the primary probe failure
                    result["cleanup_errors"].append(f"dk_a: {error!r}")

            stack.callback(close_peer)
            peer.check()
            if peer.fixture.peer_present(
                deadline=min(work_deadline, time.monotonic() + 4)
            ):
                raise RuntimeError("DK A already connected before probe")

            guard()
            ipc_start = time.monotonic()
            if session.deadline - ipc_start < _MIN_SESSION_SECONDS:
                raise TimeoutError("insufficient time for iOS system probe and cleanup")
            ack_deadline = ipc_start + _HANDOFF_SECONDS - _ACK_SECONDS
            latest_settings_end = ack_deadline - _REACTIVATE_SECONDS

            def handoff(action: str) -> None:
                if action != "hold-verify" or result.get("settings_started"):
                    raise RuntimeError(f"unexpected system probe handoff {action}")
                guard()
                ios_runner._remaining(latest_settings_end)
                checkpoint(deadline=latest_settings_end)
                peer.check()
                if not peer.fixture.peer_present(
                    deadline=min(latest_settings_end, time.monotonic() + 4)
                ):
                    raise RuntimeError("DK A is not connected")
                publish_new_json(
                    args.output / "hold-verify.json",
                    {
                        "run_id": run_id,
                        "session_id": session.session_id,
                        "fixture": target.session_id,
                        "action": action,
                        "connected": True,
                        "monotonic": time.monotonic(),
                    },
                )
                guard()
                settings_deadline = min(
                    latest_settings_end,
                    time.monotonic() + settings_probe.SETTINGS_SECONDS,
                )
                ios_runner._remaining(settings_deadline)
                result["settings_started"] = True
                settings_probe.run_settings(
                    device=args.device,
                    run_id=run_id,
                    action=f"cycle-{args.probe}",
                    xctestrun=args.xctestrun,
                    output=args.output,
                    require_owner=guard,
                    deadline=settings_deadline,
                )
                guard()
                ios_runner._remaining(settings_deadline)
                result["settings_completed"] = True
                peer.check()
                if not _present(session, "before-activation", ack_deadline):
                    result["absent_before_activation"] = True
                    raise RuntimeError("original iOS process absent after Settings")
                guard()
                app_ipc.activate_app(
                    args.device,
                    session.app_id,
                    timeout=min(30, ios_runner._remaining(ack_deadline)),
                )
                # Returning from this callback authorizes the IPC bridge to ACK.
                checkpoint(deadline=ack_deadline)
                peer.check()
                guard()
                ios_runner._remaining(ack_deadline)
                result["handoff_completed"] = True

            receipt = app_ipc.run_harness_plan(
                device=args.device,
                bundle_id=session.app_id,
                plan=deepcopy(plan),
                timeout=_IPC_SECONDS,
                launch=False,
                on_handoff=handoff,
                on_background=_unexpected,
                on_activate=_unexpected,
            )
            publish_new_json(args.output / "receipt.json", receipt)
            if not result.get("handoff_completed"):
                raise RuntimeError("missing Settings handoff")
            guard()
            ios_runner._remaining(ipc_start + _IPC_SECONDS)
            checkpoint(deadline=work_deadline)
            peer.check()
            verify_receipt(plan, receipt, profile)
            guard()
        finally:
            _finish(session, result, sys.exception())


def main(argv: Sequence[str] | None = None) -> int:
    args = _arguments(argv)
    evidence_io.no_links(args.output)
    args.output.mkdir(mode=0o700, parents=True, exist_ok=False)
    result: Document = {
        "schema_version": 1,
        "scope": "mobile-rf-probe",
        "host_gate_status": "pending",
        "run_id": str(uuid.uuid4()),
        "surface": args.surface,
        "platform": args.platform,
        "probe": args.probe,
        "status": "failed",
        "cleanup_errors": [],
    }
    try:
        _execute(args, result)
        if not result["cleanup_errors"] and not result.get("process_absence_confirmed"):
            result["status"] = "passed"
    except BaseException as error:
        result["error"] = ios_runner._error(error)
        if not isinstance(error, Exception):
            raise
    finally:
        publish_new_json(args.output / "result.json", result)
        # Settings owns additional run-scoped artifacts at the same root.
        directories = {p.name for p in args.output.iterdir() if p.is_dir()}
        files, folders, _ = evidence_io.snapshot(
            args.output,
            time.monotonic() + 90,
            allowed_directories=directories,
            allowed_root_files={p.name for p in args.output.iterdir() if p.is_file()},
            opaque_directories=frozenset({"session"}),
        )
        publish_new_json(
            args.output / "manifest.json", {"files": files, "directories": folders}
        )
    print("probe=" + result["status"], "output=" + str(args.output))
    if result["status"] != "passed":
        print(
            result.get("classification", ""),
            result.get("error", ""),
            *result["cleanup_errors"],
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
