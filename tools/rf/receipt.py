"""Read one scene driver's receipt the same way on every platform.

A driver runs a plan and publishes a receipt; the receipt's *meaning* is platform-neutral and
belongs here, not in each executor. Two things must be decoded identically or a scene's
evidence would depend on which device it ran on:

* which receipt this is (`scope`, and at most the plan's own steps);
* every `run-status` read the plan asked for, decoded strictly — a drifted projection has to
  fail the scene instead of silently stopping being checked.

A **failed** scene stops at the step that failed, so its receipt reports a prefix of the plan.
That receipt is the most valuable evidence in the bundle (it names the step and what the App
showed), so it is admitted as a prefix and its reads are decoded leniently: a read that never
happened is absent rather than an error. A passing receipt must still report every step and
decode strictly.

The drivers themselves match `status` conditions loosely (a frame that does not decode simply
does not satisfy a condition); the strict rejection lives here.
"""

from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
from typing import Any

from tools.io.evidence_io import canonical
from tools.rf import run_status
from tools.rf.plans import STATUS_ID, handoff_step
from tools.rf.spec import Phase
from tools.scenes import receipts

#: The executor identities this package's two drivers publish; the spec owns them, so a rename
#: is one diff in `tests/scenes/spec/receipts.json`.
ANDROID_DRIVER = receipts.REACT_NATIVE.driver_for("android")
IOS_DRIVER = receipts.REACT_NATIVE.driver_for("ios")


@dataclass(frozen=True)
class MergedPlan:
    """One row order for both receipt verification and phase-local projections."""

    steps: tuple[dict, ...]
    # Handoffs belong to the merged plan only. Other rows retain their local step.
    phases: dict[str, list[tuple[int, dict]]]

    def split(self, merged: dict) -> dict[str, dict]:
        receipt = merged.get("receipt")
        rows = receipts.steps(receipt)
        if type(receipt) is not dict or type(rows) is not list:
            raise RuntimeError("the merged scene receipt is incomplete")
        if len(rows) > len(self.steps):
            raise RuntimeError("the merged scene receipt is longer than the plan")
        if len(rows) < len(self.steps) and receipts.verdict(receipt) == "passed":
            raise RuntimeError("the merged scene receipt is shorter than the plan")
        values = receipts.observations(receipt) or {}
        results = {}
        for name, origins in self.phases.items():
            reads = {}
            sliced = []
            for index, step in origins:
                if index >= len(rows) or rows[index] is None:
                    break  # A failed receipt is a prefix; retain the original failure.
                row = rows[index]
                sliced.append({**row, "step": step} if type(row) is dict else row)
                if step.get("op") == "read":
                    key = self.steps[index].get("as")
                    if key in values:
                        reads[str(step.get("as"))] = values[key]
            results[name] = {
                **merged,
                "receipt": {**receipt, "steps": sliced, "observations": reads},
                "projection": decode_projection(
                    {"steps": [step for _, step in origins]},
                    {"observations": reads},
                    partial=True,
                ),
            }
        return results


def merge_phases(
    phases: tuple[Phase, ...],
    steps_for: Callable[[Phase], tuple[dict, ...]],
    *,
    one_process: bool = True,
) -> MergedPlan:
    """Namespace reads that share a receipt, and reactivate only after backgrounding."""
    steps: list[dict] = []
    origins: dict[str, list[tuple[int, dict]]] = {}
    previous_was_background = False
    for index, phase in enumerate(phases):
        if phase.host is not None:
            steps.append(handoff_step(phase.host))
        origins[phase.name] = []
        local = steps_for(phase)
        for step in local:
            if index and not previous_was_background and step.get("op") == "activate":
                continue
            emitted = dict(step)
            if one_process and len(phases) > 1 and step.get("op") == "read":
                name = step.get("as")
                if type(name) is str and name:
                    emitted["as"] = f"{phase.name}::{name}"
            origins[phase.name].append((len(steps), step))
            steps.append(emitted)
        previous_was_background = any(step.get("op") == "background" for step in local)
    return MergedPlan(tuple(steps), origins)


def require_receipt(receipt: Any, *, driver: str, steps: int) -> dict[str, Any]:
    """Require this driver's receipt for a [steps]-step plan.

    The document shape is the shared one (`tests/scenes/spec/receipts.json`), so the only lane-specific
    check is the executor identity: an attachment or file from the other driver can never be
    misread as this one's.

    A passed receipt must report every step. A failed one stops at the failing step, so it
    reports a prefix; that is the evidence that names the step, not a malformed artifact.
    A receipt longer than the plan cannot be trusted either way.
    """
    if type(receipt) is not dict or receipts.driver(receipt) != driver:
        raise RuntimeError("scene receipt is not this driver's")
    if receipts.verdict(receipt) is None:
        raise RuntimeError("scene receipt carries no declared verdict")
    reported = receipts.steps(receipt)
    if type(reported) is not list or len(reported) > steps:
        raise RuntimeError(
            f"scene receipt reports {len(reported) if isinstance(reported, list) else reported} "
            f"steps of a {steps}-step plan"
        )
    if receipts.verdict(receipt) == "passed" and len(reported) != steps:
        raise RuntimeError(
            f"a passed scene receipt must report all {steps} steps, not {len(reported)}"
        )
    return receipt


