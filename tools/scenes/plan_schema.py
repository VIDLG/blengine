"""The scene-plan envelope, the per-lane step registry, and one validator.

A scene is a host-owned declarative plan over the App's pinned machine surface. The two lanes
(RN and Tauri) share the envelope and the semantics of `wait`/`tap`/`read`; they differ in the
surface and in the steps only one platform can perform. This module makes that split explicit:

* `TAURI_OPS` — DOM steps (`type` with `within` scoping, `sleep`).
* `REACT_NATIVE_OPS` — native steps (`activate`, `answerAlert`, `handoff`, `tapUntil`, …).
* `canonical_op` — names the shared capability (`type`/`setText` → `set_text`), so a report can
  say "both lanes can type" without pretending the step bodies are identical.

`validate_plan` returns human-readable problems instead of raising, so a guard can collect them
for every plan in a lane. It checks structure, not scenarios: a plan cannot decide what the host
does.

Usage::

    from tools.scenes import plan_schema
    problems = plan_schema.validate_plan(plan, lane=plan_schema.TAURI)
"""

from __future__ import annotations

import math
from typing import Any

from . import handoffs

TAURI = "tauri"
REACT_NATIVE = "react-native"
LANES = (TAURI, REACT_NATIVE)

# The naming rule that splits the fake-backend lane from the hardware lanes, in one place. A plan
# whose stem starts with one of these prefixes needs a radio or a phone; every other plan runs on
# the in-memory backend and is therefore drivable by every lane (Tauri webview, mobile in-process,
# desktop browser).
FAKE_LANE_PREFIXES = ("radio-", "mobile-radio-")


def is_fake_lane(stem: str) -> bool:
    """Whether `tests/scenes/<stem>.json` runs on the in-memory backend."""
    return not stem.startswith(FAKE_LANE_PREFIXES)


# Shared capabilities, as an operator would name them.
_CANONICAL = {
    "wait": "wait",
    "tap": "tap",
    "read": "read",
    "type": "set_text",
    "setText": "set_text",
    "sleep": "sleep",
    "still": "sleep",
}

TAURI_OPS = frozenset({"wait", "tap", "type", "read", "sleep", "handoff"})

# The marker names a `handoff` step may write, from the one spec every consumer derives from
# (`handoffs.py` explains why there is exactly one).
HANDOFF_ACTIONS = handoffs.NAMES

REACT_NATIVE_OPS = frozenset(
    {
        "wait",
        "waitAny",
        "still",
        "tap",
        "tapWhen",
        "tapUntil",
        "read",
        "setText",
        "activate",
        "answerAlert",
        "handoff",
        "background",
    }
)

# A Tauri plan that explicitly declares `"mode": "harness"` drives `<SceneHarness />` with the
# shared 21-scene vocabulary (every RN step plus the Tauri DOM/handoff steps).
TAURI_HARNESS_OPS = TAURI_OPS | REACT_NATIVE_OPS

_LANE_OPS = {TAURI: TAURI_OPS, REACT_NATIVE: REACT_NATIVE_OPS}


def canonical_op(op: str) -> str:
    """The shared capability an op expresses, or the op itself when it is lane-specific."""
    return _CANONICAL.get(op, op)


