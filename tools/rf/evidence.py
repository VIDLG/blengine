"""Unified single-protocol mobile RF scene catalog, APK checks, and sealed evidence verifier.

This module owns two responsibilities:
1. The canonical 18-scene managed mobile RF vocabulary (`SceneEvidence`, `SCENES`,
   `FAULT_KINDS`, `render_gatt_value`, `att_status_token`, `recovery_trace`, APK image
   verification).
2. Sealing and offline fail-closed verification of single-protocol `nrfix gatt` + `nrfix inspect`
   mobile RF evidence bundles (`bundle.json` per scene, `session.json` per batched sequence).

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
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from tests.peripherals.nrf52840.nrfix_controller import (
    FAULT_OUTCOME_CODE,
    require_clean_close,
)
from tools.fixture_runtime import rf_runtime, runtime_identity
from tools.io import evidence_files, evidence_io
from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.rf.native_codec import checked_bytes, exact_match, hex_digest

SCOPE = "bleng-rf-mobile-scene-v2"
SESSION_SCOPE = "bleng-rf-mobile-session-v2"
IOS_SESSION_SCOPE = "ios-scene-session"
ANDROID_SESSION_SCOPE = "android-scene-session"
BUNDLE_SCHEMA_VERSION = 2
MAX_SECONDS = 120
MAX_JSON_BYTES = 2 * 1024 * 1024
MAX_APK_BYTES = 512 * 1024 * 1024
MAX_APK_EXPANDED_BYTES = 1024 * 1024 * 1024
MAX_APK_ENTRIES = 50_000

MANAGED_PLATFORMS = ("android", "ios")
MANAGED_SURFACES = ("rn", "tauri", "flutter")

IOS_NATIVE_DRIVER_KIND = "ios-xctest-in-process"
ANDROID_NATIVE_DRIVER_KIND = "android-uiautomator-in-process"
TAURI_IOS_DRIVER_KIND = "tauri-ios-webview-in-process"
TAURI_ANDROID_DRIVER_KIND = "tauri-android-webview-in-process"
RN_INPROC_IOS_DRIVER_KIND = "rn-js-in-process-ios"
RN_INPROC_ANDROID_DRIVER_KIND = "rn-js-in-process-android"
FLUTTER_INPROC_IOS_DRIVER_KIND = "flutter-dart-in-process-ios"
FLUTTER_INPROC_ANDROID_DRIVER_KIND = "flutter-dart-in-process-android"

DRIVER_KINDS = (
    IOS_NATIVE_DRIVER_KIND,
    ANDROID_NATIVE_DRIVER_KIND,
    TAURI_IOS_DRIVER_KIND,
    TAURI_ANDROID_DRIVER_KIND,
    RN_INPROC_IOS_DRIVER_KIND,
    RN_INPROC_ANDROID_DRIVER_KIND,
    FLUTTER_INPROC_IOS_DRIVER_KIND,
    FLUTTER_INPROC_ANDROID_DRIVER_KIND,
)


class ScanEvidenceError(RuntimeError):
    """Raised when a sealed RF evidence bundle or candidate artifact fails verification."""


def _require(condition: bool, message: str) -> None:
    if not condition:
        raise ScanEvidenceError(message)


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

    def scope(self, platform: str) -> str:
        """The outer producer scope for one platform's managed lane."""
        if platform not in MANAGED_PLATFORMS:
            raise ValueError(f"unknown managed platform {platform!r}")
        return f"formal-{platform}-managed-{self.name}"

    @property
    def inner_scope(self) -> str:
        """The prepared run's own scope; platform-agnostic because the run is shared."""
        return f"formal-rn-prepared-{self.name}"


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

GATT_VALUE_TEXT = re.compile(
    r"[0-9]{1,3} bytes \[(?:[0-9a-f]{2}(?: [0-9a-f]{2})*(?: …)?)?\]"
)


