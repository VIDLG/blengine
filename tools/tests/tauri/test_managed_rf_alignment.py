"""3x2 RF alignment tests: shared 18-scene targets, in-process drivers, and APK image checks."""

from __future__ import annotations

import tempfile
import time
import unittest
import zipfile
from pathlib import Path

from tests.peripherals.nrf52840.fixture_profile import load_slot_profile
from tools.rf import evidence, inproc_driver, sequence, targets


def _make_apk(path: Path, entries: dict[str, bytes]) -> None:
    with zipfile.ZipFile(path, "w") as archive:
        for name, data in entries.items():
            archive.writestr(name, data)


class ManagedRfAlignmentTests(unittest.TestCase):
    def test_derive_scene_targets_and_inproc_drivers_cover_all_18_scenes(self) -> None:
        profile = load_slot_profile("a")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            fake_apk = root / "app.apk"
            fake_apk.write_bytes(b"fake-apk")
            fake_app = root / "Host.app"
            fake_app.mkdir()
            (fake_app / "Info.plist").write_bytes(b"plist")

            for name in sequence.ORDER:
                scene = evidence.SCENES[name]
                sub, gatt, svc_data, local_name = targets.derive_profile_targets(
                    profile, scene
                )
                self.assertEqual(local_name, profile.local_name)
                for surface in ("rn", "flutter", "tauri"):
                    with self.subTest(scene=name, surface=surface):
                        android_driver = inproc_driver.InProcessAndroidSceneDriver(
                            surface=surface,
                            scene=scene,
                            device="pixel-9",
                            app_id="dev.blengine.workbench",
                            activity="dev.blengine.workbench.MainActivity",
                            apk=fake_apk,
                            output=root / f"android-{surface}-{name}",
                            cwd=root,
                            expected_local_name=local_name,
                            service_filter=profile.service_uuid,
                            subscription=sub,
                            gatt=gatt,
                            expected_service_data=svc_data,
                        )
                        ios_driver = inproc_driver.InProcessIosSceneDriver(
                            surface=surface,
                            scene=scene,
                            device="00008110-000123456789ABCD",
                            app_id="dev.blengine.workbench",
                            app_path=fake_app,
                            output=root / f"ios-{surface}-{name}",
                            cwd=root,
                            expected_local_name=local_name,
                            service_filter=profile.service_uuid,
                            subscription=sub,
                            gatt=gatt,
                            expected_service_data=svc_data,
                        )
                        self.assertEqual(android_driver.surface, surface)
                        self.assertEqual(ios_driver.surface, surface)

    def test_apk_native_image_guards_enforce_exact_surface_libraries(self) -> None:
        deadline = time.monotonic() + 30.0
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            rn_apk = root / "rn.apk"
            _make_apk(
                rn_apk,
                {
                    "classes.dex": b"dex",
                    "assets/index.android.bundle": b"js",
                    "lib/arm64-v8a/libbleng_ffi.so": b"so",
                    "lib/arm64-v8a/libbleng_bridge.so": b"so",
                },
            )
            evidence.require_release_apk(rn_apk, deadline)

            tauri_apk = root / "tauri.apk"
            _make_apk(
                tauri_apk,
                {
                    "classes.dex": b"dex",
                    "AndroidManifest.xml": b"xml",
                    "lib/arm64-v8a/libbleng_tauri_lib.so": b"so",
                },
            )
            evidence.require_tauri_android_apk(tauri_apk, deadline)

            flutter_apk = root / "flutter.apk"
            _make_apk(
                flutter_apk,
                {
                    "classes.dex": b"dex",
                    "AndroidManifest.xml": b"xml",
                    "lib/arm64-v8a/libbleng_ffi.so": b"so",
                    "lib/arm64-v8a/libflutter.so": b"so",
                },
            )
            evidence.require_flutter_android_apk(flutter_apk, deadline)

            bad_apk = root / "bad.apk"
            _make_apk(
                bad_apk,
                {
                    "classes.dex": b"dex",
                    "AndroidManifest.xml": b"xml",
                    "lib/arm64-v8a/libbleng_tauri_lib.so": b"so",
                    "lib/arm64-v8a/libbleng_legacy.so": b"so",
                },
            )
            with self.assertRaisesRegex(
                evidence.ScanEvidenceError, "unexpected/legacy native image"
            ):
                evidence.require_tauri_android_apk(bad_apk, deadline)


if __name__ == "__main__":
    unittest.main()