def validate_plan(document: Any, *, lane: str, source: str = "plan") -> list[str]:
    """Every structural problem in one plan document for one lane.

    `source` prefixes messages (a file name or a scene name). An empty list means valid.
    """
    if lane not in LANES:
        raise ValueError(f"unknown scene lane {lane!r}; expected one of {LANES}")

    problems: list[str] = []

    def note(index: int | None, detail: str) -> None:
        where = source if index is None else f"{source} step {index}"
        problems.append(f"{where}: {detail}")

    if not isinstance(document, dict):
        note(None, f"expected a plan object, got {type(document).__name__}")
        return problems

    scene = document.get("scene")
    if scene is not None and (not isinstance(scene, str) or not scene.strip()):
        note(None, "`scene` must be a non-empty string when present")

    budget = document.get("step_timeout_ms")
    if budget is not None and (
        not isinstance(budget, int) or isinstance(budget, bool) or budget <= 0
    ):
        note(None, "`step_timeout_ms` must be a positive integer")

    mode = document.get("mode")
    if mode is not None and mode not in ("dashboard", "harness"):
        note(None, f"`mode` must be 'dashboard' or 'harness', got {mode!r}")

    steps = document.get("steps")
    if not isinstance(steps, list) or not steps:
        note(None, "`steps` must be a non-empty list")
        return problems

    seen_reads: set[str] = set()
    allowed = (
        TAURI_HARNESS_OPS if lane == TAURI and mode == "harness" else _LANE_OPS[lane]
    )

    for index, step in enumerate(steps):
        if not isinstance(step, dict):
            note(index, f"expected a step object, got {type(step).__name__}")
            continue
        op = step.get("op")
        if not isinstance(op, str) or not op:
            note(index, "`op` is missing")
            continue
        if op not in allowed:
            note(index, f"`{op}` is not a {lane} step (allowed: {sorted(allowed)})")
            continue

        _check_step(op, step, index, note, seen_reads)

        if lane == TAURI and op == "handoff":
            # The marker vocabulary is the fixture's, so it belongs to the lane that has a
            # fixture; RN names its own host phases.
            action = step.get("action")
            if (
                isinstance(action, str)
                and action.strip()
                and action not in HANDOFF_ACTIONS
            ):
                note(
                    index,
                    f"`handoff` action {action!r} is not in the {lane} vocabulary "
                    f"({', '.join(sorted(HANDOFF_ACTIONS))})",
                )

    return problems


def _positive_number(value: Any) -> bool:
    return (
        isinstance(value, (int, float))
        and not isinstance(value, bool)
        and math.isfinite(value)
        and value > 0
    )


def _check_step(
    op: str, step: dict[str, Any], index: int, note, seen_reads: set[str]
) -> None:
    """Per-step required fields. Shared ops keep the same requirements in both lanes."""
    if op in {"wait"}:
        if not isinstance(step.get("id"), str):
            note(index, "`wait` needs the `id` it reads")
        timeout = step.get("timeout", step.get("timeout_ms"))
        if timeout is not None and not _positive_number(timeout):
            note(index, "`timeout` must be a positive number")

    elif op == "waitAny":
        branches = step.get("any")
        if not isinstance(branches, list) or not branches:
            note(index, "`waitAny` needs a non-empty `any` list")

    elif op in {"tap", "tapWhen", "tapUntil"}:
        if not isinstance(step.get("id"), str) and not isinstance(
            step.get("text"), str
        ):
            note(index, f"`{op}` needs an `id` or a `text`")

    elif op in {"type", "setText"}:
        if not isinstance(step.get("id"), str):
            note(index, f"`{op}` needs the `id` of the input")
        if not isinstance(step.get("text"), str):
            note(index, f"`{op}` needs the `text` to write")

    elif op == "read":
        if not isinstance(step.get("id"), str):
            note(index, "`read` needs the `id` it reads")
        label = step.get("as")
        if not isinstance(label, str) or not label.strip():
            note(index, "`read` needs a non-empty `as` label")
        elif label in seen_reads:
            note(index, f"`as` label {label!r} is already used by an earlier read")
        else:
            seen_reads.add(label)

    elif op == "sleep":
        if not _positive_number(step.get("ms")):
            note(index, "`sleep` needs a positive `ms`")

    elif op == "still":
        if not isinstance(step.get("id"), str):
            note(index, "`still` needs the `id` it watches")
        if not _positive_number(step.get("for")):
            note(index, "`still` needs a positive `for` (seconds)")

    elif op == "handoff":
        action = step.get("action")
        if not isinstance(action, str) or not action.strip():
            note(index, "`handoff` needs its host `action`")

    elif op == "answerAlert":
        if not isinstance(step.get("rules"), list):
            note(index, "`answerAlert` needs its `rules` list")

    elif op == "activate":
        return

    elif op == "background":
        if not _positive_number(step.get("for")):
            note(index, "`background` needs a positive `for` (seconds)")
