"""Interactive (human-consent) OS-popup bonding RF check (`CreateBond` / `RemoveBond`).

Deliberately excluded from the 18-scene unattended RF catalog (`smoke` / `gate` / `full`):
OS pairing dialogs require a human to tap "Pair" on the phone and mutate persistent OS bond
state. This module provides the explicit pre-release manual check that exercises the full
`beginBond` → `QueryDevices("bonded")` → `beginRemoveBond` → `QueryDevices("bonded")` loop
on real physical phones (Android full round-trip; iOS programmatic `not_supported` refusal).
"""

from __future__ import annotations

import argparse
import time
import uuid
from collections.abc import Sequence
from pathlib import Path
from typing import Any

from tests.peripherals.nrftest_fixture import fixture_session
from tests.peripherals.nrftest_fixture.direct_fixture import DirectFixture
from tests.peripherals.nrftest_fixture.gap_commands import GAP_IO_CAP_NO_INPUT_NO_OUTPUT
from tests.peripherals.nrftest_fixture.resource_lease import (
    canonical_identity,
    port_lease,
)

from tools.platform.android import app_ipc as android_ipc
from tools.platform.ios import app_ipc as ios_ipc
from tools.rf import android_runner
from tools.rf.inproc_driver import Surface
from tools.rf.plans import (
    DEFAULT_OBSERVATION_TIMEOUT_MS,
    STATUS_ID,
    build_harness_plan,
)
from tools.rf.run_status import parse as parse_run_status

PROJECT_ROOT = Path(__file__).resolve().parents[2]
BOND_CONSENT_TIMEOUT_MS = 60_000


def manual_bonding_steps(
    *,
    platform: str,
    expected_local_name: str,
    service_filter: str,
    consent_timeout_seconds: float = 90.0,
) -> list[dict[str, Any]]:
    """Build the declarative harness plan for the manual OS-popup bonding check."""
    if platform not in ("android", "ios"):
        raise ValueError(f"unsupported manual-bonding platform: {platform!r}")
    steps: list[dict[str, Any]] = [
        {"op": "activate"},
        {"op": "wait", "id": "start-session", "enabled": True, "timeout": 30},
        {"op": "tap", "id": "start-session"},
        {"op": "wait", "id": STATUS_ID, "status": {"state": "started"}, "timeout": 30},
        {"op": "tap", "id": "workbench-current"},
        {"op": "wait", "id": "workbench-page", "label": "Current run", "timeout": 15},
        {
            "op": "setText",
            "id": "scan-observation-timeout",
            "text": str(BOND_CONSENT_TIMEOUT_MS),
            "timeout": 15,
        },
        {
            "op": "setText",
            "id": "scan-service-filter",
            "text": service_filter,
            "timeout": 15,
        },
        {"op": "tap", "id": "start-scan"},
        {"op": "wait", "id": STATUS_ID, "status": {"scan": "running"}, "timeout": 30},
        {
            "op": "tapUntil",
            "id": "next-scan-event",
            "until": {
                "id": "scan-latest",
                "labelContains": f'name="{expected_local_name}"',
                "exists": True,
            },
            "maxTaps": 40,
            "timeout": 60,
        },
        {"op": "tap", "id": "stop-scan"},
        {"op": "wait", "id": STATUS_ID, "status": {"scan": "stopped"}, "timeout": 30},
        {"op": "tap", "id": "connect-peripheral"},
        {"op": "wait", "id": STATUS_ID, "status": {"link": "connected"}, "timeout": 60},
        {"op": "tap", "id": "workbench-probe"},
        {"op": "wait", "id": "workbench-page", "label": "Probe", "timeout": 15},
        {"op": "wait", "id": "create-bond", "enabled": True, "timeout": 15},
        {"op": "tap", "id": "create-bond"},
    ]
    if platform == "android":
        steps.extend(
            [
                {
                    "op": "wait",
                    "id": STATUS_ID,
                    "status": {"bond": "bonded"},
                    "timeout": consent_timeout_seconds,
                },
                {"op": "read", "id": STATUS_ID, "as": "bonded"},
                {"op": "tap", "id": "devices-bonded"},
                {
                    "op": "wait",
                    "id": STATUS_ID,
                    "status": {"devices": "done", "devicesKind": "bonded"},
                    "timeout": 30,
                },
                {"op": "read", "id": STATUS_ID, "as": "inventory-bonded"},
                {"op": "wait", "id": "remove-bond", "enabled": True, "timeout": 15},
                {"op": "tap", "id": "remove-bond"},
                {
                    "op": "wait",
                    "id": STATUS_ID,
                    "status": {"bond": "removed"},
                    "timeout": 60,
                },
                {"op": "read", "id": STATUS_ID, "as": "removed"},
                {"op": "tap", "id": "devices-bonded"},
                {
                    "op": "wait",
                    "id": STATUS_ID,
                    "status": {"devices": "done", "devicesKind": "bonded"},
                    "timeout": 30,
                },
                {"op": "read", "id": STATUS_ID, "as": "inventory-cleared"},
            ]
        )
    else:
        steps.extend(
            [
                {
                    "op": "wait",
                    "id": STATUS_ID,
                    "status": {"bond": "unsupported"},
                    "timeout": 30,
                },
                {"op": "read", "id": STATUS_ID, "as": "create-unsupported"},
                {"op": "wait", "id": "remove-bond", "enabled": True, "timeout": 15},
                {"op": "tap", "id": "remove-bond"},
                {
                    "op": "wait",
                    "id": STATUS_ID,
                    "status": {"bond": "unsupported"},
                    "timeout": 30,
                },
                {"op": "read", "id": STATUS_ID, "as": "remove-unsupported"},
            ]
        )
    steps.extend(
        [
            {"op": "tap", "id": "close-session"},
            {
                "op": "wait",
                "id": STATUS_ID,
                "status": {"state": "closed"},
                "timeout": 30,
            },
            {"op": "read", "id": STATUS_ID, "as": "closed"},
        ]
    )
    return steps


