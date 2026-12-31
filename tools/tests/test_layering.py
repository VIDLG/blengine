"""The tier edges: no package tier may reach a lane that runs a binary.

The ownership rule is one-way (`crates`/`backends` ← `integrations` ← apps, and `frontends`
consumes packages), so a path dependency pointing the wrong way is a layering bug, not a
convenience. Test doubles are their own tier: `testkits/` is reusable test-only Rust code, never a
product library and never a test lane. This guard reads every `Cargo.toml` and the frontend's path
aliases and fails on:

* `crates/`, `backends/`, `integrations/` or `frontends/` depending on `examples/` or
  `tests/consumers/`;
* `integrations/` or `frontends/` reaching `tests/` at all (a reusable tier carrying test lanes);
* `crates/`, `backends/`, `integrations/`, `frontends/`, `examples/` or `tests/consumers/` reaching
  `testkits/` anywhere except `[dev-dependencies]` — a test double must never be a normal edge;
* `testkits/` depending on anything but `crates/`, `backends/in-memory` and other `testkits/`;
* `apps/` depending on `examples/` or `tests/`, or a library depending on `apps/`;
* `examples/` depending on `tests/`;
* `tests/consumers/` depending on `examples/` (consumers must stay self-contained);
* any path dependency pointing outside the repository.

It is deliberately about *declared* dependencies, not every string: prose and comments may name a
lane, and a doc link is not an edge. A path may be written in the member or once in
`[workspace.dependencies]` and inherited with `workspace = true`; both are expanded here, because a
refactor that centralises the paths must not turn this guard into a no-op.
"""

from __future__ import annotations

import json
import re
import unittest
from dataclasses import dataclass
from functools import cache
from pathlib import Path
from typing import Any

import tomllib

ROOT = Path(__file__).resolve().parents[2]
SKIP_PARTS = {
    ".work",
    "target",
    "node_modules",
    "gen",
    "spikes",
    "archive",
    ".git",
    ".pixi",
    "dist",
}

# Tiers that may name a testkit in `[dependencies]` at all. A sample links one on purpose (its
# `--backend fake` is the offline harness); a consumer may gate it behind its own feature; an
# adapter may carry it **only** behind an off-by-default feature, so no host app inherits a test
# double by installing the adapter. `crates/`, `backends/` and `frontends/` never do.
TESTKIT_NORMAL_DEP_TIERS = {"examples", "integrations", "tests/consumers"}


@dataclass(frozen=True)
class Edge:
    """One declared dependency that names a directory, and the table that declares it.

    `target` is already resolved: repository-relative, or absolute when it points outside the
    repository.
    """

    table: str
    name: str
    target: str
    optional: bool


def cargo_files() -> list[Path]:
    found: list[Path] = []
    for path in ROOT.rglob("Cargo.toml"):
        relative = path.relative_to(ROOT)
        if SKIP_PARTS & set(relative.parts):
            continue
        found.append(path)
    return sorted(found)


def tier_of(relative: Path) -> str:
    parts = relative.parts
    if not parts:
        return "root"
    if len(parts) > 1 and parts[0] == "tests":
        return f"tests/{parts[1]}"
    return parts[0]


@cache
def shared_dependencies(workspace_root: Path) -> dict[str, Any]:
    """The `[workspace.dependencies]` table a manifest inherits from."""
    document = tomllib.loads(
        (workspace_root / "Cargo.toml").read_text(encoding="utf-8")
    )
    section = document.get("workspace", {}).get("dependencies")
    return section if isinstance(section, dict) else {}


def resolve_edge(
    manifest: Path,
    workspace_root: Path,
    name: str,
    spec: dict[str, Any],
    shared: dict[str, Any],
) -> tuple[str, bool] | None:
    """`(target, optional)` for one dependency, or `None` when it names no directory.

    `target` is repository-relative, or absolute when the dependency points outside the
    repository. An inherited entry takes its `path` from the workspace table, where it is relative
    to the workspace root rather than to the member that asks for it.
    """
    optional = bool(spec.get("optional"))
    target = spec.get("path")
    base = manifest.parent
    if not isinstance(target, str):
        if spec.get("workspace") is not True:
            return None
        declared = shared.get(name)
        if not isinstance(declared, dict):
            return None
        optional = optional or bool(declared.get("optional"))
        target = declared.get("path")
        if not isinstance(target, str):
            return None  # a registry version inherited by name: no directory to check
        base = workspace_root
    resolved = (base / target).resolve()
    try:
        return resolved.relative_to(ROOT).as_posix(), optional
    except ValueError:
        return resolved.as_posix(), optional


