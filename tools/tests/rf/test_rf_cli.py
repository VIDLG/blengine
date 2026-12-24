"""Unified 3x2 RF CLI and probe plan routing tests (`python -m tools.rf`)."""

from __future__ import annotations

import contextlib
import io
import unittest
from unittest.mock import patch

from tools.rf import cli, managed_native, probe
from tools.tests.support.dual_probe import native_receipt, pair_receipt


class UnifiedRfCliTests(unittest.TestCase):
    def setUp(self) -> None:
        self.stdout = self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.stderr = self.enterContext(contextlib.redirect_stderr(io.StringIO()))

    def test_scene_and_sequence_route_exclusively_to_managed_native(self) -> None:
        for mode in ("scene", "sequence"):
            with (
                self.subTest(mode=mode),
                patch.object(managed_native, "run_cli", return_value=0) as mock_run,
            ):
                code = cli.main(
                    [
                        mode,
                        "--surface",
                        "flutter",
                        "--platform",
                        "ios",
                        "--fixture-backend",
                        "native",
                        "--extra",
                        "arg",
                    ]
                )
            self.assertEqual(code, 0)
            mock_run.assert_called_once_with("flutter", "ios", mode, ["--extra", "arg"])

    def test_probe_routes_to_single_protocol_probe_runner(self) -> None:
        with patch.object(probe, "run_probe_cli", return_value=0) as mock_probe:
            code = cli.main(
                [
                    "probe",
                    "--surface",
                    "tauri",
                    "--platform",
                    "android",
                    "--probe",
                    "pair",
                ]
            )
        self.assertEqual(code, 0)
        mock_probe.assert_called_once_with("tauri", "android", ["--probe", "pair"])

    def test_retired_manual_bonding_and_zephyr_modes_are_rejected(self) -> None:
        for bad in (
            ["manual-bonding", "--surface", "rn", "--platform", "android"],
            [
                "scene",
                "--surface",
                "rn",
                "--platform",
                "ios",
                "--fixture-backend",
                "zephyr-v2",
            ],
            ["scene", "--surface", "rn", "--platform", "ios"],
        ):
            with (
                self.subTest(bad=bad),
                contextlib.redirect_stderr(io.StringIO()),
                self.assertRaises(SystemExit) as raised,
            ):
                cli.main(bad)
            self.assertEqual(raised.exception.code, 2)

    def test_probe_plans_and_receipt_verification_cover_all_surfaces(self) -> None:
        for surface in ("rn", "flutter"):
            for kind in ("pair", "overlap"):
                plan = probe.build_probe_plan(surface, kind, "run-1")
                driver = probe._driver_name(surface, "ios")
                receipt = native_receipt(plan, driver)
                probe.verify_probe_receipt(surface, "ios", plan, receipt)

        for kind in ("pair", "overlap"):
            plan = probe.build_probe_plan("tauri", kind, "run-2")
            probe.verify_probe_receipt("tauri", "android", plan, pair_receipt(plan))

    def test_entrypoint_handles_help_before_entering_fixture_runtime(self) -> None:
        from tools.rf import __main__ as entrypoint

        with (
            patch.object(
                entrypoint,
                "rf_runtime",
                side_effect=AssertionError("rf_runtime must not run for --help"),
            ),
            self.assertRaises(SystemExit) as raised,
        ):
            entrypoint.main(
                [
                    "scene",
                    "--surface",
                    "flutter",
                    "--platform",
                    "ios",
                    "--fixture-backend",
                    "native",
                    "--help",
                ]
            )
        self.assertEqual(raised.exception.code, 0)
        self.assertIn("--fixture-backend", self.stdout.getvalue())

    def test_entrypoint_enters_fixture_runtime_before_dispatch(self) -> None:
        from tools.rf import __main__ as entrypoint

        entered: list[str] = []

        @contextlib.contextmanager
        def fake_runtime():
            entered.append("enter")
            try:
                yield
            finally:
                entered.append("exit")

        with (
            patch.object(entrypoint, "rf_runtime", side_effect=fake_runtime),
            patch.object(
                entrypoint,
                "dispatch",
                side_effect=lambda *_: (entered.append("run"), 0)[1],
            ) as mock_dispatch,
        ):
            code = entrypoint.main(
                [
                    "scene",
                    "--surface",
                    "flutter",
                    "--platform",
                    "ios",
                    "--fixture-backend",
                    "native",
                    "--scene",
                    "discovery",
                ]
            )
        self.assertEqual(code, 0)
        self.assertEqual(entered, ["enter", "run", "exit"])
        mock_dispatch.assert_called_once_with(
            "scene", "flutter", "ios", ["--scene", "discovery"]
        )


if __name__ == "__main__":
    unittest.main()
