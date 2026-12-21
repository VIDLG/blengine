"""Unified 4-quadrant RF CLI tests (`python -m tools.rf`)."""

from __future__ import annotations

import contextlib
import io
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tools.rf import android_runner, cli, ios_runner
from tools.rf.evidence import SCOPE
from tools.rf.progress import ProgressReporter


class UnifiedRfCliTests(unittest.TestCase):
    def setUp(self) -> None:
        self.output = Path(self.enterContext(tempfile.TemporaryDirectory())) / "runs"
        self.stdout = self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.stderr = self.enterContext(contextlib.redirect_stderr(io.StringIO()))

    def _android_args(self) -> list[str]:
        return [
            "--device",
            "ISOLATEDPHONE",
            "--app-id",
            "dev.blengine.formal",
            "--activity",
            "dev.blengine.formal.MainActivity",
            "--apk",
            "candidate.apk",
            "--apk-sha256",
            "1" * 64,
            "--fixture-contract",
            "contract.json",
            "--fixture-profile",
            "profile.json",
            "--fixture-port",
            "isolated-port",
            "--fixture-resource-identity",
            "jlink:123456",
            "--output",
            str(self.output),
            "--authorize-install",
            "--authorize-fixture-start",
            "--authorize-bluetooth-permissions",
        ]

    def test_android_cli_requires_explicit_authorizations(self) -> None:
        with patch.object(android_runner, "run_android_scene") as run_mock:
            for flag in (
                "--authorize-install",
                "--authorize-fixture-start",
                "--authorize-bluetooth-permissions",
            ):
                args = self._android_args()
                args.remove(flag)
                with self.subTest(flag=flag), self.assertRaises(SystemExit):
                    cli.main(
                        [
                            "scene",
                            "--surface",
                            "rn",
                            "--platform",
                            "android",
                            "--fixture-backend",
                            "zephyr-v2",
                            "--reference-only",
                            *args,
                        ]
                    )
            run_mock.assert_not_called()

    def test_android_cli_forwards_surface_and_progress(self) -> None:
        with (
            patch.object(
                android_runner,
                "run_android_scene",
                return_value=Path("/isolated/result.json"),
            ) as run_mock,
            patch.object(
                android_runner,
                "verify_scan_bundle",
                return_value={
                    "scope": SCOPE,
                    "status": "passed",
                    "host_gate_status": "pending",
                    "rf": "scan-ui-observation",
                },
            ) as verify_mock,
        ):
            code = cli.main(
                [
                    "scene",
                    "--surface",
                    "rn",
                    "--platform",
                    "android",
                    "--fixture-backend",
                    "zephyr-v2",
                    "--reference-only",
                    *self._android_args(),
                ]
            )
        self.assertEqual(code, 0)
        kwargs = run_mock.call_args.kwargs
        self.assertEqual(kwargs["surface"], "rn")
        self.assertFalse(kwargs["use_root"])
        self.assertEqual(kwargs["fixture_resource_identity"], "jlink:123456")
        self.assertIsInstance(kwargs["progress"], ProgressReporter)
        verify_mock.assert_called_once_with(Path("/isolated"), session_root=None)
        self.assertIn(
            "host_gate=pending rf=scan-ui-observation", self.stdout.getvalue()
        )

    def test_sequence_exception_keeps_close_failure_details(self) -> None:
        primary = RuntimeError("sequence interrupted")
        with (
            patch.object(android_runner, "open_android_session"),
            patch.object(android_runner.seq, "run_sequence", side_effect=primary),
            patch.object(
                android_runner,
                "close_android_session",
                return_value={"status": "failed", "cleanup_errors": ["release denied"]},
            ),
            self.assertRaises(RuntimeError) as raised,
        ):
            android_runner.run_android_sequence_cli("rn", self._android_args())
        self.assertIs(raised.exception, primary)
        self.assertIn("release denied", str(primary.__notes__))

    def test_close_exception_cannot_replace_sequence_interruption(self) -> None:
        primary = KeyboardInterrupt("sequence interrupted")
        with (
            patch.object(android_runner, "open_android_session"),
            patch.object(android_runner.seq, "run_sequence", side_effect=primary),
            patch.object(
                android_runner,
                "close_android_session",
                side_effect=OSError("close failed"),
            ) as close,
            self.assertRaises(KeyboardInterrupt) as raised,
        ):
            android_runner.run_android_sequence_cli("rn", self._android_args())
        self.assertIs(raised.exception, primary)
        self.assertIn("close failed", str(primary.__notes__))
        close.assert_called_once()

    def test_ios_release_always_is_idempotent(self) -> None:
        first = ios_runner.release_always(["--device", "00008110-001234567890ABCD"])
        self.assertIn(ios_runner.RELEASE_FLAG, first)
        self.assertIn(ios_runner.RECLAIM_FLAG, first)
        second = ios_runner.release_always(first)
        self.assertEqual(second.count(ios_runner.RELEASE_FLAG), 1)
        self.assertEqual(second.count(ios_runner.RECLAIM_FLAG), 1)

    def test_cli_dispatches_all_four_quadrants(self) -> None:
        with (
            patch.object(ios_runner, "run_ios_cli", return_value=0) as ios_scene,
            patch.object(ios_runner, "run_ios_sequence_cli", return_value=0) as ios_seq,
            patch.object(
                android_runner, "run_android_cli", return_value=0
            ) as and_scene,
            patch.object(
                android_runner, "run_android_sequence_cli", return_value=0
            ) as and_seq,
        ):
            self.assertEqual(
                cli.main(
                    [
                        "scene",
                        "--surface",
                        "rn",
                        "--platform",
                        "ios",
                        "--fixture-backend",
                        "zephyr-v2",
                        "--reference-only",
                        "--x",
                    ]
                ),
                0,
            )
            self.assertEqual(
                cli.main(
                    [
                        "sequence",
                        "--surface",
                        "tauri",
                        "--platform",
                        "ios",
                        "--fixture-backend",
                        "zephyr-v2",
                        "--reference-only",
                        "--x",
                    ]
                ),
                0,
            )
            self.assertEqual(
                cli.main(
                    [
                        "scene",
                        "--surface",
                        "tauri",
                        "--platform",
                        "android",
                        "--fixture-backend",
                        "zephyr-v2",
                        "--reference-only",
                        "--x",
                    ]
                ),
                0,
            )
            self.assertEqual(
                cli.main(
                    [
                        "sequence",
                        "--surface",
                        "rn",
                        "--platform",
                        "android",
                        "--fixture-backend",
                        "zephyr-v2",
                        "--reference-only",
                        "--x",
                    ]
                ),
                0,
            )
        ios_scene.assert_called_once_with("rn", ["--x", "--reference-only"])
        ios_seq.assert_called_once_with("tauri", ["--x", "--reference-only"])
        and_scene.assert_called_once_with("tauri", ["--x", "--reference-only"])
        and_seq.assert_called_once_with("rn", ["--x", "--reference-only"])


if __name__ == "__main__":
    unittest.main()
