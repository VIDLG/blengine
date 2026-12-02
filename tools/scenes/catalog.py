"""The logical scene catalog: one row per capability, both lanes listed.

A scene name is a *capability* ("scan", "notify", "write fault"), not a file. Each lane lists
the artifacts that implement it, as logical names after a small alias table. Four guards keep the
catalog honest:

* every artifact a lane actually has must be listed here (no scene outside the catalog);
* every artifact listed here must still exist (no stale row after a rename);
* a scene implemented in both lanes must keep an artifact in both (`shared` ⇒ must align);
* a scene implemented in one lane must say, on its own row, either why that is intentional
  (`reason`) or what closes it (`gap`). Neither ⇒ `unclassified`, and the catalog test fails.

Nothing outside this module maintains a list of "differences": a row's own `reason`/`gap` is the
disposition, and the shared / intentional / gap sets are derived from it, so a new one-lane scene
cannot be added without deciding what it means.

The report is what to read when asking "how far apart are the two lanes?":

    python -m tools.scenes.catalog
"""

from __future__ import annotations

from collections.abc import Iterable
from dataclasses import dataclass


@dataclass(frozen=True)
class Scene:
    """One logical scene, with the artifacts that implement it per lane.

    Attributes:
        name: The capability's catalog name (the key aliases resolve to).
        summary: One line describing what the scene proves.
        react_native: RN plan keys that implement it, after alias resolution.
        tauri: `tests/scenes/<stem>.json` stems that implement it, after alias resolution.
        reason: Why a one-lane scene has no counterpart in the other lane. Empty for shared rows.
        gap: What the missing lane must build to close a one-lane scene. Empty for shared rows.
    """

    name: str
    summary: str
    react_native: tuple[str, ...] = ()
    tauri: tuple[str, ...] = ()
    reason: str = ""
    gap: str = ""


# Tauri file stem → logical scene. A file may implement a platform variation of one capability
# (`radio-*` is the macOS real-radio lane, `mobile-radio-*` the phone lane).
_TAURI_ALIASES = {
    "radio-ready": "link-ready",
    "radio-connect": "connect",
    "radio-reconnect": "reconnect",
    "radio-gatt": "gatt",
    "radio-io": "io",
    "radio-scan": "scan",
    "radio-write-commit": "write-commit",
    "radio-write-reject": "write-fault",
    "radio-two-links": "multi-link",
    "radio-two-peers": "multi-link",
    "mobile-radio-scan": "scan",
    # The same capability with a manufacturer predicate applied: the fixture advertises company
    # 0x0059, so the scene proves the filter is the reason the peer is (or is not) reported.
    "mobile-radio-scan-company": "scan",
    "mobile-radio-auto-connect": "auto-connect",
    "mobile-radio-notify": "notify",
    "mobile-radio-descriptor": "descriptor",
    "mobile-radio-adopt-platform": "adopt-platform",
    "mobile-radio-background": "background",
    "mobile-radio-write-reject": "write-fault",
    "radio-indication": "indication",
    "radio-recovery": "recovery",
    "radio-ccc-enable-reject": "ccc-enable-reject",
    "radio-ccc-disable-reject": "ccc-disable-reject",
    "mobile-radio-indication": "indication",
    "io-hex": "io",
    "adapter": "adapter-control",
    "cancel-connect": "cancellation",
}

# RN plan key → logical scene. A scene is several phases (`notification.scan:0`), so the phase
# suffix is dropped before the alias table is applied.
_RN_ALIASES = {
    "smoke": "session",
    "notification": "notify",
    "descriptor-io": "descriptor",
    "write-reject": "write-fault",
}


def tauri_logical(stem: str) -> str:
    """The catalog name for one `tests/scenes/<stem>.json` file."""
    return _TAURI_ALIASES.get(stem, stem)


def react_native_logical(key: str) -> str:
    """The catalog name for one plan key (`notification.scan:0` → `notify`)."""
    base = key.split(".", 1)[0].split(":", 1)[0]
    return _RN_ALIASES.get(base, base)


