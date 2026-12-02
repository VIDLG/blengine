"""The Tauri lane's three workspaces: isolated from the core lock, consistent where they overlap.

`integrations/tauri-plugin-bleng`, `examples/tauri-quickstart` and `tests/consumers/tauri-bleng`
each declare their own `[workspace]`. That is what keeps the ~300-crate Tauri graph out of the
repository's 223-package `Cargo.lock`, and it is also why none of them may use `workspace = true`:
Cargo inherits a `path`, a version or a feature set only from the workspace a manifest *belongs*
to, and a manifest that declares `[workspace]` is its own — never the repository's. The isolation
is therefore paid for with three copies of the same few external specs, and this module keeps that
price from turning into drift:

* each root still declares `[workspace]`, and the repository's own `members` still exclude it — a
  root that quietly became a member would pull the whole Tauri graph into the lean lock;
* the three agree on the spec of every dependency they share in the same table, so the plugin and
  the app that compiles it cannot end up requiring different `tauri`/`tokio` lines;
* none of them ignores `Cargo.lock`. The lane's gates run `--locked` (`just tauri::plugin-*`,
  `workbench-*`, `quickstart-*`), and a lock that is not in the tree would leave "the gate passed"
  describing whatever resolved that day.

This is not a tier rule: `tools/tests/test_layering.py` owns the edges between package tiers from
the same manifests. This module is about the lane's own build shape.
"""

from __future__ import annotations

import unittest
from pathlib import Path
from typing import Any

import tomllib

ROOT = Path(__file__).resolve().parents[2]

# The three standalone workspaces of the Tauri lane, in the order they are documented.
TAURI_ROOTS = (
    Path("integrations/tauri-plugin-bleng"),
    Path("examples/tauri-quickstart"),
    Path("tests/consumers/tauri-bleng"),
)

DEPENDENCY_TABLES = ("dependencies", "dev-dependencies", "build-dependencies")


def manifest(directory: Path) -> dict[str, Any]:
    """The parsed `Cargo.toml` of one lane root."""
    return tomllib.loads((ROOT / directory / "Cargo.toml").read_text(encoding="utf-8"))


def repository_members() -> set[Path]:
    """Every directory the repository's own workspace lists as a member."""
    document = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    members: list[str] = document["workspace"]["members"]
    return {(ROOT / member).resolve() for member in members}


def external_specs(directory: Path) -> dict[tuple[str, str], Any]:
    """`(table, name) -> spec` for every dependency that comes from the registry.

    A `path` dependency is a lane's own crate: `test_layering.py` judges those by tier and
    destination, and they are expected to differ between a plugin and an app.
    """
    specs: dict[tuple[str, str], Any] = {}
    document = manifest(directory)
    for table in DEPENDENCY_TABLES:
        section = document.get(table)
        if not isinstance(section, dict):
            continue
        for name, spec in section.items():
            from_registry = isinstance(spec, str) or (
                isinstance(spec, dict) and "path" not in spec
            )
            if from_registry:
                specs[(table, str(name))] = spec
    return specs


class TauriWorkspaceTests(unittest.TestCase):
    def test_each_root_is_its_own_workspace(self) -> None:
        problems: list[str] = []
        members = repository_members()
        for directory in TAURI_ROOTS:
            if "workspace" not in manifest(directory):
                problems.append(
                    f"{directory}: declares no [workspace], so the repository root adopts it and "
                    "the lean Cargo.lock gains the whole Tauri graph"
                )
            if (ROOT / directory).resolve() in members:
                problems.append(
                    f"{directory}: listed in the repository's [workspace] members"
                )
        self.assertEqual(problems, [], "\n".join(problems))

    def test_shared_dependencies_agree(self) -> None:
        problems: list[str] = []
        seen: dict[tuple[str, str], tuple[Path, Any]] = {}
        for directory in TAURI_ROOTS:
            for key, spec in external_specs(directory).items():
                table, name = key
                if key in seen:
                    where, previous = seen[key]
                    if previous != spec:
                        problems.append(
                            f"[{table}] {name}: {where} declares {previous!r}, "
                            f"{directory} declares {spec!r}"
                        )
                else:
                    seen[key] = (directory, spec)
        self.assertEqual(problems, [], "\n".join(problems))

    def test_no_root_ignores_its_lock(self) -> None:
        problems: list[str] = []
        for directory in TAURI_ROOTS:
            ignore = ROOT / directory / ".gitignore"
            if not ignore.exists():
                continue
            for line in ignore.read_text(encoding="utf-8").splitlines():
                if line.strip().lstrip("/") == "Cargo.lock":
                    problems.append(
                        f"{directory}/.gitignore ignores Cargo.lock; this workspace's gates run "
                        "with --locked, so the lock has to be in the tree"
                    )
        self.assertEqual(problems, [], "\n".join(problems))


if __name__ == "__main__":
    unittest.main()
