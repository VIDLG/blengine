"""Unified single-protocol mobile RF scene catalog, APK checks, and sealed evidence verifier.

This module verifies APK images and seals and replays single-protocol `nrfix gatt` +
`nrfix inspect` evidence (`bundle.json` per scene, `session.json` per sequence). It
re-exports the scene vocabulary from `spec` and App renderers from `observations.facts`.

It never opens a device, acquires a lease, starts a fixture, or upgrades a pending gate.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import stat
import sys
import time
import zipfile
from collections.abc import Sequence
from pathlib import Path
from typing import Any

from tests.peripherals.nrf52840.fixture_profile import load_profile_view
from tests.peripherals.nrf52840.nrfix_controller import (
    FAULT_OUTCOME_CODE,  # noqa: F401 - re-exported for evidence consumers
    require_clean_close,
)
from tools.fixture_runtime import rf_runtime, runtime_identity
from tools.io import evidence_files, evidence_io
from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.rf import targets
from tools.rf.native_codec import PROFILES_DIR, checked_bytes, exact_match, hex_digest
from tools.rf.observations import faults
from tools.rf.observations.facts import (  # noqa: F401 - re-exported for evidence consumers
    GATT_VALUE_TEXT,
    SceneReadings,
    att_status_token,
    render_gatt_value,
)
from tools.rf.peer_hold import (
    _peer_hold_spec,
    require_fault_close,
    require_fault_trace,
    require_scene_generation,
)
from tools.rf.plans import plans
from tools.rf.receipt import (
    decode_projection,
    merge_phases,
    require_plan_receipt,
    require_same_json,
)
from tools.rf.spec import (  # noqa: F401 - canonical re-exports for RF callers
    AUTO_CONNECT_SCENE,
    BACKGROUND_SCENE,
    CANCEL_CONNECT_SCENE,
    CANCELLATION_SCENE,
    CCC_DISABLE_REJECT_SCENE,
    CCC_ENABLE_REJECT_SCENE,
    CONNECT_FAILURE_SCENE,
    DESCRIPTOR_IO_SCENE,
    DISCONNECT_SCENE,
    FAULT_KINDS,
    FAULT_SPECS,
    INDICATION_SCENE,
    INVENTORY_ADOPT_SCENE,
    IO_SCENE,
    LINK_FACTS_SCENE,
    MANAGED_PLATFORMS,
    MANAGED_SURFACES,
    NOTIFICATION_SCENE,
    ORDER,
    RECOVERY_SCENE,
    RECOVERY_TEN_SCENE,
    REJECT_ATT_RESULT,
    SCAN_SCENE,
    SCENES,
    TRACE,
    WRITE_REJECT_SCENE,
    SceneEvidence,
    SceneSequenceError,
    phases_for,
    recovery_trace,
    require_order,
    select_order,
    select_tier,
)
from tools.scenes import receipts
from tools.scenes.receipts import is_zero_shutdown_resources

SCOPE = "bleng-rf-mobile-scene-v2"
SESSION_SCOPE = "bleng-rf-mobile-session-v2"
IOS_SESSION_SCOPE = "ios-scene-session"
ANDROID_SESSION_SCOPE = "android-scene-session"
BUNDLE_SCHEMA_VERSION = 2
MAX_JSON_BYTES = 2 * 1024 * 1024
MAX_APK_BYTES = 512 * 1024 * 1024
MAX_APK_EXPANDED_BYTES = 1024 * 1024 * 1024
MAX_APK_ENTRIES = 50_000

TAURI_IOS_DRIVER_KIND = "tauri-ios-webview-in-process"
TAURI_ANDROID_DRIVER_KIND = "tauri-android-webview-in-process"
RN_INPROC_IOS_DRIVER_KIND = "rn-js-in-process-ios"
RN_INPROC_ANDROID_DRIVER_KIND = "rn-js-in-process-android"
FLUTTER_INPROC_IOS_DRIVER_KIND = "flutter-dart-in-process-ios"
FLUTTER_INPROC_ANDROID_DRIVER_KIND = "flutter-dart-in-process-android"

DRIVER_KINDS = (
    TAURI_IOS_DRIVER_KIND,
    TAURI_ANDROID_DRIVER_KIND,
    RN_INPROC_IOS_DRIVER_KIND,
    RN_INPROC_ANDROID_DRIVER_KIND,
    FLUTTER_INPROC_IOS_DRIVER_KIND,
    FLUTTER_INPROC_ANDROID_DRIVER_KIND,
)

DRIVER_KINDS_BY_TARGET: dict[tuple[str, str], frozenset[str]] = {
    ("rn", "ios"): frozenset({RN_INPROC_IOS_DRIVER_KIND}),
    ("rn", "android"): frozenset({RN_INPROC_ANDROID_DRIVER_KIND}),
    ("tauri", "ios"): frozenset({TAURI_IOS_DRIVER_KIND}),
    ("tauri", "android"): frozenset({TAURI_ANDROID_DRIVER_KIND}),
    ("flutter", "ios"): frozenset({FLUTTER_INPROC_IOS_DRIVER_KIND}),
    ("flutter", "android"): frozenset({FLUTTER_INPROC_ANDROID_DRIVER_KIND}),
}

RECEIPT_DRIVER_BY_TARGET: dict[tuple[str, str], str] = {
    ("rn", "ios"): receipts.REACT_NATIVE.driver_for("ios"),
    ("rn", "android"): receipts.REACT_NATIVE.driver_for("android"),
    ("tauri", "ios"): receipts.TAURI.driver_name,
    ("tauri", "android"): receipts.TAURI.driver_name,
    ("flutter", "ios"): receipts.FLUTTER.driver_for("ios"),
    ("flutter", "android"): receipts.FLUTTER.driver_for("android"),
}


class ScanEvidenceError(RuntimeError):
    """Raised when a sealed RF evidence bundle or candidate artifact fails verification."""


FORBIDDEN_IDENTITY_KEYS = frozenset(
    {"device", "serial", "probe_serial", "team", "udid"}
)
PHONE_RELEASE_KEYS = frozenset({"scope", "session_id", "status", "cleanup_errors"})


def _forbid_raw_identity_keys(value: Any, label: str) -> None:
    if isinstance(value, dict):
        for key, child in value.items():
            if key in FORBIDDEN_IDENTITY_KEYS:
                raise ScanEvidenceError(
                    f"{label} must not leak raw device identifier key {key!r}"
                )
            _forbid_raw_identity_keys(child, label)
    elif isinstance(value, list):
        for item in value:
            _forbid_raw_identity_keys(item, label)


def _require(condition: bool, message: str) -> None:
    if not condition:
        raise ScanEvidenceError(message)


# -- APK structural & native-image verification -------------------------------

REQUIRED_APK_NATIVE = ("libbleng_ffi.so", "libbleng_bridge.so")
REQUIRED_TAURI_APK_NATIVE = ("libbleng_tauri_lib.so",)
REQUIRED_FLUTTER_APK_NATIVE = ("libbleng_ffi.so", "libflutter.so")


def _inspect_apk_entries(path: Path, deadline: float) -> dict[str, int]:
    """Validate APK zip structure, bounds, and stability; return `{entry_path: size}`."""
    with evidence_io.open_stream(path, MAX_APK_BYTES) as raw:
        before = evidence_io.identity(os.fstat(raw.fileno()))
        count = evidence_files.zip_directory_bound(
            raw, max_entries=MAX_APK_ENTRIES, require=_require
        )
        files: dict[str, int] = {}
        names: set[str] = set()
        total = 0
        try:
            with zipfile.ZipFile(raw) as archive:
                entries = archive.infolist()
                _require(len(entries) == count, "bad APK directory count")
                for entry in entries:
                    evidence_io.check_deadline(deadline)
                    name = evidence_files.safe_name(
                        entry.filename[:-1] if entry.is_dir() else entry.filename,
                        require=_require,
                    )
                    _require(
                        entry.orig_filename == entry.filename and name not in names,
                        "duplicate/altered APK path",
                    )
                    names.add(name)
                    kind = stat.S_IFMT(entry.external_attr >> 16)
                    _require(
                        kind in (0, stat.S_IFDIR if entry.is_dir() else stat.S_IFREG)
                        and not entry.flag_bits & 1,
                        "linked/special/encrypted APK entry",
                    )
                    total += entry.file_size
                    _require(
                        0 <= entry.file_size <= MAX_APK_BYTES
                        and total <= MAX_APK_EXPANDED_BYTES,
                        "APK expanded size exceeds limit",
                    )
                    size = 0
                    with archive.open(entry) as stream:
                        while block := stream.read(evidence_io.CHUNK_BYTES):
                            evidence_io.check_deadline(deadline)
                            size += len(block)
                            _require(
                                size <= entry.file_size and size <= MAX_APK_BYTES,
                                "APK entry exceeds size limit",
                            )
                    _require(
                        size == entry.file_size and (not entry.is_dir() or size == 0),
                        "bad APK entry size",
                    )
                    if not entry.is_dir():
                        files[name] = size
        except (zipfile.BadZipFile, NotImplementedError, RuntimeError) as error:
            raise ScanEvidenceError(f"invalid APK: {error}") from error
        _require(
            before
            == evidence_io.identity(os.fstat(raw.fileno()))
            == evidence_io.identity(path.lstat()),
            "APK drift during inspection",
        )
    return files


def _require_apk_images(
    files: dict[str, int], required: tuple[str, ...], surface: str, deadline: float
) -> None:
    _require(
        any(
            size > 0 and re.fullmatch(r"classes(?:[1-9][0-9]*)?\.dex", name)
            for name, size in files.items()
        ),
        "missing/empty dex",
    )
    libraries = {name for name in files if re.fullmatch(r"lib/[^/]+/[^/]+\.so", name)}
    abis = {name.split("/")[1] for name in libraries}
    _require(bool(abis), f"missing {surface} BLEngine native images")
    for abi in abis:
        _require(
            all(files.get(f"lib/{abi}/{name}", 0) > 0 for name in required),
            f"missing/empty {surface} BLEngine native image for {abi}",
        )
    for library in libraries:
        name = Path(library).name
        _require(
            name in required
            or not any(tag in name.lower() for tag in ("blehub", "bleng")),
            f"unexpected/legacy native image in {surface} APK: {name}",
        )
    evidence_io.check_deadline(deadline)


def require_release_apk(path: Path, deadline: float) -> None:
    """Prove the RN APK carries the JS bundle, a dex and this project's one native image set."""
    files = _inspect_apk_entries(path, deadline)
    _require(
        files.get("assets/index.android.bundle", 0) > 0, "missing/empty bundled JS"
    )
    _require_apk_images(files, REQUIRED_APK_NATIVE, "RN", deadline)


