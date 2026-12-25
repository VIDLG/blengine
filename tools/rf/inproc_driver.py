"""Unified in-process scene drivers for all 4 mobile RF quadrants (RN/Tauri x iOS/Android).

Both React Native (`sceneRunner.ts` + `BlengSceneBridge`) and Tauri (`scene.rs` WebView)
share the exact same file-based host IPC (`bleng-scene.json`, `handoff/<seq>-<action>.req/.ack`,
`bleng-scene-receipt-<run_id>.json`) over `tools.platform.{ios,android}.app_ipc` with `launch=False`.
"""

from __future__ import annotations

import re
from collections.abc import Callable
from pathlib import Path
from typing import Any, Literal

from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.platform.android import app_ipc as android_ipc
from tools.platform.android.state_control import AndroidRadioController
from tools.platform.handoff_bridge import plan_deadline, remaining
from tools.platform.ios import app_ipc as ios_ipc
from tools.platform.ios.app_artifact import fingerprint
from tools.platform.ios.radio_lease import IosRadioLease
from tools.rf.android_session import (
    pace_android_scan_start as _pace_android_scan_start,
)
from tools.rf.driver import NativeSceneDriver
from tools.rf.evidence import (
    FLUTTER_INPROC_ANDROID_DRIVER_KIND,
    FLUTTER_INPROC_IOS_DRIVER_KIND,
    RN_INPROC_ANDROID_DRIVER_KIND,
    RN_INPROC_IOS_DRIVER_KIND,
    TAURI_ANDROID_DRIVER_KIND,
    TAURI_IOS_DRIVER_KIND,
    SceneEvidence,
    device_digest,
)
from tools.rf.plans import build_harness_plan
from tools.rf.receipt import (
    decode_projection,
    require_receipt,
    require_shutdown_resources,
)
from tools.scenes import receipts

Surface = Literal["rn", "tauri", "flutter"]

_ACTIVITY = re.compile(r"[A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z][A-Za-z0-9_$]*)+")

IOS_SURFACE_SPECS: dict[Surface, tuple[str, str, str]] = {
    "rn": (
        RN_INPROC_IOS_DRIVER_KIND,
        "formal-rn-ios-inproc-scene-driver",
        receipts.REACT_NATIVE.driver_for("ios"),
    ),
    "tauri": (
        TAURI_IOS_DRIVER_KIND,
        "formal-tauri-ios-webview-scene-driver",
        receipts.TAURI.driver,
    ),
    "flutter": (
        FLUTTER_INPROC_IOS_DRIVER_KIND,
        "formal-flutter-ios-inproc-scene-driver",
        receipts.FLUTTER.driver_for("ios"),
    ),
}

ANDROID_SURFACE_SPECS: dict[Surface, tuple[str, str, str]] = {
    "rn": (
        RN_INPROC_ANDROID_DRIVER_KIND,
        "formal-rn-android-inproc-scene-driver",
        receipts.REACT_NATIVE.driver_for("android"),
    ),
    "tauri": (
        TAURI_ANDROID_DRIVER_KIND,
        "formal-tauri-android-webview-scene-driver",
        receipts.TAURI.driver,
    ),
    "flutter": (
        FLUTTER_INPROC_ANDROID_DRIVER_KIND,
        "formal-flutter-android-inproc-scene-driver",
        receipts.FLUTTER.driver_for("android"),
    ),
}


def _finalize_scene_plan(
    driver: InProcessIosSceneDriver | InProcessAndroidSceneDriver,
    raw: Path,
    plan_doc: dict[str, Any],
    receipt_doc: dict[str, Any],
    *,
    step_count: int,
    artifact_key: str,
    artifact_sha256: str,
) -> dict[str, Any]:
    require_receipt(receipt_doc, driver=driver._receipt_driver, steps=step_count)
    passed = receipts.verdict(receipt_doc) == "passed"
    resource_error: ValueError | None = None
    if passed:
        try:
            require_shutdown_resources(receipt_doc, driver._receipt_driver)
        except ValueError as error:
            resource_error = error
            passed = False
    name = driver._scene.name
    result_doc: dict[str, Any] = {
        "schema_version": 1,
        "scope": driver.record_scope,
        "run_id": str(driver._run_id),
        "device_sha256": device_digest(driver._device),
        "app_id": driver._app_id,
        artifact_key: artifact_sha256,
        "plan": name,
        "status": "passed" if passed else "failed",
        "receipt": receipt_doc,
        "projection": decode_projection(plan_doc, receipt_doc, partial=not passed),
        "resources": receipt_doc.get("resources"),
        "failure": (
            receipt_doc.get("failure")
            if resource_error is None
            else str(resource_error)
        ),
    }
    run_dir = raw / name / str(driver._run_id)
    run_dir.mkdir(parents=True, exist_ok=True)
    publish_new_json(run_dir / "result.json", result_doc)
    if resource_error is not None:
        raise resource_error
    return result_doc


