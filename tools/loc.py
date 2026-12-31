"""Count shipped source lines per package and per file, excluding tests.

The question this answers is "how big is the code we ship", so the default scope is the
published Rust surface (`apps/`, `crates/`, `backends/`, `integrations/tauri-plugin-bleng/src`) and every
test source in that scope is counted separately instead of silently folded in. Test sources are
the shapes this repository actually uses: a `tests/` directory at any depth and the sibling
`*_tests.rs` modules the production files attach with `#[cfg(test)] #[path = ...]`.

Counting is deliberately plain: `total` is every line, `code` drops blank lines and lines whose
first non-space characters are `//`. Block comments and doc-comment bodies therefore stay in
`code`; the two numbers are a size signal, not a semantic measure.
"""

from __future__ import annotations

import argparse
import json
from dataclasses import dataclass
from pathlib import Path
from typing import TypedDict

PROJECT_ROOT = Path(__file__).resolve().parents[1]

#: The Rust surface BLEngine ships as packages (`PLAN.md` §1.6).
DEFAULT_ROOTS = ("apps", "crates", "backends", "integrations/tauri-plugin-bleng/src")
DEFAULT_EXTENSIONS = (".rs",)

#: Generated or vendored trees that never hold first-party source.
IGNORED_DIRECTORY_NAMES = frozenset(
    {
        ".cxx",
        ".dart_tool",
        ".gradle",
        ".kotlin",
        ".pixi",
        ".symlinks",
        ".work",
        "Pods",
        "build",
        "dist",
        "node_modules",
        "target",
    }
)

#: Directories whose sources exist to test or measure other sources.
TEST_DIRECTORY_NAMES = frozenset({"benches", "test", "tests"})

#: Sibling white-box test modules (`AGENTS.md`: `*_tests.rs` or `src/tests/`) plus the
#: `.test.ts` / `.spec.ts` shapes the front ends use.
TEST_FILE_SUFFIXES = ("_test", "_tests", ".test", ".spec")


@dataclass(frozen=True)
class SourceFile:
    """One counted file: where it is, which package owns it, and its two line counts."""

    path: Path
    package: str
    total: int
    code: int
    is_test: bool


def is_test_source(relative: Path) -> bool:
    """Report whether a root-relative path is test or benchmark source."""
    if TEST_DIRECTORY_NAMES.intersection(relative.parent.parts):
        return True
    return relative.stem.endswith(TEST_FILE_SUFFIXES)


def count_lines(path: Path) -> tuple[int, int]:
    """Return `(total, code)` for one file; `code` drops blank and `//` comment lines."""
    total = 0
    code = 0
    with path.open("r", encoding="utf-8", errors="replace") as stream:
        for line in stream:
            total += 1
            stripped = line.strip()
            if stripped and not stripped.startswith("//"):
                code += 1
    return total, code


#: Manifests that name a package: a Rust crate, Node package, or Dart/Flutter package.
PACKAGE_MANIFESTS = ("Cargo.toml", "package.json", "pubspec.yaml")


def _package_of(path: Path, root: str, cache: dict[Path, str]) -> str:
    """Name the nearest ancestor holding a package manifest, else the scope root.

    Only manifest hits are cached: a miss depends on `root`, so caching it would label every
    later file with the first fallback. The project root's own manifest does not name a package,
    so a file with no manifest below it falls back to the scope root it was counted under.
    """
    directory = path.parent
    while directory != PROJECT_ROOT and directory.parent != directory:
        cached = cache.get(directory)
        if cached is not None:
            return cached
        if any((directory / manifest).is_file() for manifest in PACKAGE_MANIFESTS):
            label = directory.relative_to(PROJECT_ROOT).as_posix()
            cache[directory] = label
            return label
        directory = directory.parent
    return root


