"""Unified 18-scene managed RF test kernel shared across all 4 quadrants (RN/Tauri x iOS/Android)."""

from __future__ import annotations

from tools.rf.android_session import (
    AndroidSceneSession,
    close_android_session,
    open_android_session,
    pace_android_scan_start,
)
from tools.rf.catalog import (
    GATE_ORDER,
    NO_PEER_SCENES,
    ONLY_FLAG,
    ORDER,
    SCENES,
    SOAK_SCENES,
    TIER_FLAG,
    TIERS,
    SceneEvidence,
    select_order,
    select_tier,
)
from tools.rf.ios_runner import (
    IosSceneSession,
    close_ios_session,
    open_ios_session,
)

__all__ = [
    "GATE_ORDER",
    "NO_PEER_SCENES",
    "ONLY_FLAG",
    "ORDER",
    "SCENES",
    "SOAK_SCENES",
    "TIERS",
    "TIER_FLAG",
    "AndroidSceneSession",
    "IosSceneSession",
    "SceneEvidence",
    "close_android_session",
    "close_ios_session",
    "open_android_session",
    "open_ios_session",
    "pace_android_scan_start",
    "select_order",
    "select_tier",
]