class InProcessIosSceneDriver(NativeSceneDriver):
    """Drive a running RN or Tauri iOS candidate in-process via `Documents/bleng-scene.json`."""

    one_process = True
    platform_name = "ios"

    def __init__(
        self,
        *,
        surface: Surface = "rn",
        scene: SceneEvidence,
        device: str,
        app_id: str,
        app_path: Path,
        output: Path,
        cwd: Path,
        fresh_install: bool = False,
        expected_local_name: str | None = None,
        service_filter: str | None = None,
        subscription: dict[str, str] | None = None,
        gatt: dict[str, str] | None = None,
        expected_service_data: tuple[str, bytes] | None = None,
        expected_manufacturer_data: tuple[int, bytes] | None = None,
    ) -> None:
        if surface not in IOS_SURFACE_SPECS:
            raise ValueError(f"unsupported iOS surface: {surface!r}")
        self.surface: Surface = surface
        self.kind, self.record_scope, self._receipt_driver = IOS_SURFACE_SPECS[surface]
        if not app_path.is_dir() or app_path.is_symlink():
            raise ValueError(f"missing {surface} iOS .app bundle: {app_path}")
        self._app_path = app_path.absolute()
        self._app_tree_sha256 = fingerprint(self._app_path)
        super().__init__(
            scene=scene,
            device=device,
            app_id=app_id,
            output=output,
            cwd=cwd,
            fresh_install=fresh_install,
            expected_local_name=expected_local_name,
            service_filter=service_filter,
            subscription=subscription,
            gatt=gatt,
            expected_service_data=expected_service_data,
            expected_manufacturer_data=expected_manufacturer_data,
        )

    def _artifact(self) -> dict[str, Any]:
        return {
            "app_tree_sha256": self._app_tree_sha256,
            "driver": self._receipt_driver,
        }

    def _require_artifact(self) -> None:
        if fingerprint(self._app_path) != self._app_tree_sha256:
            raise RuntimeError(
                f"the {self.surface} iOS .app bundle changed during the run"
            )

    def _require_platform(self, *, platform: str, candidate: Any, phone: Any) -> None:
        if platform != "ios":
            raise TypeError(f"the {self.surface} iOS driver is iOS-only")
        if type(phone) is not IosRadioLease:
            raise TypeError(f"the {self.surface} iOS driver requires an iOS lease")

    def _bind_candidate(
        self, candidate: Any, *, require_owner: Callable[[], None], deadline: float
    ) -> Callable[[], None]:
        if candidate.identity is not None:

            def require_bound(
                *, deadline: float | None = None, _limit: float = deadline
            ) -> None:
                require_owner()
                candidate.inspect_running_identity(
                    deadline=_limit if deadline is None else min(deadline, _limit)
                )

            return require_bound
        return candidate.bind_native(require_owner=require_owner, deadline=deadline)

    def _run_scene_plan(
        self,
        raw: Path,
        options: dict[str, Any],
        *,
        timeout: float,
        on_handoff: Callable[[str], None],
    ) -> dict[str, Any]:
        deadline = plan_deadline(timeout, options["deadline"])
        steps = list(self._merged_steps())
        name = self._scene.name
        plan_doc = build_harness_plan(
            name,
            steps,
            run_id=str(self._run_id),
            sequenced_handoffs=True,
        )
        receipt_doc = ios_ipc.run_harness_plan(
            device=self._device,
            bundle_id=self._app_id,
            plan=plan_doc,
            timeout=remaining(deadline),
            deadline=deadline,
            on_handoff=on_handoff,
            launch=False,
        )
        return _finalize_scene_plan(
            self,
            raw,
            plan_doc,
            receipt_doc,
            step_count=len(steps),
            artifact_key="app_tree_sha256",
            artifact_sha256=self._app_tree_sha256,
        )