def require_tauri_android_apk(path: Path, deadline: float) -> None:
    """Prove the Tauri APK carries its manifest, dex and `libbleng_tauri_lib.so`."""
    files = _inspect_apk_entries(path, deadline)
    _require(
        files.get("AndroidManifest.xml", 0) > 0, "missing/empty AndroidManifest.xml"
    )
    _require_apk_images(files, REQUIRED_TAURI_APK_NATIVE, "Tauri", deadline)


def require_flutter_android_apk(path: Path, deadline: float) -> None:
    """Prove the Flutter APK carries its manifest, dex, `libflutter.so`, and `libbleng_ffi.so`."""
    files = _inspect_apk_entries(path, deadline)
    _require(
        files.get("AndroidManifest.xml", 0) > 0, "missing/empty AndroidManifest.xml"
    )
    _require_apk_images(files, REQUIRED_FLUTTER_APK_NATIVE, "Flutter", deadline)


# -- Unified Single-Protocol Mobile RF Evidence Chain (v2) --------------------


def device_digest(raw_selector: str) -> str:
    """Hash a raw phone UDID / ADB serial so sealed evidence never leaks device identifiers."""
    if not isinstance(raw_selector, str) or not raw_selector.strip():
        raise ScanEvidenceError("device selector must be a non-empty string")
    return hashlib.sha256(
        b"bleng:device:v2\0" + raw_selector.strip().encode("utf-8")
    ).hexdigest()


