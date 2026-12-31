"""Line counting for the shipped source surface; no build, no device, no network."""

from __future__ import annotations

import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path

from tools.loc import (
    DEFAULT_EXTENSIONS,
    DEFAULT_ROOTS,
    collect,
    count_lines,
    is_test_source,
    main,
    summarize,
)


class TestSourceShapeTests(unittest.TestCase):
    def test_test_sources_are_recognised_by_directory_and_by_suffix(self) -> None:
        for relative in (
            Path("src/tests/actor.rs"),
            Path("tests/rf_scan.rs"),
            Path("src/runtime/reservations/tests/mod.rs"),
            Path("benches/scan.rs"),
            Path("src/backend_tests.rs"),
            Path("src/export_test.rs"),
            Path("src/failure.test.ts"),
            Path("src/transport.spec.tsx"),
        ):
            with self.subTest(relative=relative):
                self.assertTrue(is_test_source(relative))
        for relative in (Path("src/backend.rs"), Path("src/contract/mod.rs")):
            with self.subTest(relative=relative):
                self.assertFalse(is_test_source(relative))

    def test_count_lines_drops_blank_and_line_comment_lines(self) -> None:
        source = "fn main() {\n    // a comment\n\n    let x = 1; // trailing\n}\n"
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory, "sample.rs")
            path.write_text(source, encoding="utf-8")
            self.assertEqual(count_lines(path), (5, 3))


class DefaultScopeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.collected = collect(DEFAULT_ROOTS, DEFAULT_EXTENSIONS)
        cls.production = [source for source in cls.collected if not source.is_test]
        cls.tests = [source for source in cls.collected if source.is_test]

    def test_production_and_test_populations_partition_the_scope(self) -> None:
        self.assertEqual(len(self.production) + len(self.tests), len(self.collected))
        self.assertTrue(self.production)
        self.assertTrue(self.tests)
        for source in self.production:
            self.assertFalse(is_test_source(source.path), source.path)

    def test_no_counted_file_lives_in_a_generated_tree(self) -> None:
        for source in self.collected:
            self.assertNotIn("target", source.path.parts, source.path)
            self.assertNotIn("node_modules", source.path.parts, source.path)
            self.assertTrue(source.path.is_file(), source.path)

    def test_every_package_label_names_a_real_package(self) -> None:
        # The failure this guards: caching the scope-root fallback under the project root
        # labelled every manifest-less file `.` and hid which package owned it.
        labels = {source.package for source in self.collected}
        self.assertNotIn(".", labels)
        for label in (
            "apps/bleng-cli",
            "crates/bleng-client",
            "crates/bleng-mcp",
            "crates/bleng",
            "backends/apple",
            "integrations/tauri-plugin-bleng",
        ):
            self.assertIn(label, labels)

    def test_summary_totals_match_the_counted_files(self) -> None:
        summary = summarize(self.production)
        self.assertEqual(summary["files"], len(self.production))
        self.assertEqual(summary["total"], sum(s.total for s in self.production))
        self.assertEqual(summary["code"], sum(s.code for s in self.production))
        for entry in summary["packages"].values():
            self.assertLessEqual(entry["code"], entry["total"])

    def test_json_report_carries_both_populations_with_file_lists(self) -> None:
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream):
            self.assertEqual(main(["--json"]), 0)
        document = json.loads(stream.getvalue())
        self.assertEqual(document["roots"], list(DEFAULT_ROOTS))
        production = document["production"]
        tests = document["tests"]
        self.assertEqual(production["files"], len(production["file_list"]))
        self.assertEqual(tests["files"], len(tests["file_list"]))
        self.assertEqual(production["total"], summarize(self.production)["total"])
        self.assertEqual(tests["total"], summarize(self.tests)["total"])


if __name__ == "__main__":
    unittest.main()
