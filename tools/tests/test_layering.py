"""The tier edges: no package tier may reach a lane that runs a binary.

The ownership rule is one-way (`crates`/`platforms` ← `integrations` ← apps, and `frontends`
consumes packages), so a path dependency pointing the wrong way is a layering bug, not a
convenience. Test doubles are their own tier: `testkits/` is reusable test-only Rust code, never a
product library and never a test lane. This guard reads every `Cargo.toml` and the frontend's path
aliases and fails on:

* `crates/`, `platforms/`, `integrations/` or `frontends/` depending on `examples/` or
  `tests/consumers/`;
* `integrations/` or `frontends/` reaching `tests/` at all (a reusable tier carrying test lanes);
* `crates/`, `platforms/`, `integrations/`, `frontends/`, `examples/` or `tests/consumers/` reaching
  `testkits/` anywhere except `[dev-dependencies]` — a test double must never be a normal edge;
* `testkits/` depending on anything but `crates/` and other `testkits/`;
* `examples/` depending on `tests/`;
* `tests/consumers/` depending on `examples/` (consumers must stay self-contained);
* any path dependency pointing outside the repository.

It is deliberately about *declared* dependencies, not every string: prose and comments may name a
lane, and a doc link is not an edge.
"""

from __future__ import annotations

import json
import re
import unittest
from dataclasses import dataclass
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
# double by installing the adapter. `crates/`, `platforms/` and `frontends/` never do.
TESTKIT_NORMAL_DEP_TIERS = {"examples", "integrations", "tests/consumers"}


@dataclass(frozen=True)
class Edge:
    """One declared path dependency and the table that declares it."""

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


def dependencies(path: Path) -> list[Edge]:
    """Every path dependency, with the table and `optional` flag that declare it."""
    document = tomllib.loads(path.read_text(encoding="utf-8"))
    edges: list[Edge] = []
    for table in ("dependencies", "dev-dependencies", "build-dependencies"):
        section: Any = document.get(table)
        if not isinstance(section, dict):
            continue
        for name, spec in section.items():
            if isinstance(spec, dict) and isinstance(spec.get("path"), str):
                edges.append(
                    Edge(table, str(name), spec["path"], bool(spec.get("optional")))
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


def resolve(owner: Path, target: str) -> str:
    """The repository-relative directory a path dependency points at."""
    resolved = (owner.parent / target).resolve()
    try:
        return resolved.relative_to(ROOT).as_posix()
    except ValueError:
        return resolved.as_posix()


class LayeringTests(unittest.TestCase):
    def test_no_package_tier_reaches_an_app_or_a_consumer(self) -> None:
        problems: list[str] = []
        for path in cargo_files():
            owner = path.relative_to(ROOT)
            tier = tier_of(owner)
            enabled_by_default = default_features(path)
            for edge in dependencies(path):
                resolved = resolve(owner, edge.target)
                where = f"{owner.as_posix()} [{edge.table}] {edge.name} → {resolved}"
                if not (ROOT / resolved).exists() and not resolved.startswith("/"):
                    problems.append(f"{where}: the target is not in this repository")
                    continue
                if tier in {"crates", "platforms", "integrations", "frontends"}:
                    if resolved.startswith(("examples/", "tests/consumers/")):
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
                    ("crates/", "testkits/")
                ):
                    problems.append(
                        f"{where}: a testkit may depend on crates/ and testkits/ only"
                    )
                if tier == "examples" and resolved.startswith("tests/"):
                    problems.append(f"{where}: a sample may not depend on a test lane")
                if tier == "tests/consumers" and resolved.startswith("examples/"):
                    problems.append(f"{where}: a consumer must be self-contained")
        self.assertEqual(problems, [], "\n".join(problems))

    def test_the_frontend_aliases_only_into_packages(self) -> None:
        problems: list[str] = []
        for tsconfig in sorted(ROOT.glob("frontends/*/tsconfig.json")):
            document = json.loads(tsconfig.read_text(encoding="utf-8"))
            paths = document.get("compilerOptions", {}).get("paths", {})
            for alias, targets in paths.items():
                for target in targets:
                    if (
                        "/examples/" in target
                        or "/tests/" in target
                        or "/testkits/" in target
                    ):
                        problems.append(f"{tsconfig.name}: {alias} → {target}")
        self.assertEqual(problems, [], "\n".join(problems))

    def test_the_alias_sources_do_not_import_a_lane(self) -> None:
        # The dashboard consumes its two packages by source alias; an import that reached
        # `examples/`, `tests/` or `testkits/` would compile here and break the package the moment
        # it ships.
        problems: list[str] = []
        pattern = re.compile(
            r"from\s+[\"'][^\"']*(examples/|tests/consumers/|testkits/)[^\"']*[\"']"
        )
        for source in sorted((ROOT / "frontends/dashboard/src").rglob("*.ts*")):
            for match in pattern.finditer(source.read_text(encoding="utf-8")):
                problems.append(
                    f"{source.relative_to(ROOT).as_posix()}: {match.group(0)}"
                )
        self.assertEqual(problems, [], "\n".join(problems))


if __name__ == "__main__":
    unittest.main()
