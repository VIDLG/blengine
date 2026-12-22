"""The scene receipt contract: one document shape for every lane.

A scene lane publishes evidence and a host tool reads it *after* the app may have exited. The
contract is deliberately one shape, not one per framework: a Tauri executor and a React Native
driver publish the same keys, so the host-side decoder does not branch on which lane produced a
document.

`tests/scenes/spec/receipts.json` is the one declaration:

* the progress-line channel (`prefix`, `facts`) for readiness facts a human may also read;
* the closed `verdicts` vocabulary;
* the receipt `schema_version`, its document keys and its step keys;
* each lane's artifact names (plan, receipt, progress file, owner marker, completion marker).

The Tauri host tools and the React Native runners read it through this door; the writers that
cannot share code (Rust, Kotlin, Swift) spell the same keys, and
`tools/tests/scenes/test_receipt_vocabulary.py` pins those literals to the spec. A rename is one diff.
"""

from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path
from typing import Any

#: The checked-in declaration every consumer derives from.
SPEC_PATH = (
    Path(__file__).resolve().parents[2] / "tests" / "scenes" / "spec" / "receipts.json"
)


@dataclass(frozen=True)
class Keys:
    """The document's key names, identical for every lane.

    Attributes:
        schema_version: The contract's version (`1` today), so a reader can refuse a newer one.
        driver: Which executor published the document (`tauri`, `android-scene-driver`, …).
        scene: The plan's own name, when the lane has one.
        verdict: The run's verdict, one of [`VERDICTS`].
        steps: The per-step records (a list; a failed run reports a prefix).
        failure: Why the run stopped, absent or null when it passed.
        observations: The lane's own projections (the `read` steps' values).
        resources: The owner's resource-zero snapshot, when the lane proves it.
        started_at_ms: Wall-clock start, when the lane records one.
        duration_ms: The run's duration, when the lane records one.
    """

    schema_version: str
    driver: str
    scene: str
    verdict: str
    steps: str
    failure: str
    observations: str
    resources: str
    started_at_ms: str
    duration_ms: str


@dataclass(frozen=True)
class StepKeys:
    """One step record's key names, identical for every lane.

    Attributes:
        index: The step's position in the plan.
        op: The step's operation (`wait`, `tap`, `read`, …).
        ok: Whether the step completed.
        elapsed_ms: How long the step took.
        observed: What the step saw (a bounded object).
        failure: Why the step failed, absent when it did not.
    """

    index: str
    op: str
    step: str
    ok: str
    elapsed_ms: str
    observed: str
    failure: str


@dataclass(frozen=True)
class Lane:
    """One lane's artifact names and executor identity.

    Attributes:
        name: The lane's key in the spec (`tauri`, `react-native`).
        driver: The single executor identity, for a lane with one (`tauri`).
        drivers: Executor identities by platform, for a lane with several (RN's two drivers).
        plan: The scene plan's file name, when the lane pushes one.
        scene_receipt: The evidence document's file name.
        bootstrap_receipt: The progress-line file, when the lane keeps one on the device.
        owner_marker: The single-use marker that selects an owner for one launch, if any.
        done: The driver's completion marker (the RN drivers publish one).
    """

    name: str
    driver: str | None
    drivers: dict[str, str]
    plan: str | None
    scene_receipt: str
    bootstrap_receipt: str | None
    owner_marker: str | None
    done: str | None

    def _required(self, field: str, value: str | None) -> str:
        if value is None:
            raise RuntimeError(
                f"{SPEC_PATH.name}: lane {self.name!r} declares no {field}"
            )
        return value

    @property
    def plan_name(self) -> str:
        """The plan's file name."""
        return self._required("plan", self.plan)

    @property
    def bootstrap_name(self) -> str:
        """The progress-line file's name."""
        return self._required("bootstrap_receipt", self.bootstrap_receipt)

    @property
    def marker_name(self) -> str:
        """The single-use owner marker's name."""
        return self._required("owner_marker", self.owner_marker)

    @property
    def done_name(self) -> str:
        """The driver's completion marker's name."""
        return self._required("done", self.done)

    @property
    def driver_name(self) -> str:
        """The executor identity of a lane that has exactly one."""
        return self._required("driver", self.driver)

    def driver_for(self, platform: str) -> str:
        """The executor identity of a lane that has one per platform."""
        try:
            return self.drivers[platform]
        except KeyError:
            raise ValueError(
                f"{SPEC_PATH.name}: lane {self.name!r} declares no {platform!r} driver"
            ) from None

    def receipt_for(self, run_id: str | None) -> str:
        """Run-scoped receipt name (prevents stale receipt reads in batched sessions)."""
        if not run_id:
            return self.scene_receipt
        if self.scene_receipt.endswith(".json"):
            return f"{self.scene_receipt[:-5]}-{run_id}.json"
        return f"{self.scene_receipt}-{run_id}"


