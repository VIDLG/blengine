"""Canonical 18-scene RF catalog, tiers (`smoke` = 5, `gate` = 17, `full` = 18), and target derivation."""

from __future__ import annotations

from tools.rf.evidence import SCENES, SceneEvidence
from tools.rf.sequence import (
    NO_PEER_SCENES,
    ONLY_FLAG,
    ORDER,
    SOAK_SCENES,
    TIER_FLAG,
    TIERS,
    select_order,
    select_tier,
)

GATE_ORDER: tuple[str, ...] = tuple(name for name in ORDER if name not in SOAK_SCENES)

__all__ = [
    "GATE_ORDER",
    "NO_PEER_SCENES",
    "ONLY_FLAG",
    "ORDER",
    "SCENES",
    "SOAK_SCENES",
    "TIERS",
    "TIER_FLAG",
    "SceneEvidence",
    "select_order",
    "select_tier",
]
