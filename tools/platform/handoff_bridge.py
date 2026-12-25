"""Shared mobile handoff protocol for Tauri, RN and Flutter.

The mobile host only acknowledges managed fixture commands and app lifecycle requests.
One-way gates and the direct fixture's peer commands never trigger a mobile host action.

* `<seq:03>-<action>.req` containing JSON `{"run_id": "<uuid>", ...}`
* `<seq:03>-<action>.ack` pushed only after a supported command completes

For iOS background testing, where iOS suspends an in-process driver shortly after the app
moves to the background (~5 s), the `background` request may declare compound post-dwell
actions (`{"run_id": "...", "seconds": 15, "after_dwell": ["publish", "activate"]}`).
The host backgrounds the app, holds the full dwell, executes each `after_dwell` action
(for example emitting the BLE notification *while the app is genuinely backgrounded*, so
`UIBackgroundModes: bluetooth-central` wakes CoreBluetooth), brings the app back to the
foreground without restarting it, and then writes the single `.ack`.
"""

from __future__ import annotations

import json
import math
import re
import time
from collections.abc import Callable
from dataclasses import dataclass
from typing import Any

from tools.scenes import handoffs

FAST_POLL_SECONDS = 0.1
HANDOFF_DIR = "handoff"
SEQUENCED_REQ_RE = re.compile(r"^(?P<seq>[0-9]{3})-(?P<action>[a-z-]+)\.req$")

MANAGED_HOST_ACTIONS: frozenset[str] = frozenset(
    {
        handoffs.Marker.PUBLISH,
        handoffs.Marker.HOLD_ARM,
        handoffs.Marker.HOLD_VERIFY,
        handoffs.Marker.HOLD_RELEASE,
        handoffs.Marker.HOLD_REJECT,
        handoffs.Marker.DROP,
        handoffs.Marker.WITHDRAW,
        handoffs.Marker.RESUME,
    }
)
BACKGROUND_ACTION = handoffs.Marker.BACKGROUND
ACTIVATE_ACTION = handoffs.Marker.ACTIVATE
MOBILE_COMMANDS = MANAGED_HOST_ACTIONS | {BACKGROUND_ACTION, ACTIVATE_ACTION}
if not MOBILE_COMMANDS <= handoffs.ACKED:
    raise ValueError(
        "mobile host commands must require acknowledgement in handoffs.json"
    )


def plan_deadline(timeout: float, deadline: float | None) -> float:
    """Start the IPC budget before staging, capped by the owning scene."""
    if type(timeout) not in (int, float) or not math.isfinite(timeout) or timeout <= 0:
        raise ValueError("positive finite IPC timeout required")
    if deadline is not None and (
        type(deadline) not in (int, float) or not math.isfinite(deadline)
    ):
        raise ValueError("finite absolute IPC deadline required")
    end = time.monotonic() + timeout
    if deadline is not None:
        end = min(deadline, end)
    remaining(end)
    return end


def remaining(deadline: float | None, cap: float = math.inf) -> float:
    if deadline is None:
        return cap
    left = deadline - time.monotonic()
    if left <= 0:
        raise TimeoutError("scene IPC deadline exceeded")
    return min(left, cap)


def wait(seconds: float, deadline: float | None) -> None:
    time.sleep(remaining(deadline, seconds))
    remaining(deadline)


@dataclass(frozen=True)
class BackgroundRequest:
    seconds: float
    after_dwell: tuple[str, ...] = ()


def expected_sequenced_requests(steps: list[Any]) -> tuple[str, ...]:
    """Predict only one-request-per-handoff plans, never compound background actions."""
    requests: list[str] = []
    for step in steps:
        if not isinstance(step, dict) or step.get("op") == BACKGROUND_ACTION:
            return ()
        if step.get("op") != "handoff":
            continue
        action = step.get("action")
        if not isinstance(action, str) or action not in MANAGED_HOST_ACTIONS:
            return ()
        requests.append(f"{len(requests) + 1:03}-{action}.req")
    return tuple(requests)


def parse_request_name(name: str) -> tuple[str, str | None]:
    """Only mobile commands have an ACK path. Scans can also see gates and temporary files."""
    sequenced = SEQUENCED_REQ_RE.fullmatch(name)
    action = sequenced.group("action") if sequenced else name
    if action not in MOBILE_COMMANDS:
        return action, None
    if sequenced:
        return action, f"{sequenced.group('seq')}-{action}.ack"
    return action, handoffs.applied(action)


def request_matches_run(raw: str, run_id: str | None) -> bool:
    """Return True if the request belongs to `run_id` (or when no `run_id` filter is active)."""
    if not run_id:
        return True
    try:
        payload = json.loads(raw)
    except ValueError:
        return False
    return isinstance(payload, dict) and payload.get("run_id") == run_id


def parse_background_payload(raw: str, *, default: float = 3.0) -> BackgroundRequest:
    """Decode `{"seconds": N, "after_dwell": [...]}` from a `background` request body.

    Fails closed on malformed JSON, non-positive/non-finite/bool `seconds`, or non-list
    `after_dwell` so a corrupted handoff payload can never silently shrink a required dwell.
    Empty or legacy `"ready"` markers without JSON still use `default`.
    """
    stripped = raw.strip()
    if not stripped or stripped == "ready":
        return BackgroundRequest(seconds=default)
    try:
        payload = json.loads(stripped)
    except ValueError as error:
        raise ValueError(f"malformed background handoff JSON: {error}") from error
    if type(payload) is not dict:
        raise ValueError("background handoff payload must be a JSON object")
    seconds = default
    if "seconds" in payload:
        raw_seconds = payload["seconds"]
        if (
            type(raw_seconds) not in (int, float)
            or not math.isfinite(raw_seconds)
            or raw_seconds <= 0
        ):
            raise ValueError(f"invalid background dwell seconds: {raw_seconds!r}")
        seconds = float(raw_seconds)
    after_dwell: list[str] = []
    if "after_dwell" in payload and payload["after_dwell"] is not None:
        raw_after = payload["after_dwell"]
        if type(raw_after) is not list:
            raise ValueError("background after_dwell must be a list")
        for item in raw_after:
            if not isinstance(item, str) or (
                item not in MANAGED_HOST_ACTIONS and item != ACTIVATE_ACTION
            ):
                raise ValueError(f"unsupported compound background action: {item!r}")
            after_dwell.append(item)
    return BackgroundRequest(seconds=seconds, after_dwell=tuple(after_dwell))


def dispatch_handoff_request(
    *,
    action: str,
    raw_body: str,
    on_handoff: Callable[[str], None],
    on_background: Callable[[float], None],
    on_activate: Callable[[], None],
    post_publish_settle: Callable[[], None] | None = None,
    deadline: float | None = None,
) -> bool:
    """Execute one handoff action (including compound iOS background cycles).

    Returns `True` if the action was recognized and dispatched, `False` otherwise.
    """
    remaining(deadline)
    if action == BACKGROUND_ACTION:
        req = parse_background_payload(raw_body)
        on_background(req.seconds)
        for follow_up in req.after_dwell:
            remaining(deadline)
            if follow_up == ACTIVATE_ACTION:
                on_activate()
            elif follow_up in MANAGED_HOST_ACTIONS:
                on_handoff(follow_up)
                if (
                    follow_up == handoffs.Marker.PUBLISH
                    and post_publish_settle is not None
                ):
                    post_publish_settle()
        return True

    if action == ACTIVATE_ACTION:
        on_activate()
        return True

    if action in MANAGED_HOST_ACTIONS:
        on_handoff(action)
        return True

    return False