def render_gatt_value(payload: bytes) -> str:
    """The App's own rendering of one byte payload, matching `binary()` in JS/Dart/Rust."""
    shown = " ".join(f"{byte:02x}" for byte in payload[:16])
    suffix = " …" if len(payload) > 16 else ""
    return f"{len(payload)} bytes [{shown}{suffix}]"


_ATT_IDENTITY = re.compile(r"[A-Za-z]+/([^/\s]+)")
_ATT_MARKER = re.compile(r"\[([^/\]\s:]+)/([^\]\s:]+)")


def att_status_token(text: str) -> str | None:
    """The platform status one failure rendering carries, or None if it carries none."""
    identity = _ATT_IDENTITY.fullmatch(text)
    if identity is not None:
        return identity[1]
    marker = _ATT_MARKER.search(text)
    return marker[2] if marker is not None else None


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
FAULT_KINDS = frozenset(
    scene.kind
    for scene in (
        CANCELLATION_SCENE,
        WRITE_REJECT_SCENE,
        CCC_ENABLE_REJECT_SCENE,
        CCC_DISABLE_REJECT_SCENE,
    )
)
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


def _read_regular_json(path: Path, label: str) -> dict[str, Any]:
    if not path.is_file() or path.is_symlink():
        raise ScanEvidenceError(
            f"{label} is missing or not a regular file: {path.name}"
        )
    raw = path.read_bytes()
    if len(raw) > MAX_JSON_BYTES:
        raise ScanEvidenceError(f"{label} exceeds size bound")
    try:
        doc = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, ValueError) as error:
        raise ScanEvidenceError(f"{label} is not valid JSON: {error}") from error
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
    return doc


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
    _require(driver_kind in DRIVER_KINDS, f"unsupported driver_kind {driver_kind!r}")
    hex_digest(app_sha256, "app_sha256")
    hex_digest(device_sha256, "device_sha256")
    hex_digest(profile_sha256, "profile_sha256")
    _verify_idle_inspection(fixture_document.get("closing_inspection"), "fixture close")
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