def _text(value: Any, what: str) -> str:
    if not isinstance(value, str) or not value:
        raise TypeError(f"{SPEC_PATH.name}: {what} must be a non-empty string")
    return value


def _keys(raw: Any) -> Keys:
    if not isinstance(raw, dict):
        raise TypeError(f"{SPEC_PATH.name}: `receipt.keys` must be an object")
    return Keys(
        **{
            field: _text(raw.get(field), f"receipt.keys.{field}")
            for field in Keys.__dataclass_fields__
        }
    )


def _step_keys(raw: Any) -> StepKeys:
    if not isinstance(raw, dict):
        raise TypeError(f"{SPEC_PATH.name}: `receipt.step_keys` must be an object")
    return StepKeys(
        **{
            field: _text(raw.get(field), f"receipt.step_keys.{field}")
            for field in StepKeys.__dataclass_fields__
        }
    )


def _lane(name: str, raw: Any) -> Lane:
    if not isinstance(raw, dict):
        raise TypeError(f"{SPEC_PATH.name}: lane {name!r} must be an object")

    def optional(field: str) -> str | None:
        value = raw.get(field)
        return None if value is None else _text(value, f"{name}.{field}")

    driver = optional("driver")
    raw_drivers = raw.get("drivers")
    drivers: dict[str, str] = {}
    if raw_drivers is not None:
        if not isinstance(raw_drivers, dict) or not raw_drivers:
            raise TypeError(
                f"{SPEC_PATH.name}: {name}.drivers must be a non-empty object"
            )
        drivers = {
            platform: _text(value, f"{name}.drivers.{platform}")
            for platform, value in raw_drivers.items()
        }
    if (driver is None) == (not drivers):
        raise ValueError(
            f"{SPEC_PATH.name}: lane {name!r} declares either `driver` or `drivers`, not both"
        )
    return Lane(
        name=name,
        driver=driver,
        drivers=drivers,
        plan=optional("plan"),
        scene_receipt=_text(raw.get("scene_receipt"), f"{name}.scene_receipt"),
        bootstrap_receipt=optional("bootstrap_receipt"),
        owner_marker=optional("owner_marker"),
        done=optional("done"),
    )


def _load() -> tuple[
    str, int, frozenset[str], frozenset[str], Keys, StepKeys, dict[str, Lane]
]:
    with SPEC_PATH.open(encoding="utf-8") as handle:
        document = json.load(handle)
    prefix = _text(document.get("prefix"), "prefix")
    facts = document.get("facts")
    verdicts = document.get("verdicts")
    for field, values in (("facts", facts), ("verdicts", verdicts)):
        if not isinstance(values, list) or not all(
            isinstance(value, str) for value in values
        ):
            raise TypeError(f"{SPEC_PATH.name}: `{field}` must be a list of strings")
        if len(set(values)) != len(values):
            raise ValueError(f"{SPEC_PATH.name}: `{field}` repeats a value")
    receipt = document.get("receipt")
    if not isinstance(receipt, dict):
        raise TypeError(f"{SPEC_PATH.name}: `receipt` must be an object")
    schema_version = receipt.get("schema_version")
    if type(schema_version) is not int or schema_version < 1:
        raise TypeError(
            f"{SPEC_PATH.name}: receipt.schema_version must be a positive integer"
        )
    raw_lanes = document.get("lanes")
    if not isinstance(raw_lanes, dict) or not raw_lanes:
        raise TypeError(f"{SPEC_PATH.name}: `lanes` must be a non-empty object")
    lanes = {name: _lane(name, raw) for name, raw in raw_lanes.items()}
    if "tauri" not in lanes:
        raise ValueError(f"{SPEC_PATH.name}: the tauri lane is mandatory")
    return (
        prefix,
        schema_version,
        frozenset(facts),
        frozenset(verdicts),
        _keys(receipt.get("keys")),
        _step_keys(receipt.get("step_keys")),
        lanes,
    )


