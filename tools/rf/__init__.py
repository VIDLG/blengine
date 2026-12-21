"""Managed RF entry points. Keep SDK imports behind command admission."""

from __future__ import annotations

from importlib import import_module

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


def __getattr__(name: str):
    if name not in __all__:
        raise AttributeError(name)
    if name in {"IosSceneSession", "open_ios_session", "close_ios_session"}:
        module = "ios_runner"
    elif name in {
        "AndroidSceneSession",
        "open_android_session",
        "close_android_session",
        "pace_android_scan_start",
    }:
        module = "android_session"
    else:
        module = "catalog"
    return getattr(import_module(f".{module}", __name__), name)