def verify_manual_bonding_receipt(receipt: dict[str, Any], *, platform: str) -> None:
    """Assert every contract invariant on a completed manual-bonding receipt."""
    if receipt.get("verdict") != "passed":
        raise RuntimeError(
            f"manual-bonding receipt did not pass: verdict={receipt.get('verdict')!r} "
            f"failure={receipt.get('failure')!r}"
        )
    reads: dict[str, str] = {}
    for step in receipt.get("steps", ()):
        if isinstance(step, dict) and step.get("op") == "read":
            alias = step.get("step", {}).get("as")
            obs = step.get("observed") or {}
            text = obs.get("text")
            if isinstance(alias, str) and isinstance(text, str):
                reads[alias] = text
    if platform == "android":
        bonded = parse_run_status(reads["bonded"])
        if bonded["bond"] != "bonded" or bonded["failure"] != "none":
            raise RuntimeError(f"Android create-bond did not settle bonded: {bonded}")
        inv_bonded = parse_run_status(reads["inventory-bonded"])
        if inv_bonded["devicesPeer"] != "yes":
            raise RuntimeError(
                f"bonded inventory did not include peer after create-bond: {inv_bonded}"
            )
        removed = parse_run_status(reads["removed"])
        if removed["bond"] != "removed" or removed["failure"] != "none":
            raise RuntimeError(f"Android remove-bond did not settle removed: {removed}")
        inv_cleared = parse_run_status(reads["inventory-cleared"])
        if inv_cleared["devicesPeer"] != "no":
            raise RuntimeError(
                f"bonded inventory still listed peer after remove-bond: {inv_cleared}"
            )
    else:
        for key in ("create-unsupported", "remove-unsupported"):
            parsed = parse_run_status(reads[key])
            if (
                parsed["bond"] != "unsupported"
                or "not_supported" not in parsed["failure"]
            ):
                raise RuntimeError(
                    f"iOS {key} must refuse programmatic bonding with not_supported: {parsed}"
                )
    closed = parse_run_status(reads["closed"])
    if closed["state"] != "closed":
        raise RuntimeError(f"manual-bonding session did not close cleanly: {closed}")


def build_parser(surface: Surface, platform: str) -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=(
            f"Interactive OS-popup bonding check (`CreateBond` / `RemoveBond`) on "
            f"{surface.upper()} {platform.upper()}. Requires a human to approve the OS "
            "pairing dialog on Android; excluded from unattended RF tiers."
        )
    )
    parser.add_argument("--device", required=True)
    if platform == "android":
        if surface == "tauri":
            parser.add_argument("--app-id", default=android_runner.DEFAULT_TAURI_APP_ID)
            parser.add_argument(
                "--activity", default=android_runner.DEFAULT_TAURI_ACTIVITY
            )
        elif surface == "flutter":
            parser.add_argument(
                "--app-id", default="dev.blengine.flutter.flutter_bleng_host"
            )
            parser.add_argument(
                "--activity",
                default="dev.blengine.flutter.flutter_bleng_host.MainActivity",
            )
        else:
            parser.add_argument("--app-id", required=True)
            parser.add_argument("--activity", required=True)
    else:
        parser.add_argument("--app-id", required=True)
    android_runner.add_fixture_arguments(parser)
    parser.add_argument("--timeout", type=float, default=240.0)
    parser.add_argument(
        "--authorize-manual-bonding",
        action="store_true",
        required=True,
        help="acknowledge that this check mutates OS pairing state and needs human popup consent",
    )
    return parser