#: The `eprintln!` line prefix; a verbatim data line, never a `tracing` record.
PREFIX, SCHEMA_VERSION, FACTS, VERDICTS, KEYS, STEP_KEYS, LANES = _load()

#: The Tauri lane's names (desktop, iOS and Android read the same files).
TAURI = LANES["tauri"]

#: The React Native lanes' names (its writers are Kotlin and Swift).
REACT_NATIVE = LANES["react-native"]

#: The Flutter lane's names (Android, iOS, and macOS).
FLUTTER = LANES["flutter"]


def lane(name: str) -> Lane:
    """One declared lane, refusing a name no lane uses."""
    try:
        return LANES[name]
    except KeyError:
        raise ValueError(f"unknown receipt lane {name!r}") from None


def _value(document: Any, key: str) -> Any:
    return document.get(key) if isinstance(document, dict) else None


def driver(document: Any) -> str | None:
    """Which executor published the document, or `None` when it names none."""
    value = _value(document, KEYS.driver)
    return value if isinstance(value, str) else None


def scene(document: Any) -> str | None:
    """The plan's own name, or `None` when the lane has none."""
    value = _value(document, KEYS.scene)
    return value if isinstance(value, str) and value else None


def verdict(document: Any) -> str | None:
    """The receipt's verdict, or `None` when the document carries none."""
    value = _value(document, KEYS.verdict)
    return value if isinstance(value, str) and value in VERDICTS else None


def steps(document: Any) -> list[Any] | None:
    """The per-step records, or `None` when the document carries none."""
    value = _value(document, KEYS.steps)
    return value if isinstance(value, list) else None


def failure(document: Any) -> str | None:
    """Why the run stopped, or `None` when it did not report one."""
    value = _value(document, KEYS.failure)
    return value if isinstance(value, str) and value else None


def observations(document: Any) -> dict[str, Any] | None:
    """The lane's projections (its `read` steps' values), or `None` when it has none."""
    value = _value(document, KEYS.observations)
    return value if isinstance(value, dict) else None


#: Required counters in a resource-zero shutdown receipt snapshot.
SHUTDOWN_RESOURCE_KEYS = frozenset(
    {"callbacks", "connections", "pending_io", "peripherals"}
)


def is_zero_shutdown_resources(resources: Any) -> bool:
    """True when `resources` is a shutdown map with all four required zero counters."""
    return (
        isinstance(resources, dict)
        and SHUTDOWN_RESOURCE_KEYS <= resources.keys()
        and all(type(value) is int and value == 0 for value in resources.values())
    )


__all__ = [
    "FACTS",
    "FLUTTER",
    "KEYS",
    "LANES",
    "PREFIX",
    "REACT_NATIVE",
    "SCHEMA_VERSION",
    "SHUTDOWN_RESOURCE_KEYS",
    "SPEC_PATH",
    "STEP_KEYS",
    "TAURI",
    "VERDICTS",
    "Keys",
    "Lane",
    "StepKeys",
    "driver",
    "failure",
    "is_zero_shutdown_resources",
    "lane",
    "observations",
    "scene",
    "steps",
    "verdict",
]
