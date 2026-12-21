"""Native Rust-fixture desktop peer-loss coordination.

DK-A owns one pinned Rust ``nrfix gatt`` stream and requests a standard GAP disconnect for
its exact observed link. The CLI waits for the fixture's persistent advertising restart before
acknowledging the drop. DK-B remains a second independent Rust owner, so the Central must prove
that B survived while A produced an unrequested link end.
"""

from __future__ import annotations

import argparse
import threading
import time
import uuid
from builtins import BaseExceptionGroup
from pathlib import Path
from typing import Any

from tests.peripherals.nrf52840 import desktop_session
from tools.desktop import faults, peer_loss
from tools.desktop.native_fixture import (
    GattOwnerSpec,
    NativeFixtureError,
    NativeGattOwner,
)
from tools.io.document import write_document
from tools.local_config import LOCAL_CONFIG_PATH, PROJECT_ROOT
from tools.scenes import handoffs, plan_schema


def _wait_marker(path: Path, deadline: float, label: str) -> None:
    while not path.is_file():
        if time.monotonic() >= deadline:
            raise NativeFixtureError(f"native peer-loss marker deadline: {label}")
        time.sleep(0.05)


def _binding(event: dict[str, Any]) -> str:
    value = event.get("binding_sha256")
    if not isinstance(value, str):
        connection = event.get("connection")
        value = (
            connection.get("binding_sha256") if isinstance(connection, dict) else None
        )
    if not isinstance(value, str) or len(value) != 64:
        raise NativeFixtureError("native peer-loss connected event has no binding")
    return value


def _require_close(close: object, label: str) -> dict[str, Any]:
    if not isinstance(close, dict):
        raise NativeFixtureError(f"native peer-loss {label} has no closing inspection")
    if close.get("idle") is not True or close.get("observation_enabled") is not False:
        raise NativeFixtureError(f"native peer-loss {label} did not close idle")
    return close


