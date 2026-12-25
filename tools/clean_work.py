"""Report or remove bounded, reproducible BLEngine working-tree artifacts.

`.work` is local scratch, and several of its roots grow without bound: every consumer
run copies its own dependency tree and build output. This tool states that policy in
one table (`POLICY`) instead of one `if` per root, so a new generated root is a row and
a reader can see, in one place, what is deleted by default and what costs a rebuild.

Two retention classes exist:

* `run-window` — a directory whose children are runs; the newest ``keep_runs`` survive. A run is
  named `run-*` by a consumer, or by a uuid / `<day>-<letter>` / `<kind>-<day>-<letter>` in an
  evidence lane, so one window covers a lane's whole history whatever it calls its runs.
* `whole` — the root is deleted as one unit.

Anything not in the table is never touched, and no path outside the declared roots can
be removed even if a row were wrong.
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import sys
from collections.abc import Iterable
from dataclasses import dataclass
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parents[1]

# Retention classes.
RUN_WINDOW = "run-window"
WHOLE = "whole"

# How a run directory is named inside an evidence root. These lanes are not uniform: a scene
# attempt is named by a uuid (`0a0b0c0d-…`), a mobile sequence by the day and letter it ran
# (`2026-11-26-d`), and a managed sequence by kind, day and letter (`sequence-20261130-d`).
# Matching all three keeps one window per lane instead of a row per naming style.
_RUN_DIRECTORY = re.compile(
    r"^(?:[0-9a-f]{8}-[0-9a-f]{4}-"  # a scene attempt: 0a0b0c0d-1111-…
    r"|\d{4}-\d{2}-\d{2}-"  # a mobile sequence: 2026-11-26-d
    r"|[a-z]+-\d{8}-"  # a managed sequence: sequence-20261130-d
    r"|native-basic-[0-9a-f]{8}-"  # a desktop native-basic smoke run
    r"|\d{8}T\d{6}Z$)"  # a freeze closed-loop UTC timestamp run
)


@dataclass(frozen=True)
class GeneratedRoot:
    """One generated root and the policy that bounds it.

    A `path` whose last component contains `*` declares a *family*: every sibling directory
    matching it is its own run window. One row then covers every scene of a lane, so adding a
    scene cannot silently create an unbounded root.
    """

    label: str
    path: Path
    reason: str
    retention: str
    # An opt-in root is reproducible but expensive: deleting it makes the next build
    # or the next device run substantially slower, so it needs an explicit flag.
    opt_in: str | None = None
    # What counts as one retained unit inside a run window. Consumers name runs `run-*`; an
    # evidence root leaves the prefix empty and matches `_RUN_DIRECTORY` instead — a naming shape
    # rather than "any child" — so infrastructure children (installed toolchains, staged package
    # images) stay out of a window even if a row's path were widened.
    child_prefix: str = "run-"


def _has_symlink_ancestor(path: Path, project_root: Path, *, check_leaf: bool) -> bool:
    """True when any path component inside `project_root` (up to parent or leaf) is a symlink."""
    try:
        relative = path.relative_to(project_root)
    except ValueError:
        return True
    parts = relative.parts if check_leaf else relative.parts[:-1]
    current = project_root
    for part in parts:
        current = current / part
        if current.is_symlink():
            return True
    return False


def _declared_roots(project_root: Path) -> list[tuple[GeneratedRoot, Path]]:
    """Expand every policy row to the concrete directories it owns, right now."""
    declared: list[tuple[GeneratedRoot, Path]] = []
    for root in POLICY:
        if "*" in root.path.name:
            parent = project_root / root.path.parent
            if _has_symlink_ancestor(parent, project_root, check_leaf=True):
                continue
            if not parent.is_dir():
                continue
            for child in sorted(parent.glob(root.path.name)):
                if child.is_dir() and not child.is_symlink():
                    declared.append((root, child))
        else:
            declared.append((root, project_root / root.path))
    return declared


# Ordered as a reader would scan it: run windows first, then retired roots, then caches.
POLICY: tuple[GeneratedRoot, ...] = (
    # Evidence lanes: a run is a UUID directory, so one family row per container would be a list
    # to keep growing. `*` expands to every direct `.work` child and each becomes its own window;
    # the UUID run unit is what keeps infrastructure children (installed toolchains, staged
    # package images, lease records) out of every window, so no per-lane row is needed.
    GeneratedRoot(
        "rn-evidence-run",
        Path(".work/*"),
        "run attempts older than the retained window",
        RUN_WINDOW,
        child_prefix="",
    ),
    # Retired standalone native SDK consumers & pre-ubrn artifact consumers (2026-12-06 trim).
    *(
        GeneratedRoot(
            "retired-native-consumer",
            Path(relative),
            "retired standalone native SDK / legacy artifact consumer output",
            WHOLE,
        )
        for relative in (
            ".work/apple-bleng-consumer",
            ".work/apple-bleng-ios-consumer",
            ".work/android-bleng/consumer",
            ".work/react-native-android-artifact-consumer",
            ".work/react-native-ios-artifact-consumer",
        )
    ),
    # An unreferenced Gradle tree left by an earlier consumer layout. Nothing reads it.
    GeneratedRoot(
        "gradle-scratch",
        Path(".work/react-native-bleng-android"),
        "unreferenced Gradle scratch tree",
        WHOLE,
    ),
    GeneratedRoot(
        "tests-work",
        Path("tests/.work"),
        "stray working tree under tests/",
        WHOLE,
    ),
    # Retired pre-unification staging outputs (pre-2026-12-05 blehub/candidate layouts and legacy
    # CocoaPods wrapper staging). Active staging roots (`apple-bleng`, `android-bleng-maven`,
    # `agent-plist`) are intentionally NOT listed here.
    *(
        GeneratedRoot(
            "retired-staged",
            Path(f".work/staged/{name}"),
            "retired pre-unification native staging output",
            WHOLE,
        )
        for name in (
            "android-maven",
            "android-bleng-candidate-maven",
            "apple-backend-production",
            "apple-bleng-candidate",
            "apple-bleng-react-native",
            "apple-production",
            "apple-production-bindings",
            "apple-production-react-native",
        )
    ),
    # Retired pre-unification Cargo target subdirectories (from deleted blehub/bleng-uniffi crates).
    # Active target directories (`debug`, `release`, `apple`, `tauri-apple`, `workbench-bundle`,
    # `bleng-ffi-apple`, `bleng-ffi-android`, `bleng-ffi-bindgen`) are intentionally NOT listed.
    *(
        GeneratedRoot(
            "retired-cargo-target",
            Path(f".work/cargo-target/{name}"),
            "retired pre-unification Cargo target directory",
            WHOLE,
        )
        for name in (
            "android-check",
            "apple-rust",
            "blehub-uniffi-bindgen",
            "blehub-uniffi-production",
            "bleng-snapshot",
            "bleng-uniffi-android",
            "bleng-uniffi-apple",
            "bleng-uniffi-bindgen",
            "tauri-apple-rust",
        )
    ),
    # The formal host is the live lane. Its output is reproducible, but rebuilding it is
    # minutes of Gradle and Xcode work, so it is opt-in and keeps the installed candidate
    # APK reachable at the path the run command names.
    GeneratedRoot(
        "rn-host-generated",
        Path("tests/consumers/react-native-bleng/node_modules"),
        "formal RN host dependencies",
        WHOLE,
        opt_in="formal-host-generated",
    ),
    GeneratedRoot(
        "rn-host-generated",
        Path("tests/consumers/react-native-bleng/ios/build"),
        "formal host iOS build output",
        WHOLE,
        opt_in="formal-host-generated",
    ),
    GeneratedRoot(
        "rn-host-generated",
        Path("tests/consumers/react-native-bleng/ios/.xcode.env.local"),
        "formal host local Xcode environment",
        WHOLE,
        opt_in="formal-host-generated",
    ),
    GeneratedRoot(
        "rn-host-generated",
        Path("tests/consumers/react-native-bleng/android/app/.cxx"),
        "formal host Android CMake output",
        WHOLE,
        opt_in="formal-host-generated",
    ),
    GeneratedRoot(
        "rn-host-generated",
        Path("tests/consumers/react-native-bleng/android/app/build"),
        "formal host Android app build output",
        WHOLE,
        opt_in="formal-host-generated",
    ),
    GeneratedRoot(
        "logs",
        Path(".work/logs"),
        "accumulated quiet build and test logs",
        WHOLE,
        opt_in="logs",
    ),
    GeneratedRoot(
        "archive-local",
        Path(".work/archive-local"),
        "local copies of already archived sources",
        WHOLE,
        opt_in="archive-local",
    ),
    GeneratedRoot(
        "cargo-target",
        Path(".work/cargo-target"),
        "rebuildable Rust target cache",
        WHOLE,
        opt_in="cargo-target",
    ),
)

# Every flag this tool understands for opting into an expensive root.
OPT_IN_FLAGS = tuple(
    dict.fromkeys(root.opt_in for root in POLICY if root.opt_in is not None)
)

# Canonical allowlist of active top-level `.work/` directories owned by current tools/recipes.
# Any direct child of `.work/` outside these sets (and outside `archive-local`, which has its own
# opt-in flag) is classified as an orphan by `audit` and removed by `apply --include-orphans`.
ACTIVE_WORK_DIRS = frozenset(
    {
        # Build & toolchain caches
        "android-bleng",
        "api-snapshot-generated",
        "bleng-ffi-apple",
        "cargo-target",
        "pages-site",
        "quickstart-typecheck",
        "staged",
        "toolchains",
        "tools",
        "ubrn-port",
        "uniffi-dart-port",
        # Active runtime, fixture, lease & log roots
        "android-radio-leases",
        "apple-coordination-a",
        "desktop-radio",
        "desktop-scenes",
        "freeze-closed-loop",
        "ios-radio-leases",
        "logs",
        "react-native-bleng-ios-consumer",
        "sniffer",
        # Run-windowed sequence & driver evidence roots
        "android-native-sequence",
        "android-scene-driver",
        "flutter-android-managed",
        "flutter-ios-managed",
        "ios-native-sequence",
        "ios-scene-driver",
        "rn-android-managed",
        "rn-engine-reload",
        "rn-ios-managed",
        "rn-managed",
        "tauri-android-managed",
        "tauri-ios-managed",
    }
)

ACTIVE_WORK_FILES = frozenset(
    {
        "bleng-ffi-apple.lock",
        "freeze-closed-loop.json",
    }
)


@dataclass(frozen=True)
class CleanupItem:
    label: str
    path: Path
    reason: str


def _is_relative_to(path: Path, root: Path) -> bool:
    try:
        path.relative_to(root)
    except ValueError:
        return False
    return True


def _normalize_entry(path: Path) -> Path:
    # For a symlink, check its parent directory rather than following the symlink target so
    # an expired symlink (including a WHOLE root that is itself a symlink) can still be
    # matched and unlinked safely.
    return (
        path.parent.resolve(strict=False) / path.name
        if path.is_symlink()
        else path.resolve(strict=False)
    )


def _assert_allowed(
    path: Path, allowed_roots: Iterable[Path], *, project_root: Path
) -> None:
    if _has_symlink_ancestor(path, project_root, check_leaf=False):
        raise RuntimeError(f"refusing cleanup through symlinked parent: {path}")
    candidate = _normalize_entry(path)
    resolved_project = project_root.resolve(strict=False)
    if not _is_relative_to(candidate, resolved_project):
        raise RuntimeError(f"refusing cleanup outside project root: {path}")
    if not any(
        not _has_symlink_ancestor(root, project_root, check_leaf=False)
        and _is_relative_to(candidate, _normalize_entry(root))
        for root in allowed_roots
    ):
        raise RuntimeError(f"refusing cleanup outside generated roots: {path}")


def _is_cited(token: str, citations: str) -> bool:
    if not citations or not token:
        return False
    return (
        re.search(
            rf"(?<![A-Za-z0-9_.-]){re.escape(token)}(?![A-Za-z0-9_.-])", citations
        )
        is not None
    )


def _disk_bytes(path: Path) -> int:
    if path.is_symlink():
        return path.lstat().st_size
    if path.is_file():
        return path.stat().st_size
    if not path.is_dir():
        return 0
    total = 0
    for root, directories, files in os.walk(path, followlinks=False):
        directories[:] = [
            name for name in directories if not (Path(root) / name).is_symlink()
        ]
        for name in files:
            entry = Path(root) / name
            try:
                if not entry.is_symlink():
                    total += entry.stat().st_size
            except OSError:
                pass
    return total


def _format_bytes(value: int) -> str:
    size = float(value)
    for suffix in ("B", "KiB", "MiB", "GiB"):
        if size < 1024 or suffix == "GiB":
            return f"{size:.1f} {suffix}"
        size /= 1024
    return f"{value} B"


def discover_orphans(
    project_root: Path = PROJECT_ROOT,
    *,
    citations: str = "",
) -> list[CleanupItem]:
    """Direct `.work/` children not declared in the active allowlist (and not cited in docs)."""
    work_root = project_root / ".work"
    if work_root.is_symlink():
        raise RuntimeError(f"refusing to inspect symlinked .work root: {work_root}")
    if not work_root.is_dir():
        return []
    orphans: list[CleanupItem] = []
    for child in sorted(work_root.iterdir(), key=lambda entry: entry.name):
        name = child.name
        cited = _is_cited(f".work/{name}", citations)
        if child.is_dir() and not child.is_symlink():
            if name in ACTIVE_WORK_DIRS or name == "archive-local":
                continue
            if cited:
                continue
            orphans.append(
                CleanupItem(
                    "orphan-work-dir",
                    child,
                    "unreferenced top-level .work directory",
                )
            )
        else:
            if name in ACTIVE_WORK_FILES:
                continue
            if cited:
                continue
            orphans.append(
                CleanupItem(
                    "orphan-work-file",
                    child,
                    "loose top-level file in .work",
                )
            )
    return orphans


def build_plan(
    project_root: Path = PROJECT_ROOT,
    *,
    keep_runs: int = 1,
    include_archive_local: bool = False,
    include_cargo_target: bool = False,
    include_formal_host_generated: bool = False,
    include_logs: bool = False,
    include_orphans: bool = False,
    protect_cited: bool = True,
) -> list[CleanupItem]:
    if keep_runs < 0:
        raise ValueError("keep_runs must be non-negative")

    included_opt_ins = {
        name
        for name, enabled in (
            ("archive-local", include_archive_local),
            ("cargo-target", include_cargo_target),
            ("formal-host-generated", include_formal_host_generated),
            ("logs", include_logs),
        )
        if enabled
    }
    if (project_root / ".work").is_symlink():
        raise RuntimeError(
            f"refusing cleanup through symlinked .work root: {project_root / '.work'}"
        )
    # A run named by an authored document is evidence: reports cite run ids, so deleting one
    # would break a citation the tree still makes. This is a *protection*, not a retention
    # window: a cited run survives any `keep_runs`.
    citations = _citation_text(project_root) if protect_cited else ""
    roots = [path for _, path in _declared_roots(project_root)]
    items: list[CleanupItem] = []
    seen: set[Path] = set()
    for root, path in _declared_roots(project_root):
        if root.opt_in is not None and root.opt_in not in included_opt_ins:
            continue
        if root.retention == RUN_WINDOW:
            if _has_symlink_ancestor(path, project_root, check_leaf=True):
                raise RuntimeError(
                    f"refusing cleanup through symlinked run-window root: {path}"
                )
            if not path.is_dir():
                continue
            runs = sorted(
                (
                    child
                    for child in path.iterdir()
                    if (child.is_dir() or child.is_symlink())
                    and (
                        child.name.startswith(root.child_prefix)
                        if root.child_prefix
                        else _RUN_DIRECTORY.match(child.name) is not None
                    )
                ),
                key=lambda child: (child.lstat().st_mtime, child.name),
                reverse=True,
            )
            for run in runs[keep_runs:]:
                if _is_cited(run.name, citations) or run in seen:
                    continue
                _assert_allowed(run, roots, project_root=project_root)
                seen.add(run)
                items.append(CleanupItem(root.label, run, root.reason))
        elif path.exists() or path.is_symlink():
            _assert_allowed(path, roots, project_root=project_root)
            if path in seen:
                continue
            seen.add(path)
            items.append(CleanupItem(root.label, path, root.reason))
    if include_orphans:
        work_root = project_root / ".work"
        for orphan in discover_orphans(project_root, citations=citations):
            if orphan.path in seen:
                continue
            _assert_allowed(orphan.path, (work_root,), project_root=project_root)
            seen.add(orphan.path)
            items.append(orphan)
    return items


_CITATION_GLOBS = ("*.md", ".plan/*.md", "docs/**/*.md", "tests/consumers/*/README.md")


def _citation_text(project_root: Path = PROJECT_ROOT) -> str:
    """Every authored document that can cite a run id.

    Read-only and bounded: the tree's own prose, never `.work`, generated output or vendored
    dependency trees.
    """
    parts: list[str] = []
    for pattern in _CITATION_GLOBS:
        for path in sorted(project_root.glob(pattern)):
            if not path.is_file() or "/node_modules/" in path.as_posix():
                continue
            parts.append(path.read_text(encoding="utf-8", errors="ignore"))
    return "\n".join(parts)


def apply_plan(items: Iterable[CleanupItem]) -> int:
    reclaimed = 0
    for item in items:
        item_bytes = _disk_bytes(item.path)
        reclaimed += item_bytes
        if item.path.is_dir() and not item.path.is_symlink():
            shutil.rmtree(item.path)
        else:
            item.path.unlink()
        print(f"removed {item.label}: {item.path} ({_format_bytes(item_bytes)})")
    return reclaimed


def print_plan(items: Iterable[CleanupItem]) -> None:
    items = list(items)
    total = 0
    print(f"cleanup_items={len(items)}")
    for item in items:
        size = _disk_bytes(item.path)
        total += size
        print(
            f"would_remove={item.path} size={_format_bytes(size)} reason={item.reason}"
        )
    print(f"reclaimable={_format_bytes(total)}")


def print_audit(
    project_root: Path = PROJECT_ROOT, *, protect_cited: bool = True
) -> int:
    """Summarize `.work/` hygiene: active vs orphan top-level entries."""
    work_root = project_root / ".work"
    if work_root.is_symlink():
        raise RuntimeError(f"refusing to audit symlinked .work root: {work_root}")
    if not work_root.is_dir():
        print("work_root=absent active_dirs=0 orphan_dirs=0 orphan_files=0")
        return 0
    citations = _citation_text(project_root) if protect_cited else ""
    active_dirs = sorted(
        child.name
        for child in work_root.iterdir()
        if child.is_dir() and not child.is_symlink() and child.name in ACTIVE_WORK_DIRS
    )
    orphans = discover_orphans(project_root, citations=citations)
    orphan_dirs = [item for item in orphans if item.label == "orphan-work-dir"]
    orphan_files = [item for item in orphans if item.label == "orphan-work-file"]
    print(
        f"work_active_dirs={len(active_dirs)} "
        f"work_orphan_dirs={len(orphan_dirs)} "
        f"work_orphan_files={len(orphan_files)}"
    )
    for item in orphan_dirs[:20]:
        print(f"orphan_dir={item.path.name}")
    if len(orphan_dirs) > 20:
        print(f"orphan_dirs_omitted={len(orphan_dirs) - 20}")
    if orphan_files:
        print(
            f"orphan_files_sample={','.join(item.path.name for item in orphan_files[:10])}"
        )
    return len(orphans)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("report", "apply", "audit"))
    parser.add_argument("--keep-runs", type=int, default=1)
    parser.add_argument(
        "--include-archive-local",
        action="store_true",
        help="also remove local copies of already archived sources",
    )
    parser.add_argument(
        "--include-cargo-target",
        action="store_true",
        help="also remove the rebuildable Rust target cache",
    )
    parser.add_argument(
        "--include-formal-host-generated",
        action="store_true",
        help="also remove the live formal host's dependencies and build output",
    )
    parser.add_argument(
        "--include-logs",
        action="store_true",
        help="also remove accumulated build/test logs under .work/logs",
    )
    parser.add_argument(
        "--include-orphans",
        action="store_true",
        help="also remove unreferenced top-level .work directories and loose files",
    )
    parser.add_argument(
        "--no-protect-cited",
        action="store_true",
        help="do not exempt old runs or orphan entries named in historical reports",
    )
    parser.add_argument(
        "--strict",
        action="store_true",
        help="for `audit`: exit non-zero when any unreferenced top-level .work entries exist",
    )
    args = parser.parse_args(argv)
    try:
        protect_cited = not args.no_protect_cited
        if args.action == "audit":
            orphan_count = print_audit(protect_cited=protect_cited)
            return 1 if args.strict and orphan_count else 0
        items = build_plan(
            keep_runs=args.keep_runs,
            include_archive_local=args.include_archive_local,
            include_cargo_target=args.include_cargo_target,
            include_formal_host_generated=args.include_formal_host_generated,
            include_logs=args.include_logs,
            include_orphans=args.include_orphans,
            protect_cited=protect_cited,
        )
        if args.action == "report":
            print_plan(items)
        else:
            reclaimed = apply_plan(items)
            print(f"reclaimed={_format_bytes(reclaimed)}")
    except (OSError, RuntimeError, ValueError) as error:
        print(f"work cleanup error: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
