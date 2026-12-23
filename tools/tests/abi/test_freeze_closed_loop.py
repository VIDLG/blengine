"""The closed-loop checklist is data, so its order and safety can be asserted offline.

The device gates cannot run in CI, but the *shape* of the run can: which steps exist, that the
offline steps are exactly the CI-candidate gates, that every device/artifact step carries the
argument hint its lane owns, and that `offline` never reaches a device step.
"""

from __future__ import annotations

import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from tools.abi import freeze_closed_loop


class ClosedLoopPlanTests(unittest.TestCase):
    def test_step_keys_are_unique(self) -> None:
        keys = [step.key for step in freeze_closed_loop.STEPS]
        self.assertEqual(len(keys), len(set(keys)), keys)

    def test_steps_are_grouped_offline_then_artifacts_then_device(self) -> None:
        order = ["offline", "artifacts", "device"]
        ranks = [order.index(step.kind) for step in freeze_closed_loop.STEPS]
        self.assertEqual(
            ranks, sorted(ranks), [step.key for step in freeze_closed_loop.STEPS]
        )

    def test_offline_steps_are_exactly_the_ci_candidate_gates(self) -> None:
        offline = [
            step.key for step in freeze_closed_loop.STEPS if step.kind == "offline"
        ]
        self.assertEqual(
            offline,
            [
                "snapshots",
                "freeze-inventory",
                "api-docs",
                "quickstart",
            ],
        )

    def test_only_device_steps_need_an_argument_hint(self) -> None:
        # A device step with no hint would be a command a human cannot actually run correctly;
        # build-only artifact consumers and offline steps legitimately take no args.
        for step in freeze_closed_loop.STEPS:
            if step.kind == "device":
                self.assertTrue(step.hint, f"{step.key} needs an argument hint")
            elif step.kind == "offline":
                self.assertEqual(step.hint, "", step.key)

    def test_production_device_steps_use_the_native_fixture_backend(self) -> None:
        rf_just = (Path(__file__).resolve().parents[3] / "just/rf/mod.just").read_text(
            encoding="utf-8"
        )
        self.assertIn("--fixture-backend native", rf_just)
        self.assertNotIn("zephyr-v2", rf_just)
        for step in freeze_closed_loop.STEPS:
            if step.key not in {"android-sequence", "ios-sequence"}:
                continue
            platform = "android" if step.key == "android-sequence" else "ios"
            with self.subTest(step=step.key):
                self.assertEqual(
                    step.base,
                    ("pixi", "run", "just", "rf", "sequence", "rn", platform),
                    step.command(),
                )
                self.assertNotIn("zephyr-v2", step.base)

    def test_plan_json_is_an_ordered_well_formed_list(self) -> None:
        entries = json.loads(freeze_closed_loop.plan(as_json=True))
        self.assertIsInstance(entries, list)
        self.assertEqual(
            [entry["key"] for entry in entries],
            [step.key for step in freeze_closed_loop.STEPS],
        )
        for entry in entries:
            self.assertEqual(
                set(entry), {"key", "title", "kind", "base", "hint", "command"}
            )
            self.assertIn(entry["kind"], {"offline", "artifacts", "device"})
            self.assertTrue(entry["command"])

    def test_plan_markdown_lists_every_step(self) -> None:
        rendered = freeze_closed_loop.plan()
        for step in freeze_closed_loop.STEPS:
            self.assertIn(step.key, rendered)
            self.assertIn(step.command(), rendered)

    def test_offline_runs_only_offline_steps(self) -> None:
        ran: list[list[str]] = []

        def fake_run(argv, cwd=None, check=None):
            ran.append(list(argv))
            return mock.Mock(returncode=0)

        with mock.patch.object(
            freeze_closed_loop.subprocess, "run", side_effect=fake_run
        ):
            self.assertEqual(freeze_closed_loop.offline(), 0)

        expected = [
            list(step.base)
            for step in freeze_closed_loop.STEPS
            if step.kind == "offline"
        ]
        self.assertEqual(ran, expected, "offline must not reach a device/artifact step")

    def test_offline_stops_at_the_first_failure(self) -> None:
        offline = [step for step in freeze_closed_loop.STEPS if step.kind == "offline"]
        calls: list[int] = []

        def fake_run(argv, cwd=None, check=None):
            calls.append(len(argv))
            # Fail on the second offline step.
            return mock.Mock(returncode=7 if len(calls) == 2 else 0)

        with mock.patch.object(
            freeze_closed_loop.subprocess, "run", side_effect=fake_run
        ):
            self.assertEqual(freeze_closed_loop.offline(), 7)
        self.assertEqual(len(calls), 2, "must stop after the failing step")
        self.assertGreaterEqual(len(offline), 2)

    def test_init_writes_a_template_and_refuses_overwrite(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "closed-loop.json"
            self.assertEqual(freeze_closed_loop.init(out), 0)
            data = json.loads(out.read_text())
            gated = {
                step.key for step in freeze_closed_loop.STEPS if step.kind != "offline"
            }
            self.assertEqual(set(data["steps"]), gated)
            self.assertTrue(all(value is None for value in data["steps"].values()))
            self.assertEqual(data["skip"], [])
            # A second init must not clobber a filled-in template.
            self.assertEqual(freeze_closed_loop.init(out), 2)

    def test_config_naming_an_unknown_step_is_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            cfg = Path(tmp) / "cfg.json"
            cfg.write_text(json.dumps({"steps": {"not-a-step": []}}))
            with contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(freeze_closed_loop.run(cfg, execute=False), 2)

    def test_execute_refuses_unresolved_steps_without_running_anything(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            cfg = Path(tmp) / "cfg.json"
            cfg.write_text(json.dumps({"steps": {}, "skip": []}))
            with (
                mock.patch.object(freeze_closed_loop.subprocess, "run") as run_mock,
                contextlib.redirect_stderr(io.StringIO()),
            ):
                self.assertEqual(freeze_closed_loop.run(cfg, execute=True), 2)
            run_mock.assert_not_called()

    def test_dry_run_renders_configured_args(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            cfg = Path(tmp) / "cfg.json"
            steps = {
                step.key: []
                for step in freeze_closed_loop.STEPS
                if step.kind != "offline"
            }
            steps["android-sequence"] = ["3ac5cc09"]
            cfg.write_text(json.dumps({"steps": steps, "skip": []}))
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(freeze_closed_loop.run(cfg, execute=False), 0)
            self.assertIn(
                "pixi run just rf sequence rn android 3ac5cc09",
                out.getvalue(),
            )

    def test_execute_runs_in_order_and_stops_at_the_first_failure(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cfg = root / "cfg.json"
            steps = {
                step.key: []
                for step in freeze_closed_loop.STEPS
                if step.kind != "offline"
            }
            cfg.write_text(json.dumps({"steps": steps, "skip": []}))
            calls: list[list[str]] = []

            def fake_run(argv, cwd=None, check=None):
                calls.append(list(argv))
                failed = argv[-2:] == ["rn", "android"]
                return mock.Mock(returncode=9 if failed else 0)

            with (
                mock.patch.object(freeze_closed_loop, "PROJECT_ROOT", root),
                mock.patch.object(
                    freeze_closed_loop.subprocess, "run", side_effect=fake_run
                ),
            ):
                code = freeze_closed_loop.run(cfg, execute=True)

            self.assertEqual(code, 1)
            executed = [" ".join(argv) for argv in calls]
            # Offline gates run first, and nothing past the failing device step runs.
            self.assertIn("binding snapshot-check", executed[0])
            self.assertFalse(any("rf sequence rn ios" in line for line in executed))
            summaries = list(
                (root / ".work" / "freeze-closed-loop").rglob("summary.json")
            )
            self.assertEqual(len(summaries), 1)
            summary = json.loads(summaries[0].read_text())
            self.assertEqual(summary["verdict"], "failed")
            self.assertEqual(summary["steps"][-1]["status"], "failed")

    def test_execute_marks_any_skip_as_incomplete(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cfg = root / "cfg.json"
            gated = [
                step.key for step in freeze_closed_loop.STEPS if step.kind != "offline"
            ]
            cfg.write_text(
                json.dumps({"steps": {key: [] for key in gated}, "skip": gated})
            )
            with (
                mock.patch.object(freeze_closed_loop, "PROJECT_ROOT", root),
                mock.patch.object(
                    freeze_closed_loop.subprocess,
                    "run",
                    return_value=mock.Mock(returncode=0),
                ),
            ):
                code = freeze_closed_loop.run(cfg, execute=True)
            self.assertEqual(code, 3)
            summary = json.loads(
                next(
                    (root / ".work" / "freeze-closed-loop").rglob("summary.json")
                ).read_text()
            )
            self.assertEqual(summary["verdict"], "incomplete")
            skipped = [row for row in summary["steps"] if row["status"] == "skipped"]
            self.assertEqual(len(skipped), len(gated))

    def _summary(self) -> dict:
        return {
            "schema": 1,
            "verdict": "incomplete",
            "started": "2026-11-27T00:00:00+00:00",
            "finished": "2026-11-27T00:01:00+00:00",
            "steps": [
                {
                    "key": "snapshots",
                    "kind": "offline",
                    "command": "pixi run just binding snapshot-check",
                    "status": "passed",
                    "seconds": 2.4,
                    "exit_code": 0,
                },
                {
                    "key": "android-sequence",
                    "kind": "device",
                    "command": "pixi run just rf sequence rn android",
                    "status": "skipped",
                    "seconds": 0.0,
                    "exit_code": None,
                },
            ],
        }

    def test_report_renders_results_and_artifacts(self) -> None:
        rendered = freeze_closed_loop.render_report(
            self._summary(), {"Android App APK": "abc123", "iPhone": "00008110-..."}
        )
        self.assertIn("ABI-freeze closed loop: incomplete", rendered)
        self.assertIn("not a freeze announcement", rendered)
        self.assertIn("`snapshots`", rendered)
        self.assertIn("| 2.4 | 0 |", rendered)
        self.assertIn("`android-sequence`", rendered)
        self.assertIn("`abc123`", rendered)
        self.assertIn("Skip is not pass", rendered)

    def test_report_without_artifacts_names_what_to_record(self) -> None:
        rendered = freeze_closed_loop.render_report(self._summary(), {})
        self.assertIn("Not recorded", rendered)
        self.assertIn("main.jsbundle", rendered)

    def test_report_command_rerenders_from_a_summary_file(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            summary = root / "summary.json"
            summary.write_text(json.dumps(self._summary()))
            artifacts = root / "artifacts.json"
            artifacts.write_text(json.dumps({"BLEngine package": "1.2.3"}))
            out = root / "report.md"
            self.assertEqual(
                freeze_closed_loop.render_report_command(summary, out, artifacts), 0
            )
            text = out.read_text()
        self.assertIn("| BLEngine package | `1.2.3` |", text)
        self.assertIn("incomplete", text)

    def test_report_command_rejects_a_malformed_summary(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            summary = root / "summary.json"
            summary.write_text(json.dumps({"verdict": "complete"}))
            with contextlib.redirect_stderr(io.StringIO()):
                code = freeze_closed_loop.render_report_command(
                    summary, root / "report.md"
                )
            self.assertEqual(code, 2)

    def test_collect_artifacts_hashes_files_and_flags_missing(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "bundle.js").write_bytes(b"js-bundle")
            collected = freeze_closed_loop.collect_artifacts(
                {"Device": "3ac5cc09"},
                {"iOS main.jsbundle": "bundle.js", "xctestrun": "absent.xctestrun"},
                root=root,
            )
        self.assertEqual(collected["Device"], "3ac5cc09")
        self.assertTrue(collected["iOS main.jsbundle"].startswith("sha256:"))
        self.assertIn("(bundle.js)", collected["iOS main.jsbundle"])
        self.assertEqual(collected["xctestrun"], "<missing: absent.xctestrun>")

    def test_collect_artifacts_hashes_default_apks_only_when_present(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            apk = root / freeze_closed_loop.DEFAULT_ARTIFACT_FILES["Android App APK"]
            apk.parent.mkdir(parents=True)
            apk.write_bytes(b"apk")
            collected = freeze_closed_loop.collect_artifacts({}, {}, root=root)
        self.assertIn("Android App APK", collected)
        self.assertTrue(collected["Android App APK"].startswith("sha256:"))
        # The test APK was not created, so it must be absent (not a "missing" note).
        self.assertNotIn("Android test APK", collected)

    def test_run_report_merges_collected_artifacts(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "bundle.js").write_bytes(b"js")
            gated = [
                step.key for step in freeze_closed_loop.STEPS if step.kind != "offline"
            ]
            cfg = root / "cfg.json"
            cfg.write_text(
                json.dumps(
                    {
                        "steps": {key: [] for key in gated},
                        "skip": gated,
                        "artifacts": {"Device": "3ac5cc09"},
                        "artifacts_from_files": {"iOS main.jsbundle": "bundle.js"},
                    }
                )
            )
            report = root / "report.md"
            with (
                mock.patch.object(freeze_closed_loop, "PROJECT_ROOT", root),
                mock.patch.object(
                    freeze_closed_loop.subprocess,
                    "run",
                    return_value=mock.Mock(returncode=0),
                ),
            ):
                code = freeze_closed_loop.run(cfg, execute=True, report=report)
            self.assertEqual(code, 3)  # skips make it incomplete
            text = report.read_text()
        self.assertIn("| Device | `3ac5cc09` |", text)
        self.assertIn("iOS main.jsbundle", text)
        self.assertIn("sha256:", text)


if __name__ == "__main__":
    unittest.main()
