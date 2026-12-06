"""Shared sequenced in-band handoff protocol for Tauri and RN in-process scene drivers.

Every in-process driver (`scene.rs` on Tauri, `sceneRunner.ts` on RN) communicates with the
host over one identical file-based vocabulary:

* `<seq:03>-<action>.req` containing JSON `{"run_id": "<uuid>", ...}`
* `<seq:03>-<action>.ack` pushed by the host after the host action completes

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
import re
from collections.abc import Callable
from dataclasses import dataclass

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


@dataclass(frozen=True)
class BackgroundRequest:
    seconds: float
    after_dwell: tuple[str, ...] = ()


def parse_request_name(name: str) -> tuple[str, str]:
    """Return `(action, ack_name)` for a sequenced (`001-publish.req`) or legacy marker."""
    sequenced = SEQUENCED_REQ_RE.fullmatch(name)
    if sequenced is not None:
        action = sequenced.group("action")
        return action, f"{sequenced.group('seq')}-{action}.ack"
    return name, handoffs.applied(name)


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
    """Decode `{"seconds": N, "after_dwell": [...]}` from a `background` request body."""
    seconds = default
    after_dwell: list[str] = []
    try:
        payload = json.loads(raw)
    except ValueError:
        return BackgroundRequest(seconds=default)
    if isinstance(payload, dict):
        raw_seconds = payload.get("seconds")
        if isinstance(raw_seconds, (int, float)) and raw_seconds > 0:
            seconds = float(raw_seconds)
        raw_after = payload.get("after_dwell")
        if isinstance(raw_after, list):
            for item in raw_after:
                if not isinstance(item, str) or (
                    item not in MANAGED_HOST_ACTIONS and item != ACTIVATE_ACTION
                ):
                    raise ValueError(
                        f"unsupported compound background action: {item!r}"
                    )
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
) -> bool:
    """Execute one handoff action (including compound iOS background cycles).

    Returns `True` if the action was recognized and dispatched, `False` otherwise.
    """
    if action == BACKGROUND_ACTION:
        req = parse_background_payload(raw_body)
        on_background(req.seconds)
        for follow_up in req.after_dwell:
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
