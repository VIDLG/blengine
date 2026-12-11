"""Unit tests for bilingual changelog parsing, validation, drafting, and RELEASE.md embedding."""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from tools.packaging import changelog
from tools.packaging import dist as package_dist
from tools.tests.packaging.test_package_dist import write_maven_repo

EN_SAMPLE = """# Changelog

## [Unreleased]

- Pending work

## [1.2.3] - 2026-12-11

### Added

- Added SwiftPM binary delivery.

### Fixed

- Fixed header collision.

## [1.2.2] - 2026-12-08

### Changed

- Initial polish.
"""

ZH_SAMPLE = """# 更新日志

## [1.2.3] - 2026-12-11

### 新增

- 新增 SwiftPM 二进制交付。

### 修复

- 修复头文件冲突。

## [1.2.2] - 2026-12-08

### 变更

- 初始打磨。
"""


class ChangelogParseAndSyncTests(unittest.TestCase):
    def test_parses_dated_sections_and_skips_unreleased(self) -> None:
        entries = changelog.parse_changelog(EN_SAMPLE)
        self.assertEqual([e.version for e in entries], ["1.2.3", "1.2.2"])
        self.assertEqual(entries[0].date, "2026-12-11")
        self.assertIn("Added SwiftPM binary delivery.", entries[0].body)

    def test_rejects_duplicate_and_empty_sections(self) -> None:
        dup = "## [1.0.0] - 2026-12-01\n\n- A\n\n## [1.0.0] - 2026-12-02\n\n- B\n"
        with self.assertRaisesRegex(changelog.ChangelogError, "duplicate"):
            changelog.parse_changelog(dup)

        empty = "## [1.0.0] - 2026-12-01\n\n## [0.9.0] - 2026-11-01\n\n- A\n"
        with self.assertRaisesRegex(changelog.ChangelogError, "empty body"):
            changelog.parse_changelog(empty)

    def test_check_changelog_sync_passes_when_en_and_zh_match(self) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            (root / "CHANGELOG.md").write_text(EN_SAMPLE, encoding="utf-8")
            (root / "CHANGELOG.zh-CN.md").write_text(ZH_SAMPLE, encoding="utf-8")
            self.assertEqual(changelog.check_changelog_sync("1.2.3", root=root), [])

    def test_check_changelog_sync_refuses_missing_version_drift_and_placeholders(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            (root / "CHANGELOG.md").write_text(EN_SAMPLE, encoding="utf-8")
            (root / "CHANGELOG.zh-CN.md").write_text(ZH_SAMPLE, encoding="utf-8")

            wrong_top = changelog.check_changelog_sync("1.2.4", root=root)
            self.assertEqual(len(wrong_top), 2)
            self.assertTrue(all("expected [1.2.4]" in msg for msg in wrong_top))

            (root / "CHANGELOG.zh-CN.md").write_text(
                ZH_SAMPLE.replace("新增 SwiftPM 二进制交付。", "TODO 补写"),
                encoding="utf-8",
            )
            todo_err = changelog.check_changelog_sync("1.2.3", root=root)
            self.assertTrue(any("TODO/TBD/FIXME" in msg for msg in todo_err))

            (root / "CHANGELOG.zh-CN.md").write_text(
                "# 更新日志\n\n## [1.2.3] - 2026-12-11\n\n- 仅一版\n",
                encoding="utf-8",
            )
            drift_err = changelog.check_changelog_sync("1.2.3", root=root)
            self.assertTrue(any("!=" in msg for msg in drift_err))

    def test_release_markdown_embeds_bilingual_collapsible_notes_and_compare_link(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            (root / "CHANGELOG.md").write_text(EN_SAMPLE, encoding="utf-8")
            (root / "CHANGELOG.zh-CN.md").write_text(ZH_SAMPLE, encoding="utf-8")

            repo = root / "maven-src"
            dist = root / "dist"
            write_maven_repo(repo, [("dev.blengine", "bleng", "1.2.3")])
            package_dist.package_maven([repo], dist)
            directories = package_dist.dist_packages(dist)
            release = package_dist._write_release(
                directories,
                dist / "release" / "1.2.3",
                "1.2.3",
                changelog_root=root,
            )
            report = (release / "RELEASE.md").read_text(encoding="utf-8")
            self.assertIn("## What's Changed", report)
            self.assertIn("Added SwiftPM binary delivery.", report)
            self.assertIn("<details>", report)
            self.assertIn("<summary>中文更新说明（点击展开）</summary>", report)
            self.assertIn("新增 SwiftPM 二进制交付。", report)
            self.assertIn(
                "https://github.com/VIDLG/blengine/compare/v1.2.2...v1.2.3", report
            )
            self.assertIn(
                "<summary>Artifacts, Checksums &amp; Installation</summary>", report
            )
            self.assertNotIn("Attach every file in this directory", report)
            self.assertLess(
                report.index("## What's Changed"),
                report.index(
                    "<summary>Artifacts, Checksums &amp; Installation</summary>"
                ),
            )

    def test_repository_changelogs_are_valid_and_match_version(self) -> None:
        version = (
            (changelog.PROJECT_ROOT / "VERSION").read_text(encoding="utf-8").strip()
        )
        self.assertEqual(
            changelog.check_changelog_sync(version, root=changelog.PROJECT_ROOT),
            [],
        )


if __name__ == "__main__":
    unittest.main()