class InProcessAndroidSceneDriver(NativeSceneDriver):
    """Drive a running RN or Tauri Android candidate in-process via ADB file IPC."""

    one_process = True
    platform_name = "android"

    def __init__(
        self,
        *,
        surface: Surface = "rn",
        scene: SceneEvidence,
        device: str,
        app_id: str,
        activity: str,
        apk: Path,
        output: Path,
        cwd: Path,
        fresh_install: bool = False,
        expected_local_name: str | None = None,
        service_filter: str | None = None,
        subscription: dict[str, str] | None = None,
        gatt: dict[str, str] | None = None,
        expected_service_data: tuple[str, bytes] | None = None,
        expected_manufacturer_data: tuple[int, bytes] | None = None,
        use_root: bool | None = None,
    ) -> None:
        if surface not in ANDROID_SURFACE_SPECS:
            raise ValueError(f"unsupported Android surface: {surface!r}")
        self.surface: Surface = surface
        self.kind, self.record_scope, self._receipt_driver = ANDROID_SURFACE_SPECS[
            surface
        ]
        if type(activity) is not str or _ACTIVITY.fullmatch(activity) is None:
            raise ValueError("an explicit fully qualified Android activity is required")
        if not apk.is_file() or apk.is_symlink():
            raise ValueError(f"missing {surface} Android APK: {apk}")
        self._activity = activity
        self._apk = apk.absolute()
        self._apk_sha256 = sha256_file(self._apk)
        self._use_root = use_root
        super().__init__(
            scene=scene,
            device=device,
            app_id=app_id,
            output=output,
            cwd=cwd,
            fresh_install=fresh_install,
            expected_local_name=expected_local_name,
            service_filter=service_filter,
            subscription=subscription,
            gatt=gatt,
            expected_service_data=expected_service_data,
            expected_manufacturer_data=expected_manufacturer_data,
        )

    def _artifact(self) -> dict[str, Any]:
        return {
            "apk_sha256": self._apk_sha256,
            "activity": self._activity,
            "driver": self._receipt_driver,
        }

    def _require_artifact(self) -> None:
        if sha256_file(self._apk) != self._apk_sha256:
            raise RuntimeError(f"the {self.surface} Android APK changed during the run")

    def _require_platform(self, *, platform: str, candidate: Any, phone: Any) -> None:
        if platform != "android":
            raise TypeError(f"the {self.surface} Android driver is Android-only")
        if type(phone) is not AndroidRadioController:
            raise TypeError(
                f"the {self.surface} Android driver requires an Android phone lease"
            )

    def _bind_candidate(
        self, candidate: Any, *, require_owner: Callable[[], None], deadline: float
    ) -> Callable[[], None]:
        if candidate.bound:

            def require_bound(
                *, deadline: float | None = None, _limit: float = deadline
            ) -> None:
                candidate.verify_bound_installation(
                    require_owner=require_owner,
                    deadline=_limit if deadline is None else min(deadline, _limit),
                )

            return require_bound
        return candidate.bind_native(require_owner=require_owner, deadline=deadline)

    def _run_scene_plan(
        self,
        raw: Path,
        options: dict[str, Any],
        *,
        timeout: float,
        on_handoff: Callable[[str], None],
    ) -> dict[str, Any]:
        deadline = plan_deadline(timeout, options["deadline"])
        steps = list(self._merged_steps())
        name = self._scene.name
        has_scan = any(
            step.get("op") == "tap" and step.get("id") == "start-scan" for step in steps
        )
        if has_scan:
            _pace_android_scan_start(self._device, self._app_id, deadline=deadline)
        # Only pace `resume` handoffs in scenes that actually start another scan afterwards
        # (repeating `recovery` cycles); `cancel-connect`, `auto-connect`, and `inventory-adopt`
        # never start a scan after `resume`.
        pace_resume = self._scene.cycles is not None

        def paced_handoff(action: str) -> None:
            on_handoff(action)
            if action == "resume" and pace_resume:
                _pace_android_scan_start(self._device, self._app_id, deadline=deadline)
                remaining(deadline)

        plan_doc = build_harness_plan(
            name,
            steps,
            run_id=str(self._run_id),
            sequenced_handoffs=True,
        )
        receipt_doc = android_ipc.run_harness_plan(
            serial=self._device,
            plan=plan_doc,
            timeout=remaining(deadline),
            deadline=deadline,
            on_handoff=paced_handoff,
            app_id=self._app_id,
            activity=f"{self._app_id}/{self._activity}",
            backend=android_ipc.REAL_BACKEND,
            launch=False,
            use_root=self._use_root,
        )
        return _finalize_scene_plan(
            self,
            raw,
            plan_doc,
            receipt_doc,
            step_count=len(steps),
            artifact_key="apk_sha256",
            artifact_sha256=self._apk_sha256,
        )


__all__ = [
    "ANDROID_SURFACE_SPECS",
    "IOS_SURFACE_SPECS",
    "InProcessAndroidSceneDriver",
    "InProcessIosSceneDriver",
    "Surface",
]
