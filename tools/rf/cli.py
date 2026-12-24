"""Managed RF scenes and probes for React Native, Flutter and Tauri on iOS and Android."""

from __future__ import annotations

import argparse
import sys
from collections.abc import Sequence

from tools.rf.inproc_driver import Surface
from tools.rf.sequence import SceneSequenceError


def parse_args(
    argv: Sequence[str] | None = None,
) -> tuple[str, Surface, str, list[str]]:
    parser = argparse.ArgumentParser(
        prog="python -m tools.rf",
        allow_abbrev=False,
        description="Unified real-device single-protocol RF runner (rn|tauri|flutter x ios|android).",
    )
    parser.add_argument("mode", choices=("scene", "sequence", "probe"))
    parser.add_argument(
        "--surface", choices=("rn", "tauri", "flutter"), required=True, action="append"
    )
    parser.add_argument(
        "--platform", choices=("ios", "android"), required=True, action="append"
    )
    parser.add_argument(
        "--fixture-backend",
        choices=("native",),
        action="append",
        help="required for scene or sequence: native (zephyr-v2 is retired)",
    )
    args, forwarded = parser.parse_known_args(argv)
    if len(args.surface) != 1 or len(args.platform) != 1:
        parser.error("select exactly one --surface and --platform")
    surface: Surface = args.surface[0]
    platform: str = args.platform[0]
    if args.fixture_backend and (
        len(args.fixture_backend) != 1 or args.mode not in ("scene", "sequence")
    ):
        parser.error("select one --fixture-backend only for scene or sequence")
    if args.mode in ("scene", "sequence") and not args.fixture_backend:
        parser.error(
            "scene and sequence require explicit --fixture-backend native; "
            "no backend is selected by default"
        )
    return args.mode, surface, platform, forwarded


def dispatch(mode: str, surface: Surface, platform: str, forwarded: list[str]) -> int:
    try:
        if mode in ("scene", "sequence"):
            from tools.rf.managed_native import run_cli

            return run_cli(surface, platform, mode, forwarded)
        from tools.rf.probe import run_probe_cli

        return run_probe_cli(surface, platform, forwarded)
    except (OSError, ValueError, SceneSequenceError) as error:
        print(f"scene_sequence=failed error={error}", file=sys.stderr)
        return 2


def main(argv: Sequence[str] | None = None) -> int:
    mode, surface, platform, forwarded = parse_args(argv)
    return dispatch(mode, surface, platform, forwarded)


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
