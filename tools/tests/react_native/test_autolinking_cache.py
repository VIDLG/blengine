"""The autolinking-cache guard: a stale cache is named, and cleared only when allowed."""

from __future__ import annotations

import json
import os
import tempfile
import unittest
from pathlib import Path

from tools.react_native import autolinking_cache


def _write_cache(root: Path, *, module_path: Path) -> Path:
    """One cache in the shape RN writes: roots plus a per-platform ``sourceDir``."""
    generated = root / "android" / "build" / "generated" / "autolinking"
    generated.mkdir(parents=True)
    cache = generated / "autolinking.json"
    cache.write_text(
        json.dumps(
            {
                "root": str(root / "tests" / "consumers" / "react-native-bleng"),
                "reactNativePath": str(root / "node_modules" / "react-native"),
                "dependencies": {
                    "@blengine/react-native-bleng": {
                        "root": str(
                            root / "node_modules" / "@blengine" / "react-native-bleng"
                        ),
                        "platforms": {
                            "android": {"sourceDir": str(module_path / "android")},
                        },
                    }
                },
            }
        ),
        encoding="utf-8",
    )
    return cache


class AutolinkingCacheTests(unittest.TestCase):
    def test_absent_cache_is_not_a_failure(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.assertEqual(
                autolinking_cache.stale_paths(root / "missing.json", root), []
            )

    def test_fresh_cache_reports_nothing_and_is_kept(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            cache = _write_cache(root, module_path=root / "node_modules" / "dep")
            self.assertEqual(autolinking_cache.stale_paths(cache, root), [])
            self.assertEqual(
                autolinking_cache.main(["--cache", str(cache), "--root", str(root)]),
                0,
            )
            self.assertTrue(cache.is_file())

    def test_a_workspace_package_outside_the_consumer_directory_is_inside_the_checkout(
        self,
    ) -> None:
        """`node_modules/@blengine/…` links into `integrations/`; that is not a move."""
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            cache = _write_cache(
                root, module_path=root / "integrations" / "react-native-bleng"
            )
            self.assertEqual(autolinking_cache.stale_paths(cache, root), [])

    def test_a_symlinked_module_is_judged_by_the_cached_path_not_its_target(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            target = root / "integrations" / "react-native-bleng"
            target.mkdir(parents=True)
            link = root / "node_modules" / "@blengine" / "react-native-bleng"
            link.parent.mkdir(parents=True)
            os.symlink(target, link)
            cache = _write_cache(root, module_path=link)
            self.assertEqual(autolinking_cache.stale_paths(cache, root), [])

    def test_stale_cache_is_named_and_cleared(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            cache = _write_cache(
                root, module_path=Path("/old/checkout/node_modules/dep")
            )
            stale = autolinking_cache.stale_paths(cache, root)
            self.assertEqual(stale, ["/old/checkout/node_modules/dep/android"])
            self.assertEqual(
                autolinking_cache.main(["--cache", str(cache), "--root", str(root)]),
                0,
            )
            self.assertFalse(
                cache.parent.exists(), "the generated directory is removed"
            )

    def test_check_only_refuses_and_keeps_the_cache(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            cache = _write_cache(
                root, module_path=Path("/old/checkout/node_modules/dep")
            )
            self.assertEqual(
                autolinking_cache.main(
                    ["--cache", str(cache), "--root", str(root), "--check-only"]
                ),
                1,
            )
            self.assertTrue(cache.is_file())

    def test_a_sibling_prefix_is_not_inside_the_checkout(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "blengine"
            root.mkdir()
            cache = _write_cache(
                root, module_path=Path(str(root) + "-old/node_modules/dep")
            )
            self.assertEqual(
                autolinking_cache.stale_paths(cache, root),
                [str(root) + "-old/node_modules/dep/android"],
            )


if __name__ == "__main__":
    unittest.main()
