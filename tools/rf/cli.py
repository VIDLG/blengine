"""Managed RF scenes for React Native, Flutter and Tauri on iOS and Android."""

from __future__ import annotations

import argparse
import sys
from collections.abc import Sequence

from tools.rf import android_runner, ios_runner, manual_bonding
from tools.rf.inproc_driver import Surface
from tools.rf.sequence import SceneSequenceError


def _dispatch(
    surface: Surface, platform: str, mode: str, forwarded: Sequence[str]
) -> int:
    if mode == "probe":
        from tools.rf.probe import run_probe_cli

        return run_probe_cli(surface, platform, forwarded)
    if mode == "manual-bonding":
        return manual_bonding.run_manual_bonding_cli(surface, platform, forwarded)
    if platform == "ios":
        if mode == "sequence":
            return ios_runner.run_ios_sequence_cli(surface, forwarded)
        return ios_runner.run_ios_cli(surface, forwarded)
    if platform == "android":
        if mode == "sequence":
            return android_runner.run_android_sequence_cli(surface, forwarded)
        return android_runner.run_android_cli(surface, forwarded)
    raise ValueError(f"unsupported RF quadrant: {surface}/{platform}")


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="python -m tools.rf",
        allow_abbrev=False,
        description="Unified real-device RF runner (rn|tauri|flutter x ios|android).",
    )
    parser.add_argument(
        "mode", choices=("scene", "sequence", "manual-bonding", "probe")
    )
    parser.add_argument(
        "--surface", choices=("rn", "tauri", "flutter"), required=True, action="append"
    )
    parser.add_argument(
        "--platform", choices=("ios", "android"), required=True, action="append"
    )
    parser.add_argument(
        "--fixture-backend",
        choices=("zephyr-v2", "native"),
        action="append",
        help="required for scene or sequence: choose native, or zephyr-v2 with --reference-only",
    )
    parser.add_argument(
        "--reference-only",
        action="store_true",
        help="allow the explicit zephyr-v2 reference/history runner; never use with native",
    )
    args, forwarded = parser.parse_known_args(argv)
    if len(args.surface) != 1 or len(args.platform) != 1:
        parser.error("select exactly one --surface and --platform")
    surface, platform = args.surface[0], args.platform[0]
    if args.fixture_backend and (
        len(args.fixture_backend) != 1 or args.mode not in ("scene", "sequence")
    ):
        parser.error("select one --fixture-backend only for scene or sequence")
    if args.mode in ("scene", "sequence") and not args.fixture_backend:
        parser.error(
            "scene and sequence require explicit --fixture-backend "
            "(native, or zephyr-v2 with --reference-only); no backend is selected by default"
        )
    if args.reference_only and args.fixture_backend != ["zephyr-v2"]:
        parser.error("--reference-only requires --fixture-backend zephyr-v2")
    if args.fixture_backend == ["zephyr-v2"] and not args.reference_only:
        parser.error(
            "zephyr-v2 is reference/history-only; add --reference-only explicitly"
        )
    try:
        if args.fixture_backend == ["native"]:
            from tools.rf.managed_native import run_cli

            return run_cli(surface, platform, args.mode, forwarded)
        return _dispatch(
            surface,
            platform,
            args.mode,
            [*forwarded, "--reference-only"]
            if args.fixture_backend == ["zephyr-v2"]
            else forwarded,
        )
    except (OSError, ValueError, SceneSequenceError) as error:
        print(f"scene_sequence=failed error={error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
