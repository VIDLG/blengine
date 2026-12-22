"""Pure leaf RF scene specification, phase table, order, and shared constants.

Zero imports from other `tools.rf.*` modules so `evidence`, `driver`, `targets`,
`plans`, `receipt`, and `sequence` form a strict acyclic DAG with one source of truth.
"""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass

MANAGED_PLATFORMS = ("android", "ios")
MANAGED_SURFACES = ("rn", "tauri", "flutter")

# Standard Bluetooth Core Spec ATT error code used for firmware-injected rejections (Unlikely Error).
REJECT_ATT_RESULT = 0x0E


@dataclass(frozen=True)
class SceneEvidence:
    """One managed mobile UI scene's evidence vocabulary."""

    name: str
    rf: str
    trace: tuple[str, ...]
    characteristic_role: str | None = None
    kind: str = "scan"
    cycles: int | None = None
    min_seconds: int | None = None


SCAN_SCENE = SceneEvidence(
    name="scan",
    rf="scan-ui-observation",
    trace=(
        "idle",
        "started",
        "scan:running",
        "scan:advertisement-matched",
        "scan:stopped",
        "closed",
    ),
)
_SUBSCRIPTION_TRACE = (
    "idle",
    "started",
    "scan:running",
    "scan:advertisement-matched",
    "scan:stopped",
    "link:connected",
    "gatt:ready",
    "notify:subscribed",
    "notify:value-matched",
    "notify:disabled",
    "notify:ended",
    "closed",
)
NOTIFICATION_SCENE = SceneEvidence(
    name="notification",
    rf="notification-ui-observation",
    trace=_SUBSCRIPTION_TRACE,
    characteristic_role="updates",
    kind="subscription",
)
INDICATION_SCENE = SceneEvidence(
    name="indication",
    rf="indication-ui-observation",
    trace=_SUBSCRIPTION_TRACE,
    characteristic_role="indications",
    kind="subscription",
)
IO_SCENE = SceneEvidence(
    name="io",
    rf="io-ui-observation",
    trace=(
        "idle",
        "started",
        "scan:running",
        "scan:advertisement-matched",
        "scan:stopped",
        "link:connected",
        "gatt:ready",
        "io:read-initial",
        "io:written",
        "io:readback",
        "io:written-no-response",
        "io:readback-no-response",
        "rssi:observed",
        "closed",
    ),
    characteristic_role="read-write",
    kind="io",
)
CANCELLATION_SCENE = SceneEvidence(
    name="cancellation",
    rf="cancellation-ui-observation",
    trace=(
        "idle",
        "started",
        "scan:running",
        "scan:advertisement-matched",
        "scan:stopped",
        "link:connected",
        "gatt:ready",
        "read:held",
        "read:queued",
        "cancel:queued-accepted",
        "read:active-completed",
        "read:recovered",
        "closed",
    ),
    characteristic_role="read-write",
    kind="cancellation",
)
WRITE_REJECT_SCENE = SceneEvidence(
    name="write-reject",
    rf="write-reject-ui-observation",
    trace=(
        "idle",
        "started",
        "scan:running",
        "scan:advertisement-matched",
        "scan:stopped",
        "link:connected",
        "gatt:ready",
        "read:initial",
        "write:held",
        "write:rejected",
        "value:unchanged",
        "write:recovered",
        "value:stored",
        "closed",
    ),
    characteristic_role="read-write",
    kind="write-reject",
)
CCC_ENABLE_REJECT_SCENE = SceneEvidence(
    name="ccc-enable-reject",
    rf="ccc-enable-reject-ui-observation",
    trace=(
        "idle",
        "started",
        "scan:running",
        "scan:advertisement-matched",
        "scan:stopped",
        "link:connected",
        "gatt:ready",
        "notify:held",
        "notify:rejected",
        "notify:recovered",
        "notify:value-matched",
        "notify:disabled",
        "notify:ended",
        "closed",
    ),
    characteristic_role="updates",
    kind="ccc-enable-reject",
)
CCC_DISABLE_REJECT_SCENE = SceneEvidence(
    name="ccc-disable-reject",
    rf="ccc-disable-reject-ui-observation",
    trace=(
        "idle",
        "started",
        "scan:running",
        "scan:advertisement-matched",
        "scan:stopped",
        "link:connected",
        "gatt:ready",
        "notify:subscribed",
        "notify:value-matched",
        "notify:held",
        "notify:rejected",
        "notify:probed",
        "notify:recovered",
        "notify:ended",
        "closed",
    ),
    characteristic_role="updates",
    kind="ccc-disable-reject",
)
# Canonical fault contract per fault scene kind: (nrfix operation, characteristic role, decision).
FAULT_SPECS: dict[str, tuple[str, str, str]] = {
    "cancellation": ("read", "read-write", "commit"),
    "write-reject": ("write", "read-write", "reject"),
    "ccc-enable-reject": ("ccc", "updates", "reject"),
    "ccc-disable-reject": ("ccc", "updates", "reject"),
}
FAULT_KINDS = frozenset(FAULT_SPECS)