SCENES: tuple[Scene, ...] = (
    Scene(
        "session",
        "launch, open the workbench, close the session",
        react_native=("session",),
        reason="the Tauri window opens by itself; RN has a launch page to drive",
    ),
    Scene(
        "probe",
        "capabilities outside the observation main line",
        react_native=("probe",),
        reason="an RN page for capabilities outside the observation main line",
    ),
    Scene(
        "scan",
        "scan and observe advertisements",
        react_native=("scan",),
        tauri=("scan",),
    ),
    Scene(
        "scan-filter",
        "filters reach the platform scan predicate",
        tauri=("scan-filter",),
        reason="RN folds its filters into `scan`; Tauri authors them as their own plan",
    ),
    Scene(
        "connect",
        "connect to a peer",
        tauri=("connect",),
        reason="Tauri authors connect as its own plan; RN composes it into each scene",
    ),
    Scene(
        "reconnect",
        "connect again after a disconnect",
        tauri=("reconnect",),
        reason="same as `connect`: a reusable Tauri plan, an RN phase elsewhere",
    ),
    Scene(
        "gatt",
        "discover the topology",
        tauri=("gatt",),
        reason="same as `connect`: a reusable Tauri plan, an RN phase elsewhere",
    ),
    Scene(
        "io",
        "read, write and read back a characteristic",
        react_native=("io",),
        tauri=("io",),
    ),
    Scene(
        "notify",
        "subscribe, receive a value, unsubscribe",
        react_native=("notify",),
        tauri=("notify",),
    ),
    Scene(
        "indication",
        "subscribe in indication mode",
        react_native=("indication",),
        tauri=("indication",),
    ),
    Scene(
        "descriptor",
        "read a CCCD across a subscription, write a descriptor",
        react_native=("descriptor",),
        tauri=("descriptor",),
    ),
    Scene(
        "link-facts",
        "RSSI, MTU query/request, priority, GATT cache refresh",
        react_native=("link-facts",),
        tauri=("link-facts",),
    ),
    Scene(
        "bonds",
        "create and remove a bond, then query the inventory",
        tauri=("bonds",),
        reason="Tauri has a bond plan; RN's workbench does not claim one",
    ),
    Scene(
        "devices-query",
        "the connected inventory contains the linked peer",
        react_native=("devices-query",),
        tauri=("devices-query",),
    ),
    Scene(
        "devices-kinds",
        "bonded/companion inventories, answered with no peer and no link",
        react_native=("devices-kinds",),
        tauri=("devices-kinds",),
    ),
    Scene(
        "adopt",
        "turn an inventory key into a peripheral capability",
        react_native=("adopt",),
        tauri=("adopt",),
    ),
    Scene(
        "adopt-platform",
        "re-address the linked peer by its platform identity, without scanning",
        react_native=("adopt-platform",),
        tauri=("adopt-platform",),
    ),
    Scene(
        "auto-connect",
        "a standing connect-when-seen request",
        react_native=("auto-connect",),
        # One logical scene, two Tauri artifacts: the in-memory plan pins the refusal, and
        # `mobile-radio-auto-connect` proves the standing link by withdrawing the peer, requesting
        # the link, and letting the peer come back.
        tauri=("auto-connect",),
    ),
    Scene(
        "adapter-control",
        "radio power in both directions",
        react_native=("adapter-control",),
        tauri=("adapter-control",),
    ),
    Scene(
        "cancellation",
        "cancel a pending connect; the terminal still follows",
        react_native=("cancellation",),
        tauri=("cancellation",),
    ),
    Scene(
        "write-fault",
        "the peer refuses an armed write",
        react_native=("write-fault",),
        tauri=("write-fault",),
    ),
    Scene(
        "write-commit",
        "the peer commits an armed write",
        tauri=("write-commit",),
        reason="the Tauri fixture commits; RN's `io` covers a successful write",
    ),
    Scene(
        "ccc-enable-reject",
        "the peer refuses an enable",
        react_native=("ccc-enable-reject",),
        tauri=("ccc-enable-reject",),
    ),
    Scene(
        "ccc-disable-reject",
        "the peer refuses a disable",
        react_native=("ccc-disable-reject",),
        tauri=("ccc-disable-reject",),
    ),
    Scene(
        "passive-disconnect",
        "the peer drops the link without this host asking",
        react_native=("passive-disconnect",),
        tauri=("passive-disconnect",),
    ),
    Scene(
        "disconnect",
        "the operator disconnects",
        react_native=("disconnect",),
        tauri=("disconnect",),
    ),
    Scene(
        "connect-failure",
        "a connect that must fail",
        react_native=("connect-failure",),
        tauri=("connect-failure",),
    ),
    Scene(
        "recovery",
        "the App re-links a peer the platform dropped",
        react_native=("recovery",),
        tauri=("recovery",),
    ),
    Scene(
        "recovery-ten",
        "ten consecutive recoveries",
        react_native=("recovery-ten",),
        tauri=("recovery-ten",),
    ),
    Scene(
        "background",
        "the subscription outlives a background window",
        react_native=("background",),
        tauri=("background",),
    ),
    Scene(
        "multi-link",
        "two links, per-connection views",
        tauri=("multi-link",),
        reason="RN keeps two links in its separate multi-link lane",
    ),
    Scene(
        "link-ready",
        "the adapter is powered on and authorized",
        tauri=("link-ready",),
        reason="RN covers readiness in `probe` and `adapter-control`",
    ),
)


