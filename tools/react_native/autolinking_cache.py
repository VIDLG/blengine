"""Fail loudly when RN's generated autolinking cache remembers a different checkout.

React Native's Android autolinking writes a JSON cache at
``tests/consumers/react-native-bleng/android/build/generated/autolinking/autolinking.json``, and
Gradle configures one subproject per **absolute** ``sourceDir`` in it. That file survives a ``mv``
of the repository, so after a rename every module still resolves into the old directory and Gradle
stops with::

    Configuring project ':react-native-safe-area-context' without an existing directory is not
    allowed. The configured projectDirectory '/old/path/…/android' does not exist

which never says that the checkout moved. This module reads the cache, names the stale paths, and
by default removes the generated directory so the next Gradle configuration regenerates it from the
current checkout. ``--check-only`` refuses instead of clearing, for a pure gate.

The boundary is the **repository root**, not the consumer directory: ``node_modules/@blengine/…``
is a symlink into ``integrations/``, so a lexical ``relative_to`` is used and symlinks are never
resolved — a path that leaves the checkout is what the check is about.
"""

from __future__ import annotations

import argparse
import json
import shutil
import sys
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parents[2]
CONSUMER_ROOT = PROJECT_ROOT / "tests" / "consumers" / "react-native-bleng"
GENERATED_ROOT = CONSUMER_ROOT / "android" / "build" / "generated" / "autolinking"
CACHE_PATH = GENERATED_ROOT / "autolinking.json"


def _absolute_paths(data: dict) -> list[str]:
    """Every absolute path the cache stores: the roots and each platform's ``sourceDir``."""
    candidates: list[object] = [data.get("root"), data.get("reactNativePath")]
    dependencies = data.get("dependencies")
    if isinstance(dependencies, dict):
        for dependency in dependencies.values():
            if isinstance(dependency, dict):
                candidates.append(dependency.get("root"))
                platforms = dependency.get("platforms")
                if isinstance(platforms, dict):
                    for platform in platforms.values():
                        if isinstance(platform, dict):
                            candidates.append(platform.get("sourceDir"))
    return [
        path
        for path in candidates
        if isinstance(path, str) and Path(path).is_absolute()
    ]


def stale_paths(cache_path: Path = CACHE_PATH, root: Path = PROJECT_ROOT) -> list[str]:
    """Absolute cache paths that are not inside ``root``; empty when nothing is cached.

    ``root`` is the checkout, not a subdirectory: an autolinked package may legitimately live
    anywhere inside it (a symlinked workspace package does). ``Path.relative_to`` is lexical, so a
    symlinked module is judged by where the cache points, which is what Gradle consumes.
    """
    if not cache_path.is_file():
        return []
    data = json.loads(cache_path.read_text(encoding="utf-8"))
    checkout = Path(root)
    stale: list[str] = []
    for path in _absolute_paths(data):
        try:
            Path(path).relative_to(checkout)
        except ValueError:
            stale.append(path)
    return stale


def main(argv: list[str] | None = None) -> int:
    """Report a stale cache and clear it, or refuse with ``--check-only``."""
    parser = argparse.ArgumentParser(
        description="Detect an RN autolinking cache generated from another checkout."
    )
    parser.add_argument("--cache", type=Path, default=CACHE_PATH)
    parser.add_argument("--root", type=Path, default=PROJECT_ROOT)
    parser.add_argument(
        "--check-only",
        action="store_true",
        help="fail instead of removing the generated directory",
    )
    args = parser.parse_args(argv)

    stale = stale_paths(args.cache, args.root)
    if not args.cache.is_file():
        print("rn_autolinking_cache=absent")
        return 0
    if not stale:
        print("rn_autolinking_cache=fresh")
        return 0

    for path in stale:
        print(f"rn_autolinking_cache=stale path={path}", file=sys.stderr)
    if args.check_only:
        print(
            "rn_autolinking_cache=refused: the repository was moved or copied; "
            f"delete {args.cache.parent} and rebuild",
            file=sys.stderr,
        )
        return 1

    shutil.rmtree(args.cache.parent)
    print(
        f"rn_autolinking_cache=cleared dir={args.cache.parent} "
        "(generated from another checkout; the next build regenerates it)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