def _collect_edges(
    path: Path,
    workspace_root: Path,
    table_label: str,
    section: Any,
    shared: dict[str, Any],
    edges: list[Edge],
) -> None:
    if not isinstance(section, dict):
        return
    for name, spec in section.items():
        if not isinstance(spec, dict):
            continue
        edge = resolve_edge(path, workspace_root, str(name), spec, shared)
        if edge is not None:
            target, optional = edge
            edges.append(Edge(table_label, str(name), target, optional))


def dependencies(path: Path) -> list[Edge]:
    """Every dependency that names a directory, with the table and `optional` flag that declare it."""
    document = tomllib.loads(path.read_text(encoding="utf-8"))
    # A manifest that declares its own `[workspace]` is the root of a standalone workspace (the
    # Tauri hosts, which keep the Tauri graph out of the repository's lock file); everything else
    # inherits from this repository. A member never inherits from a *sibling* workspace.
    workspace_root = path.parent if "workspace" in document else ROOT
    shared = shared_dependencies(workspace_root)
    edges: list[Edge] = []
    for table in ("dependencies", "dev-dependencies", "build-dependencies"):
        _collect_edges(path, workspace_root, table, document.get(table), shared, edges)
    target_section = document.get("target")
    if isinstance(target_section, dict):
        for target_tables in target_section.values():
            if not isinstance(target_tables, dict):
                continue
            for table in ("dependencies", "dev-dependencies", "build-dependencies"):
                _collect_edges(
                    path,
                    workspace_root,
                    table,
                    target_tables.get(table),
                    shared,
                    edges,
                )
    return edges


def default_features(path: Path) -> set[str]:
    """The entries of `[features] default`, i.e. what every consumer inherits."""
    document = tomllib.loads(path.read_text(encoding="utf-8"))
    features: Any = document.get("features")
    if not isinstance(features, dict):
        return set()
    default = features.get("default")
    if not isinstance(default, list):
        return set()
    return {str(entry) for entry in default}


