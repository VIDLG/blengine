"""Android API 33+ Tauri probe for independent read and notification callbacks."""

from __future__ import annotations

from typing import Any

from tests.peripherals.nrftest_fixture.fixture_session import FixtureSession

from tools.platform.android import adb
from tools.rf import action_ledger, probe_tauri
from tools.rf.driver import SUBSCRIPTION_LEDGER
from tools.rf.evidence import render_gatt_value
from tools.rf.plans import STATUS_ID, build_harness_plan, handoff_step, plans
from tools.rf.receipt import decode_projection
from tools.rf.targets import read_only_target, subscription_target
from tools.scenes import receipts

NAME = "read-while-subscribed"
ROLE = "updates"


def require_api(device: str) -> int:
    api = adb.run_command(
        adb.adb_command(device, "shell", "getprop", "ro.build.version.sdk"),
        timeout=10,
        check=True,
    ).stdout.strip()
    if not api.isdecimal() or int(api) < 33:
        raise ValueError(f"{NAME} requires API 33+, got {api!r}")
    return int(api)


class SubscribedRead:
    def __init__(self, target: FixtureSession, run_id: str) -> None:
        uuid, mode, value = subscription_target(target, ROLE)
        read_uuid, self.initial = read_only_target(target, ROLE)
        self.update = bytes.fromhex(value)
        if uuid != read_uuid or mode != "notification" or self.initial == self.update:
            raise ValueError(
                "need one readable notify target with distinct before/after bytes"
            )
        self.uuid = uuid
        phases = plans(
            scene="notification",
            expected_local_name=target.local_name,
            service_filter=target.service_uuid,
            subscription={"uuid": uuid, "mode": mode, "value": value},
        )
        steps = list(phases["notification.subscribe"])
        # Publish between two explicit reads. Leave the event queued until both have settled.
        for total in (1, 2):
            if total == 2:
                steps.append(handoff_step("publish"))
            steps.extend(
                [
                    {"op": "tap", "id": "gatt-read"},
                    {
                        "op": "wait",
                        "id": STATUS_ID,
                        "status": self.active(total, 0),
                        "timeout": 30,
                    },
                    {"op": "read", "id": STATUS_ID, "as": f"active-{total}"},
                    {"op": "read", "id": "gatt-result", "as": f"read-{total}"},
                ]
            )
        steps.extend(phases["notification.collect"])
        self.plan = build_harness_plan(
            NAME, steps, run_id=run_id, sequenced_handoffs=True
        )

    def active(self, reads: int, events: int) -> dict[str, str]:
        return {
            "link": "connected",
            "gattTarget": self.uuid,
            "gattMatch": "one",
            "gattRead": "done" if reads else "none",
            "gattReads": "0",
            "gattReadTotal": str(reads),
            "notify": "subscribed",
            "notifyMode": "notification",
            "notifyTotal": str(events),
            "failure": "none",
        }

    def verify(self, receipt: dict[str, Any], published_hex: str | None) -> None:
        probe_tauri.require_completion(
            self.plan, receipt, receipts.TAURI.driver, mode="harness"
        )
        states = decode_projection(self.plan, receipt)
        seen = receipt["observations"]
        for record in receipt["steps"]:
            if record["op"] == "read":
                name = record["step"]["as"]
                raw = record["observed"]
                if raw.get("count") != 1 or raw.get("text") != seen[name]:
                    raise RuntimeError(f"ambiguous or mismatched observation {name}")
            elif record["op"] == "handoff":
                ack = record["observed"]
                if (
                    ack.get("action") != "publish"
                    or ack.get("acknowledged") is not True
                ):
                    raise RuntimeError("missing peer publication acknowledgement")
        for key, reads, events in (
            ("subscribed", 0, 0),
            ("active-1", 1, 0),
            ("active-2", 2, 0),
            ("notified", 2, 1),
        ):
            if not self.active(reads, events).items() <= states[key].items():
                raise RuntimeError(f"wrong read or subscription state at {key}")
        if (
            states["ended"]["notify"] != "ended"
            or states["closed"]["state"] != "closed"
        ):
            raise RuntimeError("missing disable or close")
        closed = states["closed"]
        if closed["link"] != "none" or closed["linkEnd"] != "none":
            raise RuntimeError(
                f"expected no live link or observed end after close, got "
                f"link={closed['link']} linkEnd={closed['linkEnd']}"
            )
        for index, value in enumerate((self.initial, self.update), 1):
            if seen[f"read-{index}"] != f"{self.uuid}: {render_gatt_value(value)}":
                raise RuntimeError(f"wrong read target or bytes at read {index}")
        if published_hex != self.update.hex() or seen[
            "notify-value"
        ] != render_gatt_value(self.update):
            raise RuntimeError("fixture publication and notification bytes must match")
        omitted, entries = action_ledger.parse(seen["ledger"])
        actions = []
        for _, action, outcome, _ in entries:
            if outcome != "succeeded":
                raise RuntimeError(f"{action} reported {outcome}")
            if action != "scan-pull" or actions[-1:] != [action]:
                actions.append(action)
        expected = list(SUBSCRIPTION_LEDGER)
        pull = expected.index("notify-pull")
        expected[pull:pull] = ["gatt-read", "gatt-read-wait"] * 2
        if omitted or actions != expected:
            raise RuntimeError(f"unexpected subscription ledger: {actions}")