def run_case(
    root: Path,
    binary: Path,
    *,
    cli: Path,
    cli_pin: str,
    manifest_a: Path,
    manifest_a_pin: str,
    manifest_b: Path,
    manifest_b_pin: str,
    profile_a: Path,
    profile_b: Path,
    snapshot_a: str,
    snapshot_b: str,
    config: Path,
    soak_seconds: int,
) -> None:
    root.mkdir(parents=True, exist_ok=False)
    coordination = root / "coordination" / "dk_a"
    coordination.mkdir(parents=True, exist_ok=True)
    session_a = desktop_session.mint(
        desktop_session.resolve_inputs(config, "a"),
        root=root / "dk_a",
        advertising_policy="persistent",
    )
    session_b = desktop_session.mint(
        desktop_session.resolve_inputs(config, "b"),
        root=root / "dk_b",
        advertising_policy="persistent",
    )
    profiles = (session_a.profile_plan, session_b.profile_plan)
    run_id = str(uuid.uuid4())
    plan = peer_loss.build_plan(run_id, soak_seconds, profiles)
    problems = plan_schema.validate_plan(plan, lane=plan_schema.TAURI)
    if problems:
        raise ValueError(f"invalid native peer-loss scene {problems}")
    write_document(root / "plan.json", plan)

    inputs_a = desktop_session.resolve_inputs(config, "a")
    inputs_b = desktop_session.resolve_inputs(config, "b")
    common = {
        "cli": cli,
        "cli_sha256": cli_pin,
        "seconds": 60,
    }
    owner_a = NativeGattOwner(
        GattOwnerSpec(
            **common,
            manifest=manifest_a,
            manifest_sha256=manifest_a_pin,
            profile=profile_a,
            port=session_a.port,
            probe_serial=inputs_a.probe_serial,
            opening_snapshot=snapshot_a,
            command="gatt",
        )
    )
    owner_b = NativeGattOwner(
        GattOwnerSpec(
            **common,
            manifest=manifest_b,
            manifest_sha256=manifest_b_pin,
            profile=profile_b,
            port=session_b.port,
            probe_serial=inputs_b.probe_serial,
            opening_snapshot=snapshot_b,
            command="gatt",
        )
    )
    state: dict[str, Any] = {}
    release = threading.Event()
    worker_done = threading.Event()

    def coordinate() -> None:
        try:
            connected_a = owner_a.wait_connected(timeout=75)
            owner_b.wait_connected(timeout=75)
            _wait_marker(
                coordination / handoffs.Marker.SUBSCRIPTION_ENABLED,
                time.monotonic() + 120,
                "subscription enable",
            )
            state["publication"] = owner_a.publish(
                "updates",
                session_a.profile_plan.notification_value,
                expect="notify",
                timeout=75,
            )
            coordination.mkdir(parents=True, exist_ok=True)
            (coordination / "value-applied").write_text("ready\n", encoding="ascii")
            _wait_marker(
                coordination / handoffs.Marker.CONNECTED,
                time.monotonic() + 120,
                "both links connected",
            )
            state["drop_event"] = owner_a.drop_peer(_binding(connected_a), timeout=75)
            (coordination / "fault-triggered").write_text("ready\n", encoding="ascii")
            (coordination / "recovery-ready").write_text("ready\n", encoding="ascii")
            if not release.wait(timeout=180):
                raise NativeFixtureError("native peer-loss host did not finish")
            state["close_a"] = owner_a.finish_or_closed(timeout=75)
            state["close_b"] = owner_b.finish_or_closed(timeout=75)
        except BaseException as error:  # noqa: BLE001 - joined by owner
            state["error"] = error
        finally:
            worker_done.set()

    try:
        owner_a.start()
        owner_b.start()
        thread = threading.Thread(
            target=coordinate, name="nrfix-desktop-peer-loss", daemon=True
        )
        thread.start()
        result = faults._run_host(root, binary, plan, browser=False)
        peer_loss.verify(
            plan,
            result,
            coordination,
            profiles,
            soak_seconds=soak_seconds,
        )
    except BaseException as primary:
        release.set()
        joined = worker_done.wait(timeout=90)
        if not joined:
            owner_a.close()
            owner_b.close()
        write_document(
            root / "native-peer-loss-debug.json",
            {
                "state": {key: str(value) for key, value in state.items()},
                "owner_a_lines": [
                    {"kind": kind, "line": line} for kind, line in owner_a.raw_lines
                ],
                "owner_b_lines": [
                    {"kind": kind, "line": line} for kind, line in owner_b.raw_lines
                ],
            },
        )
        if not joined:
            raise NativeFixtureError(
                "native peer-loss coordinator did not finish"
            ) from primary
        if "error" in state:
            raise BaseExceptionGroup(
                "peer-loss and native cleanup failed", [primary, state["error"]]
            )
        raise
    else:
        release.set()
        if not worker_done.wait(timeout=90):
            owner_a.close()
            owner_b.close()
            raise NativeFixtureError("native peer-loss coordinator did not finish")
        if "error" in state:
            write_document(
                root / "native-peer-loss-debug.json",
                {
                    "state": {key: str(value) for key, value in state.items()},
                    "owner_a_lines": [
                        {"kind": kind, "line": line} for kind, line in owner_a.raw_lines
                    ],
                    "owner_b_lines": [
                        {"kind": kind, "line": line} for kind, line in owner_b.raw_lines
                    ],
                },
            )
            raise state["error"]
    finally:
        owner_a.close()
        owner_b.close()
    close_a = _require_close(state.get("close_a"), "DK-A")
    close_b = _require_close(state.get("close_b"), "DK-B")
    write_document(
        root / "native-peer-loss.json",
        {
            "drop_event": state["drop_event"],
            "publication": state["publication"],
            "close_a": close_a,
            "close_b": close_b,
        },
    )
    print("radio-peer-loss native passed", flush=True)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--window", type=Path, required=True)
    parser.add_argument("--native-cli", type=Path, required=True)
    parser.add_argument("--native-cli-sha256", required=True)
    parser.add_argument("--manifest-a", type=Path, required=True)
    parser.add_argument("--manifest-a-sha256", required=True)
    parser.add_argument("--manifest-b", type=Path, required=True)
    parser.add_argument("--manifest-b-sha256", required=True)
    parser.add_argument("--profile-a", type=Path, required=True)
    parser.add_argument("--profile-b", type=Path, required=True)
    parser.add_argument("--snapshot-a", required=True)
    parser.add_argument("--snapshot-b", required=True)
    parser.add_argument("--soak-seconds", type=int, default=0)
    parser.add_argument("--config", type=Path, default=LOCAL_CONFIG_PATH)
    args = parser.parse_args(argv)
    for name in (
        "native_cli",
        "manifest_a",
        "manifest_b",
        "profile_a",
        "profile_b",
    ):
        path = getattr(args, name)
        if not path.is_absolute():
            setattr(args, name, (PROJECT_ROOT / path).resolve())
    if not 0 <= args.soak_seconds <= 300:
        parser.error("--soak-seconds must be between 0 and 300")
    root = PROJECT_ROOT / ".work/desktop-radio" / f"native-peer-loss-{uuid.uuid4()}"
    run_case(
        root,
        args.window.resolve(strict=True),
        cli=args.native_cli,
        cli_pin=args.native_cli_sha256,
        manifest_a=args.manifest_a,
        manifest_a_pin=args.manifest_a_sha256,
        manifest_b=args.manifest_b,
        manifest_b_pin=args.manifest_b_sha256,
        profile_a=args.profile_a,
        profile_b=args.profile_b,
        snapshot_a=args.snapshot_a,
        snapshot_b=args.snapshot_b,
        config=args.config,
        soak_seconds=args.soak_seconds,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
