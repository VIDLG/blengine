"""Tests for the bounded generated-artifact cleanup policy."""

from __future__ import annotations

import os
import tempfile
import unittest
from pathlib import Path

from tools import clean_work


class CleanWorkTests(unittest.TestCase):
    def test_default_plan_keeps_newest_run_window_and_never_widens_to_its_container(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            artifact_root = root / ".work/android-scene-driver"
            old = artifact_root / "2026-11-24-a"
            new = artifact_root / "2026-12-06-a"
            old.mkdir(parents=True)
            new.mkdir()
            (old / "evidence.log").write_text("old", encoding="utf-8")
            (new / "evidence.log").write_text("new", encoding="utf-8")
            os.utime(old, (1000, 1000))
            os.utime(new, (2000, 2000))

            items = clean_work.build_plan(root, keep_runs=1)
            paths = {item.path for item in items}
            self.assertIn(old, paths)
            self.assertNotIn(new, paths)
            # The collector root is a run window, not a `host/` child: a name this policy
            # does not declare must never be removed, so run children are the unit.
            self.assertNotIn(artifact_root, paths)
            self.assertNotIn(artifact_root / "host", paths)

    def test_retired_native_consumers_are_cleaned_by_default(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            retired_apple = root / ".work/apple-bleng-ios-consumer"
            retired_android = root / ".work/react-native-android-artifact-consumer"
            retired_apple.mkdir(parents=True)
            retired_android.mkdir(parents=True)
            items = {item.path for item in clean_work.build_plan(root)}
            self.assertEqual(items, {retired_apple, retired_android})

    def test_large_roots_require_explicit_flags(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            archive = root / ".work/archive-local"
            cargo = root / ".work/cargo-target"
            archive.mkdir(parents=True)
            cargo.mkdir()
            self.assertEqual(clean_work.build_plan(root), [])
            items = clean_work.build_plan(
                root, include_archive_local=True, include_cargo_target=True
            )
            self.assertEqual({item.path for item in items}, {archive, cargo})

    def test_plan_refuses_negative_retention(self) -> None:
        with self.assertRaises(ValueError):
            clean_work.build_plan(keep_runs=-1)

    def test_a_family_row_windows_every_scene_of_a_lane_by_its_own_uuid(self) -> None:
        # Evidence lanes name a run by its UUID, not by `run-`: one family row must still bound
        # each scene root, or every new scene becomes an unbounded root.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            kept, dropped = [], []
            for scene in ("managed-notification", "managed-io"):
                lane = root / f".work/formal-android-{scene}"
                for index, name in enumerate(
                    (
                        "0a0b0c0d-1111-4000-8000-000000000001",
                        "0a0b0c0d-2222-4000-8000-000000000002",
                    )
                ):
                    attempt = lane / name
                    attempt.mkdir(parents=True)
                    (attempt / "result.json").write_text("{}", encoding="utf-8")
                    os.utime(attempt, (1000 + index, 1000 + index))
                    (kept if index else dropped).append(attempt)

            items = clean_work.build_plan(root, keep_runs=1)
            paths = {item.path for item in items}
            for lane_attempt in dropped:
                self.assertIn(lane_attempt, paths)
            for lane_attempt in kept:
                self.assertNotIn(lane_attempt, paths)

    def test_a_sequence_run_is_named_by_its_date_and_is_still_windowed(self) -> None:
        # A mobile sequence does not name its runs `run-*` or by uuid: the run is `<day>-<letter>`
        # under the lane root, and a managed sequence prefixes the kind. Both are runs and must
        # fall inside the window, or a lane's ~2 GB per sequence grows without bound.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            sequence = root / ".work/android-native-sequence"
            dropped = sequence / "2026-11-24-a"
            retained = sequence / "2026-11-30-c"
            managed = root / ".work/rn-managed"
            managed_dropped = managed / "sequence-20261124-a"
            managed_retained = managed / "sequence-20261130-d"
            for index, run in enumerate((dropped, managed_dropped)):
                run.mkdir(parents=True)
                os.utime(run, (1000 + index, 1000 + index))
            for run in (retained, managed_retained):
                run.mkdir(parents=True)

            items = {item.path for item in clean_work.build_plan(root, keep_runs=1)}
            self.assertIn(dropped, items)
            self.assertIn(managed_dropped, items)
            self.assertNotIn(retained, items)
            self.assertNotIn(managed_retained, items)

    def test_a_run_cited_by_an_authored_document_is_never_removed(self) -> None:
        # Reports cite run ids. Deleting a cited run breaks a citation the tree still makes,
        # so citation outranks any retention window.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            lane = root / ".work/formal-android-managed-io"
            cited = lane / "0a0b0c0d-aaaa-4000-8000-000000000001"
            uncited = lane / "0a0b0c0d-bbbb-4000-8000-000000000002"
            for index, attempt in enumerate((cited, uncited)):
                attempt.mkdir(parents=True)
                os.utime(attempt, (1000 + index, 1000 + index))
            report = root / "docs/testing/reports/example.md"
            report.parent.mkdir(parents=True)
            report.write_text(f"run `{cited.name}` passed", encoding="utf-8")

            items = clean_work.build_plan(root, keep_runs=0)
            self.assertEqual({item.path for item in items}, {uncited})

    def test_a_one_off_bundle_is_never_reached_inside(self) -> None:
        # Some roots hold one run's files directly. A window over it must not delete the
        # individual files it happens to contain.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            bundle = root / ".work/formal-android-managed-recovery-0a0b0c0d"
            bundle.mkdir(parents=True)
            (bundle / "001-boot-before.json").write_text("{}", encoding="utf-8")
            (bundle / "002-user.json").write_text("{}", encoding="utf-8")

            self.assertEqual(clean_work.build_plan(root, keep_runs=0), [])

    def test_an_evidence_window_never_windows_infrastructure_children(self) -> None:
        # `child_prefix=""` matches the UUID run shape, not "any child": installed toolchains
        # and staged package images live next to evidence roots under `.work`.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            lane = root / ".work/formal-android-managed-io"
            for name in (
                "0a0b0c0d-1111-4000-8000-000000000001",
                "0a0b0c0d-2222-4000-8000-000000000002",
            ):
                (lane / name).mkdir(parents=True)
                os.utime(lane / name, (1000, 1000))
            toolchains = root / ".work/toolchains/appium"
            toolchains.mkdir(parents=True)
            os.utime(toolchains, (1000, 1000))

            items = clean_work.build_plan(root, keep_runs=1)
            self.assertEqual(
                {item.path.name for item in items},
                {"0a0b0c0d-1111-4000-8000-000000000001"},
            )

    def test_stray_tests_work_root_is_cleaned_by_default(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            stray = root / "tests/.work"
            stray.mkdir(parents=True)
            (stray / "stale.bin").write_bytes(b"1234")
            items = clean_work.build_plan(root)
            self.assertEqual({item.path for item in items}, {stray})

    def test_symlinked_whole_root_is_planned_and_unlinked_without_touching_target(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "repo"
            outside = Path(directory) / "outside"
            outside.mkdir(parents=True)
            sentinel = outside / "keep.txt"
            sentinel.write_text("safe", encoding="utf-8")
            (root / "tests").mkdir(parents=True)
            stray_link = root / "tests/.work"
            stray_link.symlink_to(outside)

            items = clean_work.build_plan(root)
            self.assertEqual({item.path for item in items}, {stray_link})
            clean_work.apply_plan(items)
            self.assertFalse(stray_link.is_symlink())
            self.assertTrue(sentinel.is_file())

    def test_symlinked_parent_directories_and_symlinked_work_root_fail_closed(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            outside = base / "outside"
            (outside / "apple-production").mkdir(parents=True)
            (outside / "apple-production" / "keep.txt").write_text(
                "safe", encoding="utf-8"
            )

            # 1. Symlinked `.work/staged` parent must refuse cleanup without touching outside.
            repo1 = base / "repo1"
            (repo1 / ".work").mkdir(parents=True)
            (repo1 / ".work" / "staged").symlink_to(outside)
            with self.assertRaisesRegex(RuntimeError, "symlinked parent"):
                clean_work.build_plan(repo1)
            self.assertTrue((outside / "apple-production" / "keep.txt").is_file())

            # 2. Symlinked `.work` root itself must fail closed across build_plan/orphans/audit.
            repo2 = base / "repo2"
            repo2.mkdir()
            (repo2 / ".work").symlink_to(outside)
            with self.assertRaisesRegex(RuntimeError, "symlinked .work"):
                clean_work.build_plan(repo2)
            with self.assertRaisesRegex(RuntimeError, "symlinked .work"):
                clean_work.discover_orphans(repo2)
            with self.assertRaisesRegex(RuntimeError, "symlinked .work"):
                clean_work.print_audit(repo2)

    def test_retired_staged_roots_are_cleaned_while_active_staged_roots_survive(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            retired = root / ".work/staged/apple-production"
            active = root / ".work/staged/apple-bleng"
            retired.mkdir(parents=True)
            active.mkdir(parents=True)
            items = {item.path for item in clean_work.build_plan(root)}
            self.assertIn(retired, items)
            self.assertNotIn(active, items)

    def test_retired_cargo_targets_are_cleaned_while_active_targets_survive(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            retired = root / ".work/cargo-target/bleng-snapshot"
            active = root / ".work/cargo-target/debug"
            retired.mkdir(parents=True)
            active.mkdir(parents=True)
            items = {item.path for item in clean_work.build_plan(root)}
            self.assertIn(retired, items)
            self.assertNotIn(active, items)

    def test_orphans_require_explicit_flag_and_preserve_active_work_roots(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            active_dir = root / ".work/ubrn-port"
            active_file = root / ".work/freeze-closed-loop.json"
            orphan_dir = root / ".work/old-one-off-probe"
            orphan_file = root / ".work/verify99.log"
            active_dir.mkdir(parents=True)
            orphan_dir.mkdir(parents=True)
            active_file.write_text("{}\n", encoding="utf-8")
            orphan_file.write_text("log\n", encoding="utf-8")

            self.assertEqual(clean_work.build_plan(root), [])
            items = {
                item.path for item in clean_work.build_plan(root, include_orphans=True)
            }
            self.assertEqual(items, {orphan_dir, orphan_file})
            self.assertNotIn(active_dir, items)
            self.assertNotIn(active_file, items)


if __name__ == "__main__":
    unittest.main()