def _non_empty_str(value: Any, label: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise ScanEvidenceError(f"{label} must be a non-empty string")
    return value


def _read_regular_json(path: Path, label: str) -> dict[str, Any]:
    if not path.is_file() or path.is_symlink():
        raise ScanEvidenceError(
            f"{label} is missing or not a regular file: {path.name}"
        )
    try:
        raw = evidence_io.read_small(path, MAX_JSON_BYTES)
        doc = evidence_io.strict_json(raw)
    except (OSError, UnicodeDecodeError, ValueError) as error:
        raise ScanEvidenceError(f"{label} is not valid strict JSON: {error}") from error
    if not isinstance(doc, dict):
        raise ScanEvidenceError(f"{label} root must be a JSON object")
    return doc


def _verify_idle_inspection(doc: Any, label: str) -> dict[str, Any]:
    if not isinstance(doc, dict):
        raise ScanEvidenceError(f"{label} inspection must be an object")
    try:
        require_clean_close(doc, label)
    except RuntimeError as error:
        raise ScanEvidenceError(str(error)) from error
    hex_digest(doc.get("image_sha256"), f"{label} image_sha256")
    hex_digest(doc.get("profile_sha256"), f"{label} profile_sha256")
    return doc


def require_fault_inspection(
    preflight: dict,
    inspection: dict,
    index: int,
    label: str,
) -> None:
    """The image, profile and handle table span leases; the generation advances per scene."""
    try:
        require_scene_generation(preflight, index, inspection.get("generation"))
        for key in ("handles", "image_sha256", "profile_sha256"):
            exact_match(inspection.get(key), preflight.get(key), f"{label}.{key}")
    except (RuntimeError, evidence_io.EvidenceError) as error:
        raise ScanEvidenceError(f"{label} inspection mismatch: {error}") from error


def _verify_fault_trace(
    scene: SceneEvidence,
    record: dict,
    fixture: dict,
    receipt: dict,
) -> None:
    hold = record.get("peer_hold")
    _require(isinstance(hold, dict), f"fault scene {scene.name} missing peer_hold")
    closing = fixture["closing_inspection"]
    advertising = fixture["advertising_event"]
    actions = fixture["host_actions"]
    _require(
        record.get("completed_handoffs") == [a["action"] for a in actions],
        "fault scene completed_handoffs mismatch",
    )

    # Replay the profile-derived declaration sealed on this run, never today's local profile.
    target = fixture.get("fault_target")
    _require(
        isinstance(target, dict) and isinstance(target.get("uuid"), str),
        "missing fault_target",
    )
    expected = FAULT_SPECS[scene.kind]
    operation, role, _ = expected
    if operation == "write":
        _require(isinstance(target.get("write"), str), "invalid fault_target write")
    if operation == "ccc":
        _require(isinstance(target.get("mode"), str), "invalid fault_target mode")
    try:
        require_fault_close(advertising, closing)
        _, requested, _ = _peer_hold_spec(scene.kind, target, target)
        require_fault_trace(
            hold,
            expected=expected,
            generation=advertising["generation"],
            persistent=fixture.get("persistent"),
            handles=closing.get("handles"),
            requested=requested,
            target_uuid=target["uuid"],
        )
    except (RuntimeError, ValueError) as error:
        raise ScanEvidenceError(f"fault scene {scene.name}: {error}") from error
    if operation == "write":
        inputs = [
            row
            for row in receipts.steps(receipt) or []
            if isinstance(row, dict)
            and isinstance(row.get("step"), dict)
            and row["step"].get("op") == "setText"
            and row["step"].get("id") == "gatt-write-value"
        ]
        _require(
            len(inputs) == 1
            and inputs[0].get("ok") is True
            and inputs[0]["step"].get("text") == target["write"]
            and isinstance(inputs[0].get("observed"), dict)
            and inputs[0]["observed"].get("value") == target["write"],
            "fault scene App write input mismatch",
        )

    for action in actions:
        _require(
            type(action.get("conn_id")) is int
            and action["conn_id"] == hold["connected"]["conn_id"],
            f"fault scene host_action {action['action']!r} conn_id mismatch",
        )
        if action["action"].startswith("hold-"):
            _require(
                action["seq"] == hold["seq"],
                f"fault scene host_action {action['action']!r} seq mismatch",
            )
        elif action["action"] == "publish":
            mode = "indicate" if target["mode"] == "indication" else "notify"
            _require(
                action.get("role") == role and action.get("mode") == mode,
                "fault scene publication target mismatch",
            )


def _replay_fault_app(
    scene: SceneEvidence,
    bundle: dict,
    record: dict,
    fixture: dict,
    merged: dict,
    phase_docs: dict[str, dict],
) -> None:
    # Neither an echoed step nor an unpinned plan.json defines the expected plan.
    # Never substitute the current slot by name for a different profile revision.
    path = next(
        (
            p
            for p in PROFILES_DIR.glob("*.json")
            if not p.is_symlink()
            and p.is_file()
            and sha256_file(p) == bundle["profile_sha256"]
        ),
        None,
    )
    if path is None:
        raise ScanEvidenceError(
            "fault scene requires the digest-matched frozen profile"
        )
    profile = load_profile_view(path, allow_historical=True)
    _require(
        profile.profile_id == bundle["profile_id"], "fault scene profile_id mismatch"
    )
    subscription, gatt, service_data, name = targets.derive_profile_targets(
        profile, scene
    )
    target = subscription or gatt
    assert target is not None
    require_same_json(
        fixture["fault_target"],
        {k: v for k, v in target.items() if k != "value"},
        "fault_target",
    )
    for action in fixture["host_actions"]:
        if action["action"] == "publish":
            _require(
                subscription is not None
                and action.get("value_hex") == subscription["value"],
                "fault scene publication payload mismatch",
            )

    local = plans(
        attach=True,
        scene=scene.name,
        expected_local_name=name,
        service_filter=profile.service_uuid,
        subscription=subscription,
        gatt=gatt,
    )
    phases = phases_for(scene)
    plan = merge_phases(phases, lambda phase: local[f"{scene.name}.{phase.name}"])
    receipt = merged["receipt"]
    require_plan_receipt(
        receipt,
        driver=record["driver"],
        run_id=bundle["run_id"],
        scene=scene.name,
        steps=plan.steps,
    )
    require_same_json(
        merged.get("projection"),
        decode_projection({"steps": plan.steps}, receipt),
        "fault scene projection",
    )
    # Only the verified raw rows may supply the phase views used by the live derivations.
    replayed = plan.split(merged)
    for phase, view in replayed.items():
        require_same_json(phase_docs[phase], view, f"fault phase {phase}")
    reads = SceneReadings(
        phases=replayed,
        first_phase=phases[0].name,
        expected_local_name=name,
        service_filter=profile.service_uuid,
        expected_service_data=service_data,
        expected_manufacturer_data=targets.advertising_manufacturer_data(profile),
    )
    require_same_json(
        faults.derive(scene.kind, reads, target),
        bundle["observations"],
        "fault observations",
    )


def publish_scene_bundle(
    scene_dir: Path,
    *,
    scene: SceneEvidence,
    run_id: str,
    surface: str,
    platform: str,
    driver_kind: str,
    app_id: str,
    app_sha256: str,
    device_sha256: str,
    profile_id: str,
    profile_sha256: str,
    observations: Sequence[str],
    fixture_document: dict[str, Any],
    driver_record_path: Path,
    session_id: str | None = None,
) -> dict[str, Any]:
    """Seal one single-protocol mobile RF scene directory into `bundle.json`."""
    _require(scene.name in SCENES, f"unknown scene {scene.name!r}")
    _require(surface in MANAGED_SURFACES, f"unsupported surface {surface!r}")
    _require(platform in MANAGED_PLATFORMS, f"unsupported platform {platform!r}")
    _require(
        driver_kind in DRIVER_KINDS_BY_TARGET[(surface, platform)],
        f"driver_kind {driver_kind!r} does not match {(surface, platform)!r}",
    )
    _non_empty_str(run_id, "run_id")
    _non_empty_str(app_id, "app_id")
    if session_id is not None:
        _non_empty_str(session_id, "session_id")
    hex_digest(app_sha256, "app_sha256")
    hex_digest(device_sha256, "device_sha256")
    hex_digest(profile_sha256, "profile_sha256")
    closing = _verify_idle_inspection(
        fixture_document.get("closing_inspection"), "fixture close"
    )
    _require(
        closing["profile_sha256"] == profile_sha256,
        "fixture closing profile_sha256 does not match bundle profile_sha256",
    )
    _require(
        list(observations) == list(scene.trace),
        f"observation trace mismatch for {scene.name}",
    )

    fixture_path = scene_dir / "fixture.json"
    publish_new_json(fixture_path, fixture_document)
    driver_rel = driver_record_path.relative_to(scene_dir).as_posix()
    bundle = {
        "schema_version": BUNDLE_SCHEMA_VERSION,
        "scope": SCOPE,
        "scene": scene.name,
        "rf": scene.rf,
        "run_id": run_id,
        "session_id": session_id,
        "surface": surface,
        "platform": platform,
        "driver_kind": driver_kind,
        "app_id": app_id,
        "app_sha256": app_sha256,
        "device_sha256": device_sha256,
        "profile_id": profile_id,
        "profile_sha256": profile_sha256,
        "observations": list(observations),
        "artifacts": {
            "driver_record": {
                "path": driver_rel,
                "sha256": sha256_file(driver_record_path),
            },
            "fixture": {
                "path": "fixture.json",
                "sha256": sha256_file(fixture_path),
            },
        },
        "verdict": "passed",
    }
    publish_new_json(scene_dir / "bundle.json", bundle)
    return bundle


def _verify_scene_bundle_detail(
    scene_dir: Path,
    *,
    expected_bundle_sha256: str | None = None,
) -> tuple[dict[str, Any], dict[str, Any]]:
    """Fail-closed offline verification of one sealed single-protocol scene directory."""
    if not scene_dir.is_dir() or scene_dir.is_symlink():
        raise ScanEvidenceError(f"scene bundle directory invalid: {scene_dir}")
    bundle_path = scene_dir / "bundle.json"
    if expected_bundle_sha256 is not None:
        raw_bundle = checked_bytes(
            bundle_path, expected_bundle_sha256, limit=MAX_JSON_BYTES
        )
        try:
            bundle = evidence_io.strict_json(raw_bundle)
        except (UnicodeDecodeError, ValueError) as error:
            raise ScanEvidenceError(f"bundle.json JSON invalid: {error}") from error
        _require(isinstance(bundle, dict), "bundle.json must be a JSON object")
    else:
        bundle = _read_regular_json(bundle_path, "bundle.json")
    _forbid_raw_identity_keys(bundle, "bundle.json")
    _require(
        type(bundle.get("schema_version")) is int
        and bundle.get("schema_version") == BUNDLE_SCHEMA_VERSION,
        "unsupported bundle schema_version",
    )
    _require(bundle.get("scope") == SCOPE, "unexpected scene bundle scope")
    _require(bundle.get("verdict") == "passed", "scene bundle did not pass")
    scene_name = bundle.get("scene")
    _require(
        isinstance(scene_name, str) and scene_name in SCENES,
        f"unknown scene in bundle: {scene_name!r}",
    )
    scene = SCENES[scene_name]
    _require(bundle.get("rf") == scene.rf, "scene rf marker mismatch")
    surface = bundle.get("surface")
    platform = bundle.get("platform")
    driver_kind = bundle.get("driver_kind")
    _require(surface in MANAGED_SURFACES, "invalid surface")
    _require(platform in MANAGED_PLATFORMS, "invalid platform")
    _require(
        isinstance(driver_kind, str)
        and driver_kind in DRIVER_KINDS_BY_TARGET[(surface, platform)],
        "driver_kind does not match surface/platform",
    )
    run_id = _non_empty_str(bundle.get("run_id"), "bundle run_id")
    app_id = _non_empty_str(bundle.get("app_id"), "bundle app_id")
    _non_empty_str(bundle.get("profile_id"), "bundle profile_id")
    if bundle.get("session_id") is not None:
        _non_empty_str(bundle.get("session_id"), "bundle session_id")
    hex_digest(bundle.get("app_sha256"), "app_sha256")
    hex_digest(bundle.get("device_sha256"), "device_sha256")
    profile_sha256 = hex_digest(bundle.get("profile_sha256"), "profile_sha256")
    _require(
        bundle.get("observations") == list(scene.trace),
        "bundle observations do not match canonical scene trace",
    )

    artifacts = bundle.get("artifacts")
    _require(
        isinstance(artifacts, dict)
        and set(artifacts.keys()) == {"driver_record", "fixture"},
        "invalid bundle artifacts map",
    )
    loaded: dict[str, dict[str, Any]] = {}
    for key in ("driver_record", "fixture"):
        entry = artifacts[key]
        _require(
            isinstance(entry, dict)
            and isinstance(entry.get("path"), str)
            and isinstance(entry.get("sha256"), str),
            f"invalid artifact descriptor: {key}",
        )
        rel = entry["path"]
        evidence_files.safe_name(rel, require=_require)
        target = scene_dir / rel
        if (
            target.resolve().parent != scene_dir.resolve()
            and scene_dir.resolve() not in target.resolve().parents
        ):
            raise ScanEvidenceError(f"artifact escapes scene directory: {rel}")
        raw = checked_bytes(target, entry["sha256"], limit=MAX_JSON_BYTES)
        try:
            doc = evidence_io.strict_json(raw)
        except (UnicodeDecodeError, ValueError) as error:
            raise ScanEvidenceError(f"{key} JSON invalid: {error}") from error
        _require(isinstance(doc, dict), f"{key} must be a JSON object")
        loaded[key] = doc

    driver_record = loaded["driver_record"]
    _forbid_raw_identity_keys(driver_record, "driver record")
    _require(
        driver_record.get("status") == "passed", "driver record status is not passed"
    )
    _require(
        driver_record.get("primary_error") is None,
        "driver record must not carry a primary_error",
    )
    _require(driver_record.get("plan") == scene.name, "driver record scene mismatch")
    _require(driver_record.get("run_id") == run_id, "driver run_id mismatch")
    _require(
        driver_record.get("kind") == driver_kind,
        "driver record kind mismatch",
    )
    _require(
        driver_record.get("session_id") == f"{driver_kind}:{run_id}",
        "driver record session_id mismatch",
    )
    _require(
        driver_record.get("app_id") == app_id,
        "driver app_id mismatch",
    )
    _require(
        "device" not in driver_record,
        "driver record must not leak raw device identifier",
    )
    _require(
        driver_record.get("device_sha256") == bundle["device_sha256"],
        "driver record device_sha256 mismatch",
    )
    app_hash_key = "app_tree_sha256" if platform == "ios" else "apk_sha256"
    _require(
        driver_record.get(app_hash_key) == bundle["app_sha256"],
        f"driver record {app_hash_key} mismatch",
    )
    scene_phases = phases_for(scene)
    expected_phases = [phase.name for phase in scene_phases]
    phases = driver_record.get("phases")
    _require(
        isinstance(phases, list)
        and len(phases) == len(expected_phases)
        and [phase.get("name") if isinstance(phase, dict) else None for phase in phases]
        == expected_phases
        and all(
            isinstance(phase, dict) and phase.get("status") == "passed"
            for phase in phases
        ),
        "driver record phases missing, mismatched, or not all passed",
    )
    expected_receipt_driver = RECEIPT_DRIVER_BY_TARGET[(surface, platform)]
    _require(
        driver_record.get("driver") == expected_receipt_driver,
        f"driver record receipt driver mismatch: expected {expected_receipt_driver!r}",
    )
    if surface == "tauri" or driver_record.get("resources") is not None:
        _require(
            is_zero_shutdown_resources(driver_record.get("resources")),
            f"{surface} driver record missing or nonzero shutdown resources",
        )
    driver_root = (scene_dir / artifacts["driver_record"]["path"]).parent
    scene_root_resolved = scene_dir.resolve()

    def _verify_pinned_driver_file(
        rel_name: Any, digest: Any, label: str
    ) -> dict[str, Any]:
        _require(
            isinstance(rel_name, str) and isinstance(digest, str),
            f"invalid pinned {label} descriptor",
        )
        evidence_files.safe_name(rel_name, require=_require)
        candidate = driver_root / rel_name
        if not candidate.resolve().is_relative_to(scene_root_resolved):
            raise ScanEvidenceError(f"{label} escapes scene directory: {rel_name}")
        raw = checked_bytes(candidate, digest, limit=MAX_JSON_BYTES)
        try:
            parsed = evidence_io.strict_json(raw)
        except (UnicodeDecodeError, ValueError) as error:
            raise ScanEvidenceError(f"{label} JSON invalid: {error}") from error
        _require(isinstance(parsed, dict), f"{label} must be a JSON object")
        _forbid_raw_identity_keys(parsed, label)
        return parsed

    scene_artifact = driver_record.get("scene_artifact")
    _require(
        isinstance(scene_artifact, dict),
        "driver record missing required scene_artifact",
    )
    scene_doc = _verify_pinned_driver_file(
        scene_artifact.get("path"),
        scene_artifact.get("sha256"),
        "driver scene artifact",
    )
    _require(
        scene_doc.get("status") == "passed",
        "driver scene artifact status must be 'passed'",
    )
    _require(
        scene_doc.get("failure") is None,
        "driver scene artifact must not carry a failure",
    )
    _require(
        scene_doc.get("run_id") == run_id,
        "driver scene artifact run_id mismatch",
    )
    _require(
        scene_doc.get("plan") == scene.name,
        "driver scene artifact plan mismatch",
    )
    if surface == "tauri" or scene_doc.get("resources") is not None:
        _require(
            is_zero_shutdown_resources(scene_doc.get("resources")),
            f"{surface} driver scene artifact missing or nonzero shutdown resources",
        )
    scene_receipt = scene_doc.get("receipt")
    _require(
        isinstance(scene_receipt, dict)
        and scene_receipt.get("driver") == expected_receipt_driver
        and scene_receipt.get("verdict") == "passed"
        and scene_receipt.get("failure") is None
        and scene_receipt.get("run_id") == run_id
        and scene_receipt.get("scene") == scene.name,
        "driver scene artifact missing passed matching receipt",
    )
    if surface == "tauri" or scene_receipt.get("resources") is not None:
        _require(
            is_zero_shutdown_resources(scene_receipt.get("resources")),
            f"{surface} scene receipt missing or nonzero shutdown resources",
        )
    seen_phase_results: set[str] = {str(scene_artifact.get("path"))}
    seen_phase_receipts: set[str] = set()
    fault_phases: dict[str, dict] = {}
    for phase in phases:
        _require(
            "result_sha256" in phase and phase.get("result") is not None,
            f"phase {phase.get('name')!r} missing pinned result artifact",
        )
        phase_result_rel = phase.get("result")
        _require(
            isinstance(phase_result_rel, str)
            and phase_result_rel not in seen_phase_results,
            f"phase {phase.get('name')!r} duplicates result artifact {phase_result_rel!r}",
        )
        seen_phase_results.add(phase_result_rel)
        phase_doc = _verify_pinned_driver_file(
            phase_result_rel,
            phase.get("result_sha256"),
            f"phase result {phase.get('name')!r}",
        )
        _require(
            phase_doc.get("status") == "passed",
            f"phase result {phase.get('name')!r} status must be 'passed'",
        )
        _require(
            phase_doc.get("failure") is None,
            f"phase result {phase.get('name')!r} must not carry a failure",
        )
        _require(
            phase_doc.get("run_id") == run_id,
            f"phase result {phase.get('name')!r} run_id mismatch",
        )
        _require(
            phase_doc.get("plan") == scene.name,
            f"phase result {phase.get('name')!r} plan mismatch",
        )
        if surface == "tauri" or phase_doc.get("resources") is not None:
            _require(
                is_zero_shutdown_resources(phase_doc.get("resources")),
                f"{surface} phase result {phase.get('name')!r} missing or nonzero shutdown resources",
            )
        _require(
            "receipt_sha256" in phase and phase.get("receipt") is not None,
            f"phase {phase.get('name')!r} missing pinned receipt artifact",
        )
        phase_receipt_rel = phase.get("receipt")
        _require(
            isinstance(phase_receipt_rel, str)
            and phase_receipt_rel not in seen_phase_receipts,
            f"phase {phase.get('name')!r} duplicates receipt artifact {phase_receipt_rel!r}",
        )
        seen_phase_receipts.add(phase_receipt_rel)
        receipt_doc = _verify_pinned_driver_file(
            phase_receipt_rel,
            phase.get("receipt_sha256"),
            f"phase receipt {phase.get('name')!r}",
        )
        _require(
            receipt_doc.get("driver") == expected_receipt_driver,
            f"phase receipt {phase.get('name')!r} driver mismatch",
        )
        _require(
            receipt_doc.get("verdict") == "passed",
            f"phase receipt {phase.get('name')!r} verdict must be 'passed'",
        )
        _require(
            receipt_doc.get("failure") is None,
            f"phase receipt {phase.get('name')!r} must not carry a failure",
        )
        _require(
            receipt_doc.get("run_id") == run_id,
            f"phase receipt {phase.get('name')!r} run_id mismatch",
        )
        _require(
            receipt_doc.get("scene") == scene.name,
            f"phase receipt {phase.get('name')!r} scene mismatch",
        )
        try:
            exact_match(phase_doc.get("receipt"), receipt_doc)
        except evidence_io.EvidenceError as error:
            raise ScanEvidenceError(
                f"phase result {phase.get('name')!r} embedded receipt disagrees with pinned receipt: {error}"
            ) from error
        if scene.kind in FAULT_KINDS:
            fault_phases[phase["name"]] = phase_doc
        if surface == "tauri" or receipt_doc.get("resources") is not None:
            _require(
                is_zero_shutdown_resources(receipt_doc.get("resources")),
                f"{surface} phase receipt {phase.get('name')!r} missing or nonzero shutdown resources",
            )

    fixture_doc = loaded["fixture"]
    _forbid_raw_identity_keys(fixture_doc, "fixture record")
    _require(
        fixture_doc.get("protocol") == "nrfix-gatt-v1",
        "fixture record must declare single-protocol nrfix-gatt-v1",
    )
    _require(fixture_doc.get("scene") == scene.name, "fixture record scene mismatch")
    _require(fixture_doc.get("run_id") == run_id, "fixture record run_id mismatch")
    adv_event = fixture_doc.get("advertising_event")
    _require(
        isinstance(adv_event, dict) and adv_event.get("event") == "advertising",
        "fixture record missing valid advertising_event",
    )
    closing = _verify_idle_inspection(
        fixture_doc.get("closing_inspection"), "fixture close"
    )
    _require(
        closing["profile_sha256"] == profile_sha256,
        "fixture closing profile_sha256 does not match bundle profile_sha256",
    )
    expected_host_actions = [
        phase.host for phase in scene_phases if phase.host is not None
    ]
    host_actions = fixture_doc.get("host_actions")
    _require(
        isinstance(host_actions, list)
        and [
            action.get("action") if isinstance(action, dict) else None
            for action in host_actions
        ]
        == expected_host_actions,
        f"scene {scene.name} fixture host_actions mismatch",
    )
    for action_entry in host_actions:
        name = action_entry["action"]
        if isinstance(name, str) and name.startswith("hold-"):
            _require(
                type(action_entry.get("seq")) is int and action_entry["seq"] > 0,
                f"scene {scene.name} host_action {name!r} missing positive seq",
            )
        else:
            event_payload = action_entry.get("event")
            _require(
                isinstance(event_payload, dict)
                and isinstance(event_payload.get("event"), str)
                and bool(event_payload["event"])
                and event_payload["event"] not in {"error", "finished"},
                f"scene {scene.name} host_action {name!r} missing valid wire event proof",
            )
            ev_kind = event_payload["event"]
            if name == "publish":
                _require(
                    ev_kind == "ack" and event_payload.get("op") == "publish",
                    f"scene {scene.name} host_action 'publish' requires ack/publish wire proof",
                )
            elif name == "drop":
                _require(
                    ev_kind == "peer-disconnected",
                    f"scene {scene.name} host_action 'drop' requires peer-disconnected wire proof",
                )
            elif name == "withdraw":
                _require(
                    ev_kind == "advertising-updated",
                    f"scene {scene.name} host_action 'withdraw' requires advertising-updated wire proof",
                )
            elif name == "resume":
                _require(
                    ev_kind == "advertising-updated"
                    or (
                        ev_kind == "state"
                        and type(event_payload.get("mode")) is int
                        and event_payload["mode"] == 1
                        and type(event_payload.get("active_connections")) is int
                        and event_payload["active_connections"] == 0
                    ),
                    f"scene {scene.name} host_action 'resume' requires advertising-updated or idle-advertising state wire proof",
                )
    if scene.kind in FAULT_KINDS:
        _require(
            fixture_doc.get("session_id") == bundle.get("session_id")
            and bundle.get("session_id") is not None,
            "fault scene fixture session_id mismatch",
        )
        _verify_fault_trace(scene, driver_record, fixture_doc, scene_receipt)
        try:
            _replay_fault_app(
                scene, bundle, driver_record, fixture_doc, scene_doc, fault_phases
            )
        except (
            RuntimeError,
            ValueError,
            KeyError,
            TypeError,
            AttributeError,
            IndexError,
        ) as error:
            raise ScanEvidenceError(
                f"fault scene {scene.name} App evidence: {error}"
            ) from error
    return bundle, fixture_doc


def verify_scene_bundle(scene_dir: Path) -> dict[str, Any]:
    """Fail-closed offline verification of one sealed single-protocol scene directory."""
    bundle, _ = _verify_scene_bundle_detail(scene_dir)
    return bundle


def publish_session_bundle(
    session_dir: Path,
    *,
    session_id: str,
    surface: str,
    platform: str,
    app_id: str,
    app_sha256: str,
    device_sha256: str,
    order: Sequence[str],
    selection: dict[str, Any],
    preflight_inspection: dict[str, Any],
    postflight_inspection: dict[str, Any],
    children: Sequence[dict[str, Any]],
    phone_release: dict[str, Any],
) -> dict[str, Any]:
    """Seal a batched single-protocol mobile RF sequence into `session.json`."""
    _require(surface in MANAGED_SURFACES, f"unsupported surface {surface!r}")
    _require(platform in MANAGED_PLATFORMS, f"unsupported platform {platform!r}")
    hex_digest(app_sha256, "app_sha256")
    hex_digest(device_sha256, "device_sha256")
    _verify_idle_inspection(preflight_inspection, "preflight inspect")
    _verify_idle_inspection(postflight_inspection, "postflight inspect")
    _require(
        phone_release.get("status") == "released",
        "phone session was not cleanly released",
    )
    redacted_phone_release = {
        "scope": phone_release.get("scope"),
        "session_id": phone_release.get("session_id"),
        "status": phone_release.get("status"),
        "cleanup_errors": list(phone_release.get("cleanup_errors", ())),
    }
    document = {
        "schema_version": BUNDLE_SCHEMA_VERSION,
        "scope": SESSION_SCOPE,
        "session_id": session_id,
        "surface": surface,
        "platform": platform,
        "app_id": app_id,
        "app_sha256": app_sha256,
        "device_sha256": device_sha256,
        "order": list(order),
        "selection": selection,
        "preflight_inspection": preflight_inspection,
        "postflight_inspection": postflight_inspection,
        "phone_release": redacted_phone_release,
        "children": list(children),
        "verdict": "passed",
    }
    publish_new_json(session_dir / "session.json", document)
    return document


def verify_session_bundle(session_dir: Path) -> dict[str, Any]:
    """Fail-closed offline verification of a batched mobile RF `session.json` and all children."""
    if not session_dir.is_dir() or session_dir.is_symlink():
        raise ScanEvidenceError(f"session directory invalid: {session_dir}")
    doc = _read_regular_json(session_dir / "session.json", "session.json")
    _forbid_raw_identity_keys(doc, "session.json")
    _require(
        type(doc.get("schema_version")) is int
        and doc.get("schema_version") == BUNDLE_SCHEMA_VERSION,
        "unsupported session schema_version",
    )
    _require(doc.get("scope") == SESSION_SCOPE, "unexpected session scope")
    _require(doc.get("verdict") == "passed", "session did not pass")
    _require(doc.get("surface") in MANAGED_SURFACES, "invalid surface")
    platform = doc.get("platform")
    _require(platform in MANAGED_PLATFORMS, "invalid platform")
    session_id = _non_empty_str(doc.get("session_id"), "session_id")
    _non_empty_str(doc.get("app_id"), "session app_id")
    hex_digest(doc.get("app_sha256"), "app_sha256")
    hex_digest(doc.get("device_sha256"), "device_sha256")
    pre = _verify_idle_inspection(doc.get("preflight_inspection"), "preflight inspect")
    post = _verify_idle_inspection(
        doc.get("postflight_inspection"), "postflight inspect"
    )
    exact_match(pre["image_sha256"], post["image_sha256"])
    exact_match(pre["profile_sha256"], post["profile_sha256"])
    expected_phone_scope = (
        IOS_SESSION_SCOPE if platform == "ios" else ANDROID_SESSION_SCOPE
    )
    phone = doc.get("phone_release")
    _require(
        isinstance(phone, dict)
        and set(phone.keys()) == PHONE_RELEASE_KEYS
        and phone.get("status") == "released"
        and phone.get("session_id") == session_id
        and phone.get("scope") == expected_phone_scope
        and phone.get("cleanup_errors") == [],
        "session phone release proof is not cleanly released for this session",
    )
    order = doc.get("order")
    children = doc.get("children")
    _require(
        isinstance(order, list)
        and isinstance(children, list)
        and len(order) > 0
        and len(order) == len(children),
        "session order/children mismatch",
    )
    _require(
        all(isinstance(name, str) and name in SCENES for name in order),
        "session order contains unknown scene",
    )
    _require(len(set(order)) == len(order), "duplicate scene in session order")
    try:
        require_order(order)
    except ValueError as error:
        raise ScanEvidenceError(f"invalid session scene order: {error}") from error
    selection = doc.get("selection")
    _require(isinstance(selection, dict), "session selection must be an object")
    sel_scene = selection.get("scene")
    sel_tier = selection.get("tier")
    sel_only = selection.get("only")
    for sel_name, sel_value in (
        ("scene", sel_scene),
        ("tier", sel_tier),
        ("only", sel_only),
    ):
        _require(
            sel_value is None or isinstance(sel_value, str),
            f"session selection {sel_name} must be a string or null",
        )
    if sel_scene is not None:
        _require(
            sel_tier is None and sel_only is None and order == [sel_scene],
            "session order does not match single-scene selection",
        )
    else:
        try:
            expected_order = list(select_order(select_tier(ORDER, sel_tier), sel_only))
        except (ValueError, SceneSequenceError) as error:
            raise ScanEvidenceError(f"invalid session selection: {error}") from error
        _require(
            order == expected_order,
            "session order does not match declared selection",
        )
    seen_run_ids: set[str] = set()
    seen_paths: set[str] = set()
    if any(SCENES[name].kind in FAULT_KINDS for name in order):
        require_fault_inspection(pre, post, len(order) - 1, "postflight")
    for index, (expected_scene, child) in enumerate(zip(order, children, strict=True)):
        _require(isinstance(child, dict), "child entry must be an object")
        _require(child.get("scene") == expected_scene, "child scene order mismatch")
        rel = child.get("path")
        pin = child.get("bundle_sha256")
        _require(isinstance(rel, str) and isinstance(pin, str), "invalid child pointer")
        evidence_files.safe_name(rel, require=_require)
        _require(rel not in seen_paths, f"duplicate child path in session: {rel}")
        seen_paths.add(rel)
        child_dir = session_dir / rel
        # Guard every intermediate path component against symlink traversal out of session_dir.
        walk = session_dir
        for part in Path(rel).parts:
            walk = walk / part
            _require(
                not walk.is_symlink(),
                f"session child path traverses symlink: {rel}",
            )
        _require(
            child_dir.resolve().is_relative_to(session_dir.resolve()),
            f"session child path escapes session directory: {rel}",
        )
        verified, child_fixture = _verify_scene_bundle_detail(
            child_dir, expected_bundle_sha256=pin
        )
        child_closing = _verify_idle_inspection(
            child_fixture.get("closing_inspection"), "child fixture close"
        )
        if SCENES[verified["scene"]].kind in FAULT_KINDS:
            require_fault_inspection(pre, child_closing, index, expected_scene)
        else:
            exact_match(child_closing["image_sha256"], pre["image_sha256"])
            exact_match(child_closing["profile_sha256"], pre["profile_sha256"])
        _require(verified["scene"] == expected_scene, "child bundle scene mismatch")
        _require(verified["surface"] == doc["surface"], "child surface mismatch")
        _require(verified["platform"] == platform, "child platform mismatch")
        _require(verified["app_id"] == doc["app_id"], "child app_id mismatch")
        _require(
            verified["app_sha256"] == doc["app_sha256"], "child app_sha256 mismatch"
        )
        _require(
            verified["device_sha256"] == doc["device_sha256"],
            "child device_sha256 mismatch",
        )
        _require(verified.get("session_id") == session_id, "child session_id mismatch")
        run_id = _non_empty_str(verified.get("run_id"), "child run_id")
        _require(child.get("run_id") == run_id, "child entry run_id mismatch")
        _require(child.get("verdict") == "passed", "child entry verdict is not passed")
        _require(run_id not in seen_run_ids, "duplicate child run_id in session")
        seen_run_ids.add(run_id)
    return doc


def verify_path(target: Path) -> dict[str, Any]:
    """Verify either a batched `session.json` directory or a single `bundle.json` directory."""
    if target.is_symlink():
        raise ScanEvidenceError(f"evidence target must not be a symlink: {target}")
    has_session = os.path.lexists(target / "session.json")
    has_bundle = os.path.lexists(target / "bundle.json")
    if has_session and has_bundle:
        raise ScanEvidenceError(
            f"evidence directory must not contain both session.json and bundle.json: {target}"
        )
    if has_session:
        return verify_session_bundle(target)
    if has_bundle:
        return verify_scene_bundle(target)
    raise ScanEvidenceError(f"no session.json or bundle.json found under {target}")


def verified_summary(document: dict[str, Any]) -> dict[str, Any]:
    """Expose only vocabulary verified against this checkout, never raw device or app data."""
    session = document.get("scope") == SESSION_SCOPE
    order = document["order"] if session else [document["scene"]]
    _require(
        document.get("verdict") == "passed"
        and document["surface"] in MANAGED_SURFACES
        and document["platform"] in MANAGED_PLATFORMS
        and isinstance(order, list)
        and bool(order)
        and all(name in SCENES for name in order),
        "invalid evidence summary",
    )
    return {
        "kind": "session" if session else "scene",
        "surface": document["surface"],
        "platform": document["platform"],
        "scenes": order,
        "bundleVerified": True,
        "hostGate": "not_assessed",
    }


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="python -m tools.rf.evidence",
        description="Offline fail-closed verification of single-protocol mobile RF evidence.",
    )
    parser.add_argument(
        "--summary-json",
        action="store_true",
        help="Return the verified target and scene names only.",
    )
    parser.add_argument("target", type=Path, help="Scene bundle or session directory.")
    args = parser.parse_args(argv)
    try:
        with rf_runtime():
            runtime_identity()
            started = time.monotonic()
            if args.target.is_symlink():
                raise ScanEvidenceError(
                    f"evidence target must not be a symlink: {args.target}"
                )
            if args.summary_json:
                evidence_io.no_links(args.target.absolute())
            result = verify_path(args.target.resolve())
            if args.summary_json:
                print(json.dumps(verified_summary(result)))
                return 0
            elapsed = time.monotonic() - started
    except (OSError, ValueError, ScanEvidenceError, RuntimeError) as error:
        print(f"evidence=failed error={error}", file=sys.stderr)
        return 2
    kind = "session" if result.get("scope") == SESSION_SCOPE else "scene"
    print(
        f"evidence=passed kind={kind} surface={result['surface']} "
        f"platform={result['platform']} elapsed={elapsed:.3f}s"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