def one_lane(scene: Scene) -> bool:
    """True when this scene has no artifact in one of the two lanes."""
    return not (scene.react_native and scene.tauri)


def parity(scene: Scene) -> str:
    """The row's disposition, derived from its own lanes plus `reason`/`gap`.

    Returns:
        `shared` (both lanes), `lane-specific` (one lane, intentional), `gap` (one lane, still
        owed) or `unclassified` (one lane with neither field — a catalog defect).
    """
    if not one_lane(scene):
        return "shared"
    if scene.reason:
        return "lane-specific"
    if scene.gap:
        return "gap"
    return "unclassified"


# Derived, never authored: a shared row is by definition a scene both lanes must keep, and
# removing it from either lane is a regression rather than a plan change.
MUST_ALIGN: tuple[str, ...] = tuple(
    scene.name for scene in SCENES if parity(scene) == "shared"
)
INTENTIONAL_LANE_SPECIFIC = frozenset(
    scene.name for scene in SCENES if parity(scene) == "lane-specific"
)
PLANNED_GAPS = frozenset(scene.name for scene in SCENES if parity(scene) == "gap")

_LANES = {
    "react-native": "react_native",
    "tauri": "tauri",
}


def catalog_problems() -> list[str]:
    """Row-level defects no artifact scan can see: bad dispositions and duplicate names."""
    issues: list[str] = []
    seen: set[str] = set()
    for scene in SCENES:
        state = parity(scene)
        if scene.name in seen:
            issues.append(f"scene {scene.name!r} is listed twice")
        seen.add(scene.name)
        if scene.reason and scene.gap:
            issues.append(f"scene {scene.name!r} states both a reason and a gap")
        if state == "unclassified":
            issues.append(
                f"one-lane scene {scene.name!r} states neither a reason nor a gap"
            )
        if state == "shared" and (scene.reason or scene.gap):
            issues.append(f"shared scene {scene.name!r} must not carry a reason or gap")
    return issues


def lane_artifacts(lane: str) -> tuple[str, ...]:
    """Every logical artifact this catalog claims for one lane, with duplicates removed."""
    attribute = _LANES[lane]
    return tuple(
        dict.fromkeys(name for scene in SCENES for name in getattr(scene, attribute))
    )


def problems(lane: str, actual: Iterable[str]) -> list[str]:
    """Every catalog/artifact mismatch for one lane (empty means aligned)."""
    if lane not in _LANES:
        raise ValueError(f"unknown lane {lane!r}; expected one of {tuple(_LANES)}")
    seen = set(actual)
    known = {scene.name for scene in SCENES}
    listed = set(lane_artifacts(lane))

    issues: list[str] = []
    for name in sorted(seen - known):
        issues.append(f"{name!r} is not a catalog scene")
    for name in sorted(seen - listed):
        issues.append(f"{name!r} exists in {lane} but no catalog scene lists it")
    for name in sorted(listed - seen):
        issues.append(f"{name!r} is listed for {lane} but no artifact implements it")
    return issues


def alignment_problems(implemented: dict[str, set[str]]) -> list[str]:
    """`shared` scenes that are missing from either lane after its artifact scan."""
    issues: list[str] = []
    for name in MUST_ALIGN:
        for lane, artifacts in implemented.items():
            if name not in artifacts:
                issues.append(f"shared scene {name!r} has no artifact in {lane}")
    return issues


def report() -> str:
    """A human-readable parity table, grouped by derived disposition."""
    groups: dict[str, list[Scene]] = {
        "shared": [],
        "lane-specific": [],
        "gap": [],
        "unclassified": [],
    }
    for scene in SCENES:
        groups[parity(scene)].append(scene)

    lines: list[str] = []
    for title, scenes in (
        ("shared (must align)", groups["shared"]),
        ("lane-specific (intentional)", groups["lane-specific"]),
        ("gaps (planned)", groups["gap"]),
        ("unclassified (catalog defect)", groups["unclassified"]),
    ):
        lines.append(f"## {title}")
        for scene in scenes:
            lanes = "/".join(
                name
                for name, present in (
                    ("rn", bool(scene.react_native)),
                    ("tauri", bool(scene.tauri)),
                )
                if present
            )
            note = scene.reason or scene.gap
            suffix = f" — {note}" if note else ""
            lines.append(f"{scene.name:<18} {lanes:<12} {scene.summary}{suffix}")
        lines.append("")

    shared = len(groups["shared"])
    lines.append(
        f"summary: {shared} shared, {len(groups['lane-specific'])} lane-specific, "
        f"{len(groups['gap'])} gaps, {len(groups['unclassified'])} unclassified"
    )
    return "\n".join(lines).rstrip()


if __name__ == "__main__":
    print(report())