def collect(
    roots: tuple[str, ...],
    extensions: tuple[str, ...],
) -> list[SourceFile]:
    """Count every first-party source file under `roots`, tagging test sources."""
    packages: dict[Path, str] = {}
    collected: list[SourceFile] = []
    for root in roots:
        base = PROJECT_ROOT / root
        if not base.is_dir():
            raise FileNotFoundError(f"scope root is not a directory: {root}")
        for path in sorted(base.rglob("*")):
            if not path.is_file() or path.suffix not in extensions:
                continue
            relative = path.relative_to(base)
            if IGNORED_DIRECTORY_NAMES.intersection(relative.parts):
                continue
            total, code = count_lines(path)
            collected.append(
                SourceFile(
                    path=path.relative_to(PROJECT_ROOT),
                    package=_package_of(path, root, packages),
                    total=total,
                    code=code,
                    is_test=is_test_source(relative),
                )
            )
    return collected


class PackageCount(TypedDict):
    """Line counts for one package."""

    files: int
    total: int
    code: int


class Population(TypedDict):
    """Line counts for one population (production or test) across all packages."""

    files: int
    total: int
    code: int
    packages: dict[str, PackageCount]


def summarize(files: list[SourceFile]) -> Population:
    """Aggregate one population into per-package and overall totals."""
    packages: dict[str, PackageCount] = {}
    for source in files:
        entry = packages.setdefault(source.package, {"files": 0, "total": 0, "code": 0})
        entry["files"] += 1
        entry["total"] += source.total
        entry["code"] += source.code
    return {
        "files": len(files),
        "total": sum(source.total for source in files),
        "code": sum(source.code for source in files),
        "packages": packages,
    }


def _report(
    population: Population, files: list[SourceFile], per_file: bool
) -> list[str]:
    width = 40
    if per_file:
        width = max(
            width,
            max((len(source.path.as_posix()) for source in files), default=0) + 2,
        )
    lines = [f"{'package':<{width}} {'files':>6} {'total':>8} {'code':>8}"]
    for package, entry in sorted(
        population["packages"].items(), key=lambda item: (-item[1]["total"], item[0])
    ):
        lines.append(
            f"{package:<{width}} {entry['files']:>6} {entry['total']:>8} {entry['code']:>8}"
        )
        if per_file:
            for source in sorted(
                (source for source in files if source.package == package),
                key=lambda source: (-source.total, source.path.as_posix()),
            ):
                lines.append(
                    f"  {source.path.as_posix():<{width - 2}} "
                    f"{'':>6} {source.total:>8} {source.code:>8}"
                )
    lines.append(
        f"{'total':<{width}} {population['files']:>6} "
        f"{population['total']:>8} {population['code']:>8}"
    )
    return lines


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--root",
        dest="roots",
        action="append",
        metavar="PATH",
        help="scope root relative to the project root (repeatable; defaults to the shipped Rust surface)",
    )
    parser.add_argument(
        "--ext",
        dest="extensions",
        action="append",
        metavar="EXT",
        help="file extension to count, such as .ts (repeatable; defaults to .rs)",
    )
    parser.add_argument(
        "--files",
        action="store_true",
        help="list every counted file under its package",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="emit machine-readable JSON instead of the table",
    )
    arguments = parser.parse_args(argv)

    roots = tuple(arguments.roots or DEFAULT_ROOTS)
    extensions = tuple(arguments.extensions or DEFAULT_EXTENSIONS)
    collected = collect(roots, extensions)
    production = [source for source in collected if not source.is_test]
    tests = [source for source in collected if source.is_test]
    production_summary = summarize(production)
    test_summary = summarize(tests)

    if arguments.json:
        document = {
            "roots": list(roots),
            "extensions": list(extensions),
            "production": {
                **production_summary,
                "file_list": [
                    {
                        "path": source.path.as_posix(),
                        "package": source.package,
                        "total": source.total,
                        "code": source.code,
                    }
                    for source in production
                ],
            },
            "tests": {
                **test_summary,
                "file_list": [
                    {
                        "path": source.path.as_posix(),
                        "package": source.package,
                        "total": source.total,
                        "code": source.code,
                    }
                    for source in tests
                ],
            },
        }
        print(json.dumps(document, indent=2, sort_keys=True))
        return 0

    print(f"scope: {', '.join(roots)} ({', '.join(extensions)})")
    print("production source, tests excluded:")
    print("\n".join(_report(production_summary, production, arguments.files)))
    print("excluded test and benchmark source:")
    print("\n".join(_report(test_summary, tests, arguments.files)))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
