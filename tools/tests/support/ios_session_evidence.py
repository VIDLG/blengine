"""Synthetic iOS release evidence shared by session and scene tests."""

from __future__ import annotations

import json
from pathlib import Path

from tools.platform.ios.app_artifact import fingerprint
from tools.platform.ios.radio_lease import SCAN_OBSERVATION_SCOPE
from tools.rf import evidence

SESSION_ID = "11111111-2222-4333-8444-555555555555"


def write_json(path: Path, value: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value), encoding="utf-8")


def write_ios_release(session: Path, device: str, app_id: str) -> dict:
    write_json(
        session / "phone.json",
        {
            "platform": "ios",
            "run_id": session.name,
            "device": device,
            "scope": SCAN_OBSERVATION_SCOPE,
            "status": "released",
            "primary_error": None,
            "cleanup_errors": [],
        },
    )
    release = {
        "schema_version": 1,
        "scope": evidence.IOS_SESSION_SCOPE,
        "session_id": session.name,
        "device": device,
        "app_id": app_id,
        "app_tree_sha256": fingerprint(session / "candidate.app"),
        "status": "released",
        "cleanup_errors": [],
        "phone": {"path": str(session / "phone.json"), "status": "released"},
    }
    write_json(session / "session.json", release)
    write_json(
        session / "candidate/finalization/result.json",
        {
            "scope": "formal-ios-candidate-finalization",
            "run_id": session.name,
            "action": "terminate",
            "released_retained_app": True,
            "identity": {
                "device": device,
                "run_id": session.name,
                "bundle_id": app_id,
                "pid": 4321,
            },
            "status": "passed",
            "error": None,
        },
    )
    return release
