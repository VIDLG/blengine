"""Keep exploratory spike code out of production runtime and Cargo dependency graphs."""

from __future__ import annotations

import ast
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# Tests, reports, and Just/CI validation commands may use spikes. These roots are production
# source/dependency surfaces and must remain consumable without the exploratory tree.
PYTHON_ROOTS = (
    ROOT / "apps",
    ROOT / "tools",
    ROOT / "examples",
    ROOT / "frontends",
    ROOT / "integrations",
    ROOT / "tests/consumers",
)
RUST_ROOTS = (
    ROOT / "apps",
    ROOT / "backends",
    ROOT / "crates",
    ROOT / "examples",
    ROOT / "integrations",
    ROOT / "tests/consumers",
)


def _imports(path: Path) -> set[str]:
    tree = ast.parse(path.read_text(encoding="utf-8"))
    names: set[str] = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            names.update(alias.name for alias in node.names)
        elif isinstance(node, ast.ImportFrom) and node.module:
            names.add(node.module)
    return names


def _python_sources(root: Path):
    for path in root.rglob("*.py"):
        if (
            "tests" in path.parts
            or "spikes" in path.parts
            or "__pycache__" in path.parts
        ):
            continue
        yield path


def _cargo_manifests(root: Path):
    for path in root.rglob("Cargo.toml"):
        if "spikes" not in path.parts:
            yield path


class ProductionDependencyTests(unittest.TestCase):
    def test_production_python_sources_do_not_import_spikes(self) -> None:
        for root in PYTHON_ROOTS:
            for path in _python_sources(root):
                with self.subTest(path=path.relative_to(ROOT)):
                    self.assertFalse(
                        any(
                            name == "spikes" or name.startswith("spikes.")
                            for name in _imports(path)
                        ),
                        f"production Python source imports exploratory spikes: {path.relative_to(ROOT)}",
                    )

    def test_production_cargo_manifests_do_not_use_spike_path_dependencies(
        self,
    ) -> None:
        path_dependency = re.compile(r"(?:path|workspace)\s*=\s*['\"]?[^\n]*spikes/")
        for root in RUST_ROOTS:
            for path in _cargo_manifests(root):
                with self.subTest(path=path.relative_to(ROOT)):
                    self.assertIsNone(
                        path_dependency.search(path.read_text(encoding="utf-8")),
                        f"production Cargo manifest depends on spikes: {path.relative_to(ROOT)}",
                    )


if __name__ == "__main__":
    unittest.main()