def run_manual_bonding_cli(
    surface: Surface, platform: str, argv: Sequence[str] | None = None
) -> int:
    args = build_parser(surface, platform).parse_args(argv)
    run_id = str(uuid.uuid4())
    if ":" not in args.fixture_resource_identity:
        raise ValueError(
            "fixture resource identity must be canonical <kind>:<serial>: "
            f"{args.fixture_resource_identity!r}"
        )
    kind, serial = args.fixture_resource_identity.split(":", 1)
    fixture_identity = canonical_identity(kind, serial)
    if fixture_identity != args.fixture_resource_identity:
        raise ValueError(
            "fixture resource identity must be canonical: "
            f"{args.fixture_resource_identity!r} != {fixture_identity!r}"
        )
    contract = fixture_session.load_contract(args.fixture_contract.absolute())
    profile = fixture_session.load_session_profile(
        contract, args.fixture_profile.absolute()
    )
    print(
        f"manual_bonding=started surface={surface} platform={platform} "
        f"device={args.device} peer={profile.local_name}",
        flush=True,
    )
    if platform == "android":
        print(
            "ACTION REQUIRED: when the Android phone shows the Bluetooth pairing dialog "
            "for this fixture, tap Pair / Allow within 60 seconds.",
            flush=True,
        )
    deadline = time.monotonic() + args.timeout
    steps = manual_bonding_steps(
        platform=platform,
        expected_local_name=profile.local_name,
        service_filter=profile.service_uuid,
    )
    plan = build_harness_plan(
        "manual-bonding",
        steps,
        run_id=run_id,
        sequenced_handoffs=True,
        step_timeout_ms=max(DEFAULT_OBSERVATION_TIMEOUT_MS, BOND_CONSENT_TIMEOUT_MS),
    )
    with port_lease(args.fixture_port, purpose=f"manual-bonding:{run_id}") as lease:
        if lease.identity != fixture_identity:
            raise RuntimeError(
                f"fixture port {args.fixture_port!r} resolved to {lease.identity!r}, "
                f"expected {fixture_identity!r}"
            )
        fixture = DirectFixture(
            args.fixture_port,
            args.fixture_profile.absolute(),
            lease=lease,
        )
        # Preserve the resident dynamic GATT DB so teardown never triggers Zephyr's
        # GATT_RESET_SERVER ccc_values[] leak across runs.
        fixture._preserve_gatt = True
        try:
            # Enable Just Works bondable mode on the BTP peripheral for this manual run.
            fixture._gap.set_bondable(True)
            fixture._gap.set_io_cap(GAP_IO_CAP_NO_INPUT_NO_OUTPUT)
            fixture.start(deadline=deadline)
            if platform == "android":
                component = (
                    args.activity
                    if "/" in args.activity
                    else f"{args.app_id}/{args.activity}"
                )
                receipt = android_ipc.run_harness_plan(
                    serial=args.device,
                    plan=plan,
                    timeout=max(30.0, deadline - time.monotonic()),
                    on_handoff=lambda _action: None,
                    app_id=args.app_id,
                    activity=component,
                    launch=True,
                )
            else:
                receipt = ios_ipc.run_harness_plan(
                    device=args.device,
                    bundle_id=args.app_id,
                    plan=plan,
                    timeout=max(30.0, deadline - time.monotonic()),
                    on_handoff=lambda _action: None,
                    launch=True,
                )
            verify_manual_bonding_receipt(receipt, platform=platform)
        finally:
            try:
                fixture._gap.set_bondable(False)
            except BaseException:  # noqa: BLE001, S110
                pass
            try:
                fixture.stop()
            except BaseException:  # noqa: BLE001, S110
                pass
    print(
        f"manual_bonding=passed surface={surface} platform={platform} run_id={run_id}",
        flush=True,
    )
    return 0


__all__ = [
    "BOND_CONSENT_TIMEOUT_MS",
    "build_parser",
    "manual_bonding_steps",
    "run_manual_bonding_cli",
    "verify_manual_bonding_receipt",
]
