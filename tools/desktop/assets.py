"""The dashboard build's content fingerprint.

`frontends/dashboard/dist` is produced by a separate step and embedded at compile time by three
hosts (the daemon and the two Tauri apps), so a plain `cargo build` can otherwise embed a dashboard
the sources no longer produce. Modification times are not evidence — a clone rewrites them — so the
build records a digest of everything that can change the bundle next to its output, and this module
compares the two by content.

Usage::

    python -m tools.desktop.assets stamp   # after a build: write dist/ui-build.json
    python -m tools.desktop.assets check   # fresh | stale | absent | unverifiable
"""

from __future__ import annotations

import argparse
import hashlib
import json
from dataclasses import dataclass
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parents[2]
STAMP_NAME = "ui-build.json"
SCHEMA = 1


@dataclass(frozen=True)
class Ui:
    """One front end an app embeds: where it lives and what can change its build output."""

    name: str
    # Repository-relative directory of the UI project; its `dist/` is what the app embeds.
    root: str
    # Everything that can change the emitted bundle. The lockfile stands in for `node_modules`;
    # the aliased source trees are listed by path because Vite compiles them from this checkout
    # rather than from a published package (see each UI's `vite.config.ts`).
    inputs: tuple[str, ...]


# The product dashboard (daemon + workbench) and the quickstart's own front end. They are separate
# builds on purpose: an app embeds exactly one of them, and the quickstart must not carry the
# workbench's machine surface.
UIS: tuple[Ui, ...] = (
    Ui(
        "dashboard",
        "frontends/dashboard",
        (
            "crates/bleng-core/ts",
            "crates/bleng-wire/ts",
            "frontends/dashboard/index.html",
            "frontends/dashboard/package.json",
            "frontends/dashboard/pnpm-lock.yaml",
            "frontends/dashboard/pnpm-workspace.yaml",
            "frontends/dashboard/src",
            "frontends/dashboard/tsconfig.json",
            "frontends/dashboard/vite.config.ts",
            "frontends/scene-contract",
            "frontends/workbench-ui/package.json",
            "frontends/workbench-ui/src",
            "integrations/tauri-plugin-bleng/guest-js",
        ),
    ),
    Ui(
        "quickstart",
        "examples/tauri-quickstart/ui",
        (
            "crates/bleng-core/ts",
            "examples/tauri-quickstart/ui/index.html",
            "examples/tauri-quickstart/ui/package.json",
            "examples/tauri-quickstart/ui/pnpm-lock.yaml",
            "examples/tauri-quickstart/ui/pnpm-workspace.yaml",
            "examples/tauri-quickstart/ui/src",
            "examples/tauri-quickstart/ui/tsconfig.json",
            "examples/tauri-quickstart/ui/vite.config.ts",
            "integrations/tauri-plugin-bleng/guest-js",
        ),
    ),
)

DASHBOARD = UIS[0]
QUICKSTART = UIS[1]
# The dashboard was the only UI when this tool landed; callers that say "the inputs" mean its.
INPUTS = DASHBOARD.inputs

# Finder metadata is not an input; it appears when a directory is opened in the GUI.
IGNORED_NAMES = frozenset({".DS_Store"})


class MissingInput(Exception):
    """A declared input does not exist, so the fingerprint would be a lie."""


@dataclass(frozen=True)
class Freshness:
    """The verdict for one build, with the evidence that produced it."""

    status: str
    detail: str


def _digest(path: Path) -> str:
    return "sha256:" + hashlib.sha256(path.read_bytes()).hexdigest()


def _inputs(project_root: Path, ui: Ui = DASHBOARD) -> dict[str, str]:
    """`relative path -> content digest` for every declared input of one UI."""
    digests: dict[str, str] = {}
    for relative in ui.inputs:
        path = project_root / relative
        if not path.exists():
            raise MissingInput(
                f"declared input {relative} is missing under {project_root}"
            )
        files = (
            sorted(entry for entry in path.rglob("*") if entry.is_file())
            if path.is_dir()
            else [path]
        )
        for file in files:
            if file.name in IGNORED_NAMES:
                continue
            digests[file.relative_to(project_root).as_posix()] = _digest(file)
    return digests


def _dist(project_root: Path, ui: Ui = DASHBOARD) -> Path:
    return project_root / ui.root / "dist"


def _names(names: list[str], limit: int = 4) -> str:
    shown = ", ".join(names[:limit])
    return shown if len(names) <= limit else f"{shown} (+{len(names) - limit} more)"


def stamp(project_root: Path = PROJECT_ROOT, ui: Ui = DASHBOARD) -> tuple[Path, int]:
    """Record the current inputs next to the build output. Returns the stamp path and count."""
    digests = _inputs(project_root, ui)
    dist = _dist(project_root, ui)
    dist.mkdir(parents=True, exist_ok=True)
    path = dist / STAMP_NAME
    document = {"schema": SCHEMA, "inputs": digests}
    path.write_text(
        json.dumps(document, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    return path, len(digests)


def freshness(project_root: Path = PROJECT_ROOT, ui: Ui = DASHBOARD) -> Freshness:
    """Compare the recorded inputs with the tree as it is now."""
    dist = _dist(project_root, ui)
    if not (dist / "index.html").is_file():
        return Freshness("absent", f"{dist} holds no build (index.html is missing)")
    stamp_path = dist / STAMP_NAME
    try:
        document = json.loads(stamp_path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        return Freshness("unverifiable", f"{stamp_path}: {error}")
    if document.get("schema") != SCHEMA:
        return Freshness(
            "unverifiable", f"unknown stamp schema {document.get('schema')!r}"
        )
    recorded = document.get("inputs")
    if not isinstance(recorded, dict):
        return Freshness("unverifiable", f"{stamp_path} carries no inputs")
    try:
        current = _inputs(project_root, ui)
    except MissingInput as error:
        return Freshness("unverifiable", str(error))
    changed = sorted(
        path
        for path in recorded.keys() & current.keys()
        if recorded[path] != current[path]
    )
    added = sorted(current.keys() - recorded.keys())
    removed = sorted(recorded.keys() - current.keys())
    if not (changed or added or removed):
        return Freshness("fresh", f"{len(current)} input(s) unchanged since the build")
    parts = []
    if changed:
        parts.append(f"changed={_names(changed)}")
    if added:
        parts.append(f"added={_names(added)}")
    if removed:
        parts.append(f"removed={_names(removed)}")
    return Freshness("stale", "; ".join(parts))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    subparsers = parser.add_subparsers(dest="command", required=True)
    for name in ("stamp", "check"):
        command = subparsers.add_parser(name)
        _ = command.add_argument("--root", type=Path, default=PROJECT_ROOT)
        _ = command.add_argument(
            "--ui",
            choices=[ui.name for ui in UIS],
            help="one front end; every registered UI when omitted",
        )
    arguments = parser.parse_args(argv)
    selected = (
        [ui for ui in UIS if ui.name == arguments.ui] if arguments.ui else list(UIS)
    )

    if arguments.command == "stamp":
        for ui in selected:
            try:
                path, count = stamp(arguments.root, ui)
            except MissingInput as error:
                print(f"ui_assets[{ui.name}]=failed {error}")
                return 1
            print(f"ui_assets[{ui.name}]=stamped {path} ({count} input(s))")
        return 0

    failed = False
    for ui in selected:
        result = freshness(arguments.root, ui)
        print(f"ui_assets[{ui.name}]={result.status}: {result.detail}")
        if result.status != "fresh":
            failed = True
    if failed:
        print("remedy: pixi run just desktop::web (dashboard) / tauri::quickstart-ui")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