def verify_scene_bundle(scene_dir: Path) -> dict[str, Any]:
    """Fail-closed offline verification of one sealed single-protocol scene directory."""
    if not scene_dir.is_dir() or scene_dir.is_symlink():
        raise ScanEvidenceError(f"scene bundle directory invalid: {scene_dir}")
    bundle = _read_regular_json(scene_dir / "bundle.json", "bundle.json")
    _require(
        bundle.get("schema_version") == BUNDLE_SCHEMA_VERSION,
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
    _require(bundle.get("surface") in MANAGED_SURFACES, "invalid surface")
    _require(bundle.get("platform") in MANAGED_PLATFORMS, "invalid platform")
    _require(bundle.get("driver_kind") in DRIVER_KINDS, "invalid driver_kind")
    hex_digest(bundle.get("app_sha256"), "app_sha256")
    hex_digest(bundle.get("device_sha256"), "device_sha256")
    hex_digest(bundle.get("profile_sha256"), "profile_sha256")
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
        raw = checked_bytes(target, entry["sha256"])
        try:
            doc = json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, ValueError) as error:
            raise ScanEvidenceError(f"{key} JSON invalid: {error}") from error
        _require(isinstance(doc, dict), f"{key} must be a JSON object")
        loaded[key] = doc

    driver_record = loaded["driver_record"]
    _require(
        driver_record.get("status") == "passed", "driver record status is not passed"
    )
    _require(driver_record.get("plan") == scene.name, "driver record scene mismatch")
    _require(
        driver_record.get("run_id") == bundle.get("run_id"), "driver run_id mismatch"
    )
    _require(
        driver_record.get("kind") == bundle.get("driver_kind"),
        "driver record kind mismatch",
    )
    _require(
        driver_record.get("app_id") == bundle.get("app_id"), "driver app_id mismatch"
    )

    fixture_doc = loaded["fixture"]
    _require(
        fixture_doc.get("protocol") == "nrfix-gatt-v1",
        "fixture record must declare single-protocol nrfix-gatt-v1",
    )
    _verify_idle_inspection(fixture_doc.get("closing_inspection"), "fixture close")
    if scene.kind in FAULT_KINDS:
        hold = driver_record.get("peer_hold")
        _require(isinstance(hold, dict), f"fault scene {scene.name} missing peer_hold")
        terminal = hold.get("terminal")
        _require(
            isinstance(terminal, dict) and terminal.get("event") == "fault-completed",
            f"fault scene {scene.name} missing fault-completed terminal event",
        )
        expected_decision = "commit" if scene.kind == "cancellation" else "reject"
        expected_code = FAULT_OUTCOME_CODE[expected_decision]
        _require(
            terminal.get("outcome") == expected_code,
            f"fault scene {scene.name} terminal outcome mismatch",
        )
        if expected_decision == "reject":
            _require(
                terminal.get("att_code") == 0x0E,
                f"fault scene {scene.name} terminal att_code mismatch",
            )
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
    _require(
        doc.get("schema_version") == BUNDLE_SCHEMA_VERSION,
        "unsupported session schema_version",
    )
    _require(doc.get("scope") == SESSION_SCOPE, "unexpected session scope")
    _require(doc.get("verdict") == "passed", "session did not pass")
    _require(doc.get("surface") in MANAGED_SURFACES, "invalid surface")
    _require(doc.get("platform") in MANAGED_PLATFORMS, "invalid platform")
    hex_digest(doc.get("app_sha256"), "app_sha256")
    hex_digest(doc.get("device_sha256"), "device_sha256")
    pre = _verify_idle_inspection(doc.get("preflight_inspection"), "preflight inspect")
    post = _verify_idle_inspection(
        doc.get("postflight_inspection"), "postflight inspect"
    )
    for field in ("image_sha256", "profile_sha256"):
        if field in pre or field in post:
            exact_match(pre.get(field), post.get(field))
    phone = doc.get("phone_release")
    _require(
        isinstance(phone, dict) and phone.get("status") == "released",
        "session phone release proof is not released",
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
    seen_run_ids: set[str] = set()
    for expected_scene, child in zip(order, children, strict=True):
        _require(isinstance(child, dict), "child entry must be an object")
        _require(child.get("scene") == expected_scene, "child scene order mismatch")
        rel = child.get("path")
        pin = child.get("bundle_sha256")
        _require(isinstance(rel, str) and isinstance(pin, str), "invalid child pointer")
        evidence_files.safe_name(rel, require=_require)
        child_dir = session_dir / rel
        checked_bytes(child_dir / "bundle.json", pin)
        verified = verify_scene_bundle(child_dir)
        _require(verified["scene"] == expected_scene, "child bundle scene mismatch")
        _require(verified["surface"] == doc["surface"], "child surface mismatch")
        _require(verified["platform"] == doc["platform"], "child platform mismatch")
        _require(
            verified["app_sha256"] == doc["app_sha256"], "child app_sha256 mismatch"
        )
        _require(
            verified["device_sha256"] == doc["device_sha256"],
            "child device_sha256 mismatch",
        )
        _require(
            verified["session_id"] == doc["session_id"], "child session_id mismatch"
        )
        run_id = verified["run_id"]
        _require(run_id not in seen_run_ids, "duplicate child run_id in session")
        seen_run_ids.add(run_id)
    return doc


def verify_path(target: Path) -> dict[str, Any]:
    """Verify either a batched `session.json` directory or a single `bundle.json` directory."""
    if (target / "session.json").is_file():
        return verify_session_bundle(target)
    if (target / "bundle.json").is_file():
        return verify_scene_bundle(target)
    raise ScanEvidenceError(f"no session.json or bundle.json found under {target}")


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="python -m tools.rf.evidence",
        description="Offline fail-closed verification of single-protocol mobile RF evidence.",
    )
    parser.add_argument("target", type=Path, help="Scene bundle or session directory.")
    args = parser.parse_args(argv)
    try:
        with rf_runtime():
            runtime_identity()
            started = time.monotonic()
            result = verify_path(args.target.resolve())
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
