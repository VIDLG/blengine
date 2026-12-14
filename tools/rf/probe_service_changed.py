"""Verify unsolicited GATT invalidation on one uninterrupted Android link."""

from __future__ import annotations

import uuid
from typing import Any

from tests.peripherals.nrftest_fixture.fixture_session import FixtureSession
from tests.peripherals.nrftest_fixture.service_changed import ServiceChange

from tools.rf import action_ledger, probe_tauri
from tools.rf.driver import SUBSCRIPTION_LEDGER
from tools.rf.evidence import render_gatt_value
from tools.rf.plans import STATUS_ID, build_harness_plan, handoff_step, plans
from tools.rf.receipt import decode_projection
from tools.rf.targets import subscription_target
from tools.scenes import receipts

NAME = "service-changed"
SERVICE_CHANGED = "00002a05-0000-1000-8000-00805f9b34fb"


def verify_fixture(facts: dict[str, Any]) -> None:
    """Validate the recorded live checkpoints and the subsequent owned cleanup."""
    if facts.get("added") is not True or facts.get("service_changed_ccc") != "0200":
        raise RuntimeError("missing subscribed Service Changed ADD")
    if facts.get("recovered_same_peer") is not True:
        raise RuntimeError("missing same-peer recovery proof")

    def epoch(key: str) -> int:
        value = facts.get(key)
        if type(value) is not int or not 0 < value <= 0xFFFFFFFF:
            raise RuntimeError(f"invalid {key}")
        return value

    if (
        epoch("recovered_connection_epoch") != epoch("connection_epoch")
        or epoch("recovered_bearer_epoch") != epoch("bearer_epoch")
        or epoch("added_epoch") != epoch("database_epoch") + 1
        or epoch("recovered_database_epoch") != epoch("added_epoch")
    ):
        raise RuntimeError("Service Changed epoch mismatch")
    if facts.get("removed") is not True or facts.get("restored") is not True:
        raise RuntimeError("incomplete Service Changed cleanup")


class ServiceChanged:
    def __init__(
        self, target: FixtureSession, run_id: str, evidence: dict[str, Any]
    ) -> None:
        self.fixture = ServiceChange(uuid.UUID(run_id).bytes, evidence)
        self.uuid, _, value = subscription_target(target, "updates")
        self.expected = f"{self.uuid}: {render_gatt_value(self.fixture.challenge)}"
        phases = plans(
            scene="notification",
            expected_local_name=target.local_name,
            service_filter=target.service_uuid,
            subscription={
                "uuid": SERVICE_CHANGED,
                "mode": "indication",
                "value": value,
            },
        )
        steps = list(phases["notification.subscribe"])
        declare = next(
            i for i, step in enumerate(steps) if step.get("id") == "gatt-target"
        )
        steps[declare:declare] = [*self._read("challenge", 1), handoff_step("publish")]
        steps.extend(
            [
                handoff_step("publish"),
                {
                    "op": "wait",
                    "id": STATUS_ID,
                    "status": {"link": "connected", "gatt": "none", "notify": "ended"},
                    "timeout": 15,
                },
                {"op": "read", "id": STATUS_ID, "as": "invalidated"},
                {"op": "tap", "id": "discover-gatt"},
                {
                    "op": "wait",
                    "id": STATUS_ID,
                    "status": {
                        "link": "connected",
                        "gatt": "ready",
                        "gattMatch": "one",
                    },
                    "timeout": 30,
                },
                *self._read("recovered", 2),
                {"op": "read", "id": STATUS_ID, "as": "rediscovered"},
                handoff_step("publish"),
                {"op": "tap", "id": "close-session"},
                {
                    "op": "wait",
                    "id": STATUS_ID,
                    "status": {"state": "closed"},
                    "timeout": 30,
                },
                {"op": "read", "id": "action-ledger", "as": "ledger"},
                {"op": "read", "id": STATUS_ID, "as": "closed"},
            ]
        )
        self.plan = build_harness_plan(
            NAME, steps, run_id=run_id, sequenced_handoffs=True
        )

    def _read(self, name: str, total: int) -> list[dict[str, Any]]:
        return [
            {"op": "setText", "id": "gatt-target", "text": self.uuid, "timeout": 15},
            {
                "op": "wait",
                "id": STATUS_ID,
                "status": {"gattTarget": self.uuid, "gattMatch": "one"},
                "timeout": 15,
            },
            {"op": "tap", "id": "gatt-read"},
            {
                "op": "wait",
                "id": STATUS_ID,
                "status": {"gattRead": "done", "gattReadTotal": str(total)},
                "timeout": 15,
            },
            {
                "op": "wait",
                "id": "gatt-result",
                "labelContains": self.expected,
                "timeout": 10,
            },
            {"op": "read", "id": "gatt-result", "as": name},
        ]

    def verify(self, receipt: dict[str, Any]) -> None:
        probe_tauri.require_completion(
            self.plan, receipt, receipts.TAURI.driver, mode="harness"
        )
        states = decode_projection(self.plan, receipt)
        seen = receipt["observations"]
        verify_fixture(self.fixture.evidence)
        if seen["challenge"] != self.expected or seen["recovered"] != self.expected:
            raise RuntimeError("wrong challenge readback")
        for record in receipt["steps"]:
            obs = record["observed"]
            if record["op"] == "handoff" and (
                obs.get("action") != "publish" or obs.get("acknowledged") is not True
            ):
                raise RuntimeError("unacknowledged service change")
            if record["op"] == "read" and (
                obs.get("count") != 1 or obs.get("text") != seen[record["step"]["as"]]
            ):
                raise RuntimeError("inconsistent probe observation")
        if (
            not {
                "gattTarget": SERVICE_CHANGED,
                "gattMatch": "one",
                "gattProps": "indicate",
                "notifyMode": "indication",
            }.items()
            <= states["subscribed"].items()
        ):
            raise RuntimeError(
                "missing explicit Service Changed indication subscription"
            )
        for key, gatt, notify in (
            ("subscribed", "ready", "subscribed"),
            ("invalidated", "none", "ended"),
            ("rediscovered", "ready", "ended"),
        ):
            expected = {
                "link": "connected",
                "linkEnd": "none",
                "gatt": gatt,
                "gattMatch": "none" if key == "invalidated" else "one",
                "notify": notify,
                "refresh": "none",
                "failure": "none",
            }
            if not expected.items() <= states[key].items():
                raise RuntimeError(f"unexpected {key} state: {states[key]}")
        if (
            not {"state": "closed", "link": "none", "linkEnd": "none"}.items()
            <= states["closed"].items()
        ):
            raise RuntimeError("missing clean link closure")
        omitted, entries = action_ledger.parse(seen["ledger"])
        actions = []
        for _, action, outcome, _ in entries:
            if outcome != "succeeded":
                raise RuntimeError(f"{action} reported {outcome}")
            if action != "scan-pull" or actions[-1:] != [action]:
                actions.append(action)
        expected_actions = list(
            SUBSCRIPTION_LEDGER[: SUBSCRIPTION_LEDGER.index("notify-enable")]
        )
        expected_actions.extend(
            [
                "gatt-read",
                "gatt-read-wait",
                "notify-enable",
                "notify-enable-wait",
                "gatt-discover",
                "gatt-discover-wait",
                "gatt-read",
                "gatt-read-wait",
                "close",
            ]
        )
        if omitted or actions != expected_actions:
            raise RuntimeError(f"unexpected service change ledger: {actions}")
