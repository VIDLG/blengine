"""Tests for the unified single-protocol mobile RF runner (`tools.rf.managed_native`)."""

from __future__ import annotations

import hashlib
import io
import tempfile
import time
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import Mock, patch

from tools.io.capture import publish_new_json
from tools.rf import android_session, cli, evidence, ios_runner, managed_native

APP_PIN = "d" * 64
SESSION_ID = "12345678-1234-4234-8234-123456789abc"


def _sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def _idle_inspection(*, image: str = "a" * 64, profile: str = "b" * 64) -> dict:
    return {
        "mode": 0,
        "active_connections": 0,
        "active_fault_rules": 0,
        "resyncs": 0,
        "image_sha256": image,
        "profile_sha256": profile,
    }


class ManagedNativeSingleProtocolTests(unittest.TestCase):
    def setUp(self) -> None:
        self.base = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.root = self.base / "output"
        self.cli_bin = self.base / "nrfix"
        self.cli_bin.write_bytes(b"fake-cli")
        self.cli_pin = _sha256(self.cli_bin)
        self.manifest = self.base / "manifest.json"
        self.manifest.write_text('{"schema": 1}', encoding="utf-8")
        self.manifest_pin = _sha256(self.manifest)
        self.app = self.base / "TestHost.app"
        self.app.mkdir()
        (self.app / "Info.plist").write_bytes(b"plist")
        self.apk = self.base / "app.apk"
        self.apk.write_bytes(b"apk")
        self.stdout = self.enterContext(redirect_stdout(io.StringIO()))
        self.stderr = self.enterContext(redirect_stderr(io.StringIO()))

    def _argv(self, mode: str = "sequence", platform: str = "ios") -> list[str]:
        argv = [
            mode,
            "--surface",
            "rn",
            "--platform",
            platform,
            "--fixture-backend",
            "native",
            "--device",
            "TESTDEVICE01",
            "--output",
            str(self.root),
            "--authorize-install",
            "--authorize-fixture-start",
            "--native-cli",
            str(self.cli_bin),
            self.cli_pin,
            "--manifest",
            str(self.manifest),
            self.manifest_pin,
            "--port",
            "/dev/cu.usbmodem-test",
            "--probe-serial",
            "000123456789",
        ]
        if platform == "ios":
            argv.extend(
                [
                    "--app",
                    str(self.app),
                    "--app-tree-sha256",
                    APP_PIN,
                    "--team",
                    "ABCDE12345",
                    "--identity",
                    "Apple Development: Test",
                ]
            )
        else:
            argv.extend(
                [
                    "--apk",
                    str(self.apk),
                    "--apk-sha256",
                    APP_PIN,
                    "--app-id",
                    "dev.blengine.test",
                    "--activity",
                    "dev.blengine.test.MainActivity",
                    "--authorize-bluetooth-permissions",
                ]
            )
        if mode == "scene":
            argv.extend(["--scene", "scan"])
        else:
            argv.extend(["--only", "scan,io"])
        return argv

    def test_cli_requires_explicit_native_backend_and_rejects_retired_flags(
        self,
    ) -> None:
        base = [
            "scene",
            "--surface",
            "rn",
            "--platform",
            "ios",
            "--device",
            "DEV",
            "--output",
            str(self.root),
        ]
        for bad in (
            base,
            [*base, "--fixture-backend", "zephyr-v2"],
            [*self._argv("scene"), "--reference-only"],
            [
                "probe",
                "--surface",
                "rn",
                "--platform",
                "ios",
                "--fixture-backend",
                "native",
            ],
        ):
            with (
                self.subTest(bad=bad),
                redirect_stderr(io.StringIO()),
                self.assertRaises(SystemExit) as raised,
            ):
                cli.main(bad)
            self.assertEqual(raised.exception.code, 2)

    def test_managed_sequence_runs_preflight_scenes_cleanup_and_verifies_session(
        self,
    ) -> None:
        events: list[str] = []
        session_dir = self.root / "session" / SESSION_ID

        fake_session = ios_runner.IosSceneSession(
            session_id=SESSION_ID,
            app_id="dev.blengine.test",
            app_tree_sha256=APP_PIN,
            frozen=self.app,
            display={"awake": True},
            phone=Mock(),
            candidate=Mock(),
            attempt=session_dir,
            deadline=time.monotonic() + 600.0,
        )

        class _FakeController:
            def __init__(self, spec):
                self.spec = spec

            def __enter__(self):
                events.append("controller:enter")
                return self

            def __exit__(self, *_):
                events.append("controller:exit")

            def wait_advertising(self, *, timeout=None):
                del timeout
                return {"event": "advertising", "mode": 1}

            def finish(self, *, timeout=None):
                del timeout
                return _idle_inspection()

        class _FakeDriver:
            def __init__(self, *, scene, output, app_id, **_kwargs):
                self._scene = scene
                self._output = output
                self._app_id = app_id
                self._host_actions = []

            def require_handoff(self, **_kwargs):
                return {}

            def bind(self, candidate, *, require_owner, deadline):
                del candidate, deadline
                require_owner()

            def drive(self, scene, options):
                events.append(f"drive:{scene.name}")
                self._output.mkdir(mode=0o700, parents=True, exist_ok=False)
                publish_new_json(
                    self._output / "record.json",
                    {
                        "schema_version": 1,
                        "run_id": options["run_id"],
                        "kind": evidence.RN_INPROC_IOS_DRIVER_KIND,
                        "app_id": self._app_id,
                        "plan": scene.name,
                        "status": "passed",
                    },
                )
                options["observations"].extend(scene.trace)

        with (
            patch.object(
                managed_native,
                "inspect_dk",
                side_effect=[_idle_inspection(), _idle_inspection()],
            ) as inspect_mock,
            patch.object(
                ios_runner,
                "_app_identity",
                return_value=("dev.blengine.test", "TestHost"),
            ),
            patch.object(ios_runner, "open_ios_session", return_value=fake_session),
            patch.object(
                ios_runner,
                "close_ios_session",
                return_value={"status": "released", "cleanup_errors": []},
            ) as close_mock,
            patch.object(managed_native, "NrfixGattController", _FakeController),
            patch.object(managed_native, "InProcessIosSceneDriver", _FakeDriver),
        ):
            code = cli.main(self._argv("sequence", "ios"))

        self.assertEqual(code, 0, self.stderr.getvalue())
        self.assertEqual(inspect_mock.call_count, 2)
        close_mock.assert_called_once()
        self.assertEqual(
            events,
            [
                "controller:enter",
                "drive:scan",
                "controller:exit",
                "controller:enter",
                "drive:io",
                "controller:exit",
            ],
        )
        verified = evidence.verify_session_bundle(self.root)
        self.assertEqual(verified["order"], ["scan", "io"])
        self.assertEqual(len(verified["children"]), 2)
        self.assertIn("managed_native=passed", self.stdout.getvalue())

    def test_scene_failure_still_closes_phone_session_and_does_not_seal_session(
        self,
    ) -> None:
        fake_session = android_session.AndroidSceneSession(
            session_id=SESSION_ID,
            app_id="dev.blengine.test",
            activity="dev.blengine.test.MainActivity",
            apk_sha256=APP_PIN,
            frozen=self.apk,
            phone=Mock(),
            permission_scope=Mock(),
            candidate=Mock(),
            attempt=self.root / "session" / SESSION_ID,
            deadline=time.monotonic() + 600.0,
        )

        with (
            patch.object(managed_native, "inspect_dk", return_value=_idle_inspection()),
            patch.object(
                android_session, "open_android_session", return_value=fake_session
            ),
            patch.object(
                android_session,
                "close_android_session",
                return_value={"status": "released"},
            ) as close_mock,
            patch.object(
                managed_native,
                "_run_one_scene",
                side_effect=RuntimeError("radio timeout"),
            ),
        ):
            code = cli.main(self._argv("scene", "android"))

        self.assertEqual(code, 2)
        close_mock.assert_called_once()
        self.assertFalse((self.root / "session.json").exists())
        self.assertIn("radio timeout", self.stderr.getvalue())


if __name__ == "__main__":
    unittest.main()