class LayeringTests(unittest.TestCase):
    def test_no_package_tier_reaches_an_app_or_a_consumer(self) -> None:
        problems: list[str] = []
        for path in cargo_files():
            owner = path.relative_to(ROOT)
            tier = tier_of(owner)
            enabled_by_default = default_features(path)
            for edge in dependencies(path):
                resolved = edge.target
                where = f"{owner.as_posix()} [{edge.table}] {edge.name} → {resolved}"
                if Path(resolved).is_absolute() or not (ROOT / resolved).exists():
                    problems.append(f"{where}: the target is not in this repository")
                    continue
                if tier in {"crates", "backends", "integrations", "frontends", "apps"}:
                    if resolved.startswith(("apps/", "examples/", "tests/consumers/")):
                        problems.append(
                            f"{where}: a package tier may not depend on an app lane"
                        )
                    elif resolved.startswith("tests/"):
                        problems.append(
                            f"{where}: a package tier may not reach the tests tree; move the "
                            "double to testkits/"
                        )
                if (
                    resolved.startswith("testkits/")
                    and edge.table != "dev-dependencies"
                ):
                    if tier not in TESTKIT_NORMAL_DEP_TIERS:
                        problems.append(f"{where}: a testkit is dev-only for {tier}")
                    elif tier == "integrations":
                        if not edge.optional:
                            problems.append(
                                f"{where}: an adapter may carry a testkit only as an optional "
                                "dependency"
                            )
                        elif edge.name in enabled_by_default or (
                            f"dep:{edge.name}" in enabled_by_default
                        ):
                            problems.append(
                                f"{where}: a testkit must not be enabled by a default feature"
                            )
                if tier == "testkits" and not resolved.startswith(
                    ("crates/", "testkits/", "backends/in-memory")
                ):
                    problems.append(
                        f"{where}: a testkit may depend on crates/, backends/in-memory and testkits/ only"
                    )
                if resolved == "tools/bleng-dev-mcp" and not (
                    owner.as_posix() == "apps/bleng-cli/Cargo.toml"
                    and edge.optional
                    and not enabled_by_default
                ):
                    problems.append(
                        f"{where}: developer MCP is an opt-in CLI extension only"
                    )
                if tier == "examples" and resolved.startswith("tests/"):
                    problems.append(f"{where}: a sample may not depend on a test lane")
                if tier == "tests/consumers" and resolved.startswith("examples/"):
                    problems.append(f"{where}: a consumer must be self-contained")
                if edge.table != "dev-dependencies":
                    if owner.as_posix().startswith(
                        (
                            "crates/bleng-core/",
                            "crates/bleng-backend-kit/",
                        )
                    ) and (
                        resolved.startswith("backends/")
                        or resolved
                        in {
                            "crates/bleng",
                            "crates/bleng-wire",
                            "crates/bleng-server",
                            "crates/bleng-client",
                            "crates/bleng-mcp",
                            "crates/bleng-ffi",
                        }
                    ):
                        problems.append(
                            f"{where}: L0/L1 contract/primitive crate must not depend upward"
                        )
                    if tier == "backends" and resolved not in {
                        "crates/bleng-core",
                        "crates/bleng-backend-kit",
                    }:
                        problems.append(
                            f"{where}: backend crate may depend on bleng-core and bleng-backend-kit only"
                        )
                    if owner.as_posix().startswith("crates/bleng/") and resolved in {
                        "crates/bleng-wire",
                        "crates/bleng-server",
                        "crates/bleng-client",
                        "crates/bleng-mcp",
                        "crates/bleng-ffi",
                    }:
                        problems.append(
                            f"{where}: L2 engine crate bleng must not depend upward on L3 crates"
                        )
                    if (
                        owner.as_posix().startswith("crates/bleng-mcp/")
                        and resolved != "crates/bleng-client"
                    ):
                        problems.append(f"{where}: MCP must use only the typed client")
                    if owner.as_posix().startswith(
                        "crates/bleng-server/"
                    ) and resolved in {"crates/bleng-client", "crates/bleng-mcp"}:
                        problems.append(
                            f"{where}: server must be independent of clients"
                        )
                    if owner.as_posix().startswith(
                        "integrations/tauri-plugin-bleng/"
                    ) and resolved in {
                        "crates/bleng-wire",
                        "crates/bleng-server",
                        "crates/bleng-client",
                        "crates/bleng-mcp",
                    }:
                        problems.append(
                            f"{where}: tauri-plugin-bleng must not depend on daemon wire/server crates"
                        )
        self.assertEqual(problems, [], "\n".join(problems))

    def test_the_frontend_aliases_only_into_packages(self) -> None:
        problems: list[str] = []
        for tsconfig in sorted(ROOT.glob("frontends/*/tsconfig.json")):
            document = json.loads(tsconfig.read_text(encoding="utf-8"))
            paths = document.get("compilerOptions", {}).get("paths", {})
            for alias, targets in paths.items():
                for target in targets:
                    if (
                        "/apps/" in target
                        or "/examples/" in target
                        or "/tests/" in target
                        or "/testkits/" in target
                    ):
                        problems.append(f"{tsconfig.name}: {alias} → {target}")
        self.assertEqual(problems, [], "\n".join(problems))

    def test_the_alias_sources_do_not_import_a_lane(self) -> None:
        # All React hosts resolve these shared sources by alias, so a reverse
        # import could compile locally but silently require a particular host.
        problems: list[str] = []
        pattern = re.compile(
            r"from\s+[\"'][^\"']*(apps/|examples/|tests/consumers/|testkits/)[^\"']*[\"']"
        )
        roots = ("dashboard/src", "workbench-ui/src", "scene-contract")
        for source in sorted(
            path
            for root in roots
            for path in (ROOT / "frontends" / root).rglob("*.ts*")
        ):
            for match in pattern.finditer(source.read_text(encoding="utf-8")):
                problems.append(
                    f"{source.relative_to(ROOT).as_posix()}: {match.group(0)}"
                )
        self.assertEqual(problems, [], "\n".join(problems))


if __name__ == "__main__":
    unittest.main()