DISCONNECT_SCENE = SceneEvidence(
    name="disconnect",
    rf="disconnect-ui-observation",
    trace=(
        "idle",
        "started",
        "scan:running",
        "scan:advertisement-matched",
        "scan:stopped",
        "link:connected",
        "gatt:ready",
        "read:initial",
        "notify:subscribed",
        "notify:value-matched",
        "link:end-requested",
        "notify:ended",
        "link:silent",
        "controls:withdrawn",
        "closed",
    ),
    characteristic_role="updates",
    kind="disconnect",
)
BACKGROUND_SCENE = SceneEvidence(
    name="background",
    rf="background-subscription-observation",
    trace=(
        "idle",
        "started",
        "scan:running",
        "scan:advertisement-matched",
        "scan:stopped",
        "link:connected",
        "gatt:ready",
        "notify:subscribed",
        "notify:value-matched",
        "notify:backgrounded",
        "notify:resumed",
        "notify:value-after-resume",
        "closed",
    ),
    characteristic_role="updates",
    kind="background",
    min_seconds=120,
)
CONNECT_FAILURE_SCENE = SceneEvidence(
    name="connect-failure",
    rf="connect-failure-ui-observation",
    trace=(
        "idle",
        "started",
        "scan:running",
        "scan:advertisement-matched",
        "scan:stopped",
        "peer:withdrawn",
        "connect:refused",
        "link:absent",
        "link:silent",
        "controls:withdrawn",
        "closed",
    ),
    kind="connect-failure",
)
CANCEL_CONNECT_SCENE = SceneEvidence(
    name="cancel-connect",
    rf="cancel-connect-ui-observation",
    trace=(
        "idle",
        "started",
        "scan:running",
        "scan:advertisement-matched",
        "scan:stopped",
        "peer:withdrawn",
        "connect:cancelled",
        "link:absent",
        "link:silent",
        "controls:withdrawn",
        "closed",
    ),
    kind="cancel-connect",
)
LINK_FACTS_SCENE = SceneEvidence(
    name="link-facts",
    rf="link-facts-ui-observation",
    trace=(
        "idle",
        "started",
        "scan:running",
        "scan:advertisement-matched",
        "scan:stopped",
        "link:connected",
        "mtu:observed",
        "mtu:request-answered",
        "mtu:re-queried",
        "phy:observed",
        "phy:request-answered",
        "phy:re-queried",
        "priority:answered",
        "cache:refresh-answered",
        "gatt:recovered",
        "gatt:large-mtu-io",
        "closed",
    ),
    characteristic_role="read-write",
    kind="link-facts",
)
DESCRIPTOR_IO_SCENE = SceneEvidence(
    name="descriptor-io",
    rf="descriptor-io-ui-observation",
    trace=(
        "idle",
        "started",
        "scan:running",
        "scan:advertisement-matched",
        "scan:stopped",
        "link:connected",
        "gatt:ready",
        "cccd:initial",
        "notify:subscribed",
        "cccd:enabled",
        "notify:disabled",
        "cccd:cleared",
        "cccd:write-answered",
        "cccd:unchanged",
        "cud:initial",
        "cud:written",
        "cud:readback",
        "closed",
    ),
    characteristic_role="updates",
    kind="descriptor-io",
)
INVENTORY_ADOPT_SCENE = SceneEvidence(
    name="inventory-adopt",
    rf="inventory-adopt-ui-observation",
    trace=(
        "idle",
        "started",
        "scan:running",
        "scan:advertisement-matched",
        "scan:stopped",
        "link:connected",
        "devices:listed",
        "devices:peer-connected",
        "adopt:answered",
        "adopt:platform-answered",
        "devices:bonded-answered",
        "devices:companion-answered",
        "link:disconnected",
        "link:reconnected-no-scan",
        "closed",
    ),
    kind="inventory-adopt",
)
AUTO_CONNECT_SCENE = SceneEvidence(
    name="auto-connect",
    rf="auto-connect-ui-observation",
    trace=(
        "idle",
        "started",
        "scan:running",
        "scan:advertisement-matched",
        "scan:stopped",
        "peer:withdrawn",
        "auto:connected",
        "closed",
    ),
    kind="auto-connect",
)