def require_same_json(actual: Any, expected: Any, label: str) -> None:
    # JSON comparisons must distinguish true from 1, including inside nested receipts.
    if canonical(actual) != canonical(expected):
        raise ValueError(f"{label} mismatch")


def _step_echo(value: Any, *, tauri: bool) -> Any:
    # JS echoes integral seconds as integers. Rust also serializes absent options as null.
    if isinstance(value, dict):
        return {
            k: _step_echo(v, tauri=tauri)
            for k, v in value.items()
            if v is not None or not tauri
        }
    if isinstance(value, list):
        return [_step_echo(v, tauri=tauri) for v in value]
    if type(value) is float and value.is_integer():
        return int(value)
    return value


def require_plan_receipt(
    receipt: dict, *, driver: str, run_id: str, scene: str, steps: tuple[dict, ...]
) -> None:
    """Check raw rows before slicing replaces their echoed steps with phase-local ones."""
    require_receipt(receipt, driver=driver, steps=len(steps))
    tauri = driver == receipts.TAURI.driver
    if (
        type(receipt.get("schema_version")) is not int
        or receipt["schema_version"] != receipts.SCHEMA_VERSION
        or receipt.get("run_id") != run_id
        or receipts.scene(receipt) != scene
        or receipts.verdict(receipt) != "passed"
        or receipt.get("failure") is not None
        or (tauri and receipt.get("mode") != "harness")
    ):
        raise ValueError("foreign or failed scene receipt")
    reads = {}
    for index, (step, row) in enumerate(zip(steps, receipt["steps"], strict=True)):
        op = step["op"]
        if (
            type(row) is not dict
            or type(row.get("index")) is not int
            or row["index"] != index
            or row.get("op") != op
            or row.get("ok") is not True
            or row.get("failure") is not None
            or type(row.get("step")) is not dict
        ):
            raise ValueError(f"invalid scene row {index}")
        echo = _step_echo(row["step"], tauri=tauri)
        step = _step_echo(step, tauri=tauri)
        if tauri:
            if op == "read" and echo.get("optional") is False:
                del echo["optional"]
            if op == "answerAlert":
                # Step::AnswerAlert retains rules and required only.
                step.pop("timeout", None)
                step.pop("grace", None)
        require_same_json(echo, step, f"scene step {index}")
        observed = row.get("observed")
        if op in ("handoff", "read", "setText") and type(observed) is not dict:
            raise ValueError(f"missing scene observation {index}")
        if op == "handoff":
            if tauri:
                if observed.get("acknowledged") is not True:
                    raise ValueError(f"unacknowledged scene handoff {index}")
                action = observed.get("action")
            else:
                action = observed.get("handoff")
            require_same_json(action, step["action"], f"scene handoff {index}")
        elif op == "read":
            if type(observed.get("text")) is not str:
                raise ValueError(f"missing scene read {index}")
            reads[step["as"]] = observed["text"]
        elif op == "setText":
            require_same_json(
                observed.get("typed"),
                True if tauri else step["id"],
                f"scene input target {index}",
            )
            require_same_json(
                observed.get("value"), step["text"], f"scene input {index}"
            )
    require_same_json(receipt.get("observations"), reads, "scene read observations")


def require_shutdown_resources(receipt: dict, driver: str) -> None:
    if driver == receipts.TAURI.driver and not receipts.is_zero_shutdown_resources(
        receipt.get("resources")
    ):
        raise ValueError("missing or nonzero Tauri shutdown resources")


def decode_projection(
    plan: dict[str, Any], receipt: dict[str, Any], *, partial: bool = False
) -> dict[str, dict[str, str]]:
    """Strictly decode every `run-status` read the plan asked for.

    `partial` is for a failed scene's prefix receipt: a read that never happened is simply
    absent, while a read that did happen is still decoded strictly.
    """
    values = receipts.observations(receipt)
    if type(values) is not dict:
        raise RuntimeError("scene receipt carries no observations")
    decoded: dict[str, dict[str, str]] = {}
    for step in plan.get("steps") or []:
        if not isinstance(step, dict):
            continue
        if step.get("op") != "read" or step.get("id") != STATUS_ID:
            continue
        name = step.get("as")
        value = values.get(name)
        if value is None and partial:
            continue
        if type(value) is not str:
            raise RuntimeError(f"scene receipt has no {name!r} read")
        try:
            decoded[str(name)] = run_status.parse(value)
        except run_status.RunStatusError as error:
            raise RuntimeError(
                f"run-status read {name!r} is not this contract: {error}"
            ) from error
    return decoded