def recovery_trace(cycles: int) -> tuple[str, ...]:
    """The trace of an N-cycle same-owner recovery, derived from cycle count."""
    if type(cycles) is not int or not 1 <= cycles <= 10:
        raise ValueError("recovery cycles must be an integer in [1, 10]")
    trace: list[str] = ["idle", "started"]
    for n in range(cycles):
        trace.extend(
            (
                f"cycle:{n}:scan",
                f"cycle:{n}:link",
                f"cycle:{n}:dropped",
                f"cycle:{n}:announced",
            )
        )
        if n == 0:
            trace.extend(("cycle:0:silent", "cycle:0:controls-withdrawn"))
    trace.append("closed")
    return tuple(trace)


RECOVERY_SCENE = SceneEvidence(
    name="recovery",
    rf="recovery-ui-observation",
    trace=recovery_trace(3),
    characteristic_role="read-write",
    kind="recovery",
    cycles=3,
    min_seconds=300,
)
RECOVERY_TEN_SCENE = SceneEvidence(
    name="recovery-ten",
    rf="recovery-ten-ui-observation",
    trace=recovery_trace(10),
    characteristic_role="read-write",
    kind="recovery",
    cycles=10,
    min_seconds=1500,
)

SCENES = {
    scene.name: scene
    for scene in (
        SCAN_SCENE,
        NOTIFICATION_SCENE,
        INDICATION_SCENE,
        IO_SCENE,
        CANCELLATION_SCENE,
        RECOVERY_SCENE,
        RECOVERY_TEN_SCENE,
        WRITE_REJECT_SCENE,
        CCC_ENABLE_REJECT_SCENE,
        CCC_DISABLE_REJECT_SCENE,
        BACKGROUND_SCENE,
        DISCONNECT_SCENE,
        CONNECT_FAILURE_SCENE,
        CANCEL_CONNECT_SCENE,
        LINK_FACTS_SCENE,
        DESCRIPTOR_IO_SCENE,
        INVENTORY_ADOPT_SCENE,
        AUTO_CONNECT_SCENE,
    )
}
TRACE = list(SCAN_SCENE.trace)


@dataclass(frozen=True)
class Phase:
    """One run of the App, and the host action that must precede it."""

    name: str
    host: str | None = None


PHASES: dict[str, tuple[Phase, ...]] = {
    "scan": (Phase("scan"),),
    "io": (Phase("io"),),
    "notification": (Phase("subscribe"), Phase("collect", host="publish")),
    "indication": (Phase("subscribe"), Phase("collect", host="publish")),
    "cancellation": (
        Phase("open"),
        Phase("hold", host="hold-arm"),
        Phase("queue", host="hold-verify"),
        Phase("settle", host="hold-release"),
    ),
    "write-reject": (
        Phase("open"),
        Phase("dispatch", host="hold-arm"),
        Phase("settle", host="hold-reject"),
    ),
    "ccc-enable-reject": (
        Phase("open"),
        Phase("enable", host="hold-arm"),
        Phase("settle", host="hold-reject"),
        Phase("collect", host="publish"),
    ),
    "ccc-disable-reject": (
        Phase("open"),
        Phase("subscribe"),
        Phase("value", host="publish"),
        Phase("hold", host="hold-arm"),
        Phase("reject", host="hold-reject"),
        Phase("probe", host="publish"),
    ),
    "disconnect": (
        Phase("open"),
        Phase("value", host="publish"),
        Phase("sever"),
    ),
    "connect-failure": (
        Phase("open"),
        Phase("attempt", host="withdraw"),
    ),
    "cancel-connect": (
        Phase("open"),
        Phase("cancel", host="withdraw"),
        Phase("settle", host="resume"),
    ),
    "link-facts": (Phase("facts"),),
    "descriptor-io": (Phase("descriptor"),),
    "inventory-adopt": (
        Phase("open"),
        Phase("reconnect", host="resume"),
    ),
    "auto-connect": (
        Phase("open"),
        Phase("arm", host="withdraw"),
        Phase("settle", host="resume"),
    ),
    "background": (
        Phase("open"),
        Phase("subscribe"),
        Phase("value", host="publish"),
        Phase("away"),
        Phase("back", host="publish"),
    ),
}
REPEATING_SCENES = frozenset({"recovery", "recovery-ten"})
PLANNED_SCENES = frozenset(PHASES) | REPEATING_SCENES


def phases_for(scene: SceneEvidence) -> tuple[Phase, ...]:
    """The phase list one scene runs, static or derived from its declared cycle count."""
    if scene.kind in REPEATING_SCENES:
        cycles = scene.cycles
        if type(cycles) is not int or not 1 <= cycles <= 10:
            raise ValueError("a repeating scene must declare 1..10 cycles")
        phases: list[Phase] = []
        for index in range(cycles):
            if index == 0:
                phases.append(Phase(f"scan:{index}"))
            else:
                phases.append(Phase(f"scan:{index}", host="resume"))
            phases.append(Phase(f"announce:{index}", host="drop"))
        return tuple(phases)
    if scene.name not in PHASES:
        raise ValueError(
            f"the {scene.name} scene has no native plan yet; "
            f"planned: {sorted(PLANNED_SCENES)}"
        )
    return PHASES[scene.name]


DESCRIPTOR_TARGET_KEYS = frozenset({"uuid", "cud_uuid", "cud_initial_hex", "cud_write"})
SUBSCRIPTION_KINDS = frozenset(
    {
        "subscription",
        "ccc-enable-reject",
        "ccc-disable-reject",
        "background",
        "disconnect",
        "descriptor-io",
    }
)
GATT_TARGET_KEYS: dict[str, frozenset[str]] = {
    "io": frozenset({"uuid", "write", "write_no_response"}),
    "link-facts": frozenset({"uuid", "write"}),
    "cancellation": frozenset({"uuid"}),
    "write-reject": frozenset({"uuid", "write"}),
    "recovery": frozenset({"uuid"}),
    "disconnect": frozenset({"uuid"}),
    "descriptor-io": DESCRIPTOR_TARGET_KEYS,
}

ONLY_FLAG = "--only"
TIER_FLAG = "--tier"
TIERS: tuple[str, ...] = ("quick", "smoke", "gate", "full")
QUICK_SCENES = frozenset({"io", "disconnect", "write-reject"})
SMOKE_SCENES = QUICK_SCENES | {"scan", "notification"}
SOAK_SCENES: frozenset[str] = frozenset({"recovery-ten"})
NO_PEER_SCENES: frozenset[str] = frozenset()

ORDER: tuple[str, ...] = (
    "scan",
    "notification",
    "indication",
    "background",
    "io",
    "link-facts",
    "disconnect",
    "descriptor-io",
    "inventory-adopt",
    "connect-failure",
    "cancel-connect",
    "auto-connect",
    "cancellation",
    "write-reject",
    "ccc-enable-reject",
    "ccc-disable-reject",
    "recovery",
    "recovery-ten",
)


class SceneSequenceError(RuntimeError):
    """The sequence could not even be started; no scene was admitted."""


def require_order(order: Sequence[str]) -> tuple[str, ...]:
    """Refuse an unknown or repeated scene before any evidence root exists."""
    names = tuple(order)
    unknown = [name for name in names if name not in SCENES]
    if unknown:
        raise ValueError(f"unknown managed scene: {unknown[0]}")
    if len(set(names)) != len(names):
        raise ValueError("a sequence names each managed scene once")
    return names


def select_order(order: Sequence[str], value: str | None) -> tuple[str, ...]:
    """The subset `--only` names, always in the sequence's own dependency order."""
    names = require_order(order)
    if value is None:
        return names
    requested = [name.strip() for name in value.split(",") if name.strip()]
    if not requested:
        raise SceneSequenceError(f"{ONLY_FLAG} needs at least one scene name")
    unknown = [name for name in requested if name not in names]
    if unknown:
        raise SceneSequenceError(
            f"{ONLY_FLAG} names scenes this platform does not run: {', '.join(unknown)}"
        )
    wanted = set(requested)
    return tuple(name for name in names if name in wanted)


def select_tier(order: Sequence[str], tier: str | None) -> tuple[str, ...]:
    """Preserve dependency order for every tier. No selection means the full run."""
    names = require_order(order)
    if tier is None or tier == "full":
        return names
    if tier in ("quick", "smoke"):
        selected = QUICK_SCENES if tier == "quick" else SMOKE_SCENES
        return tuple(name for name in names if name in selected)
    if tier == "gate":
        return tuple(name for name in names if name not in SOAK_SCENES)
    raise SceneSequenceError(
        f"{TIER_FLAG} must be one of {', '.join(TIERS)}, got {tier!r}"
    )


def scene_budget(
    scene: SceneEvidence, declared: float | None, *, preparation_seconds: float
) -> float | None:
    """The run budget one scene is handed: the caller's, raised to the scene's own floor."""
    if scene.min_seconds is None:
        return declared
    floor = scene.min_seconds + preparation_seconds
    return floor if declared is None else max(declared, floor)


def session_budget(
    order: Sequence[str],
    declared: float,
    *,
    preparation_seconds: float,
    max_total: float,
) -> float:
    """Whole-sequence candidate budget covering every selected scene's own floor."""
    names = require_order(order)
    total = 0.0
    for name in names:
        floor = scene_budget(
            SCENES[name], None, preparation_seconds=preparation_seconds
        )
        total += floor if floor is not None else max(preparation_seconds, 60.0)
    return min(max(declared, total), max_total)
