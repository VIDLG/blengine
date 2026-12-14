"""Unified 4-quadrant RF CLI (`python -m tools.rf`).

Single CLI entry point for all four mobile RF quadrants (`rn`/`tauri` x `ios`/`android`),
supporting both single-scene (`scene`) and batched-session (`sequence`) runs directly over
`tools.rf.ios_runner` and `tools.rf.android_runner`.
"""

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
        description="Unified real-device RF runner (rn|tauri|flutter x ios|android).",
    )
    parser.add_argument(
        "mode", choices=("scene", "sequence", "manual-bonding", "probe")
    )
    parser.add_argument("--surface", choices=("rn", "tauri", "flutter"), required=True)
    parser.add_argument("--platform", choices=("ios", "android"), required=True)
    args, forwarded = parser.parse_known_args(argv)
    try:
        return _dispatch(args.surface, args.platform, args.mode, forwarded)
    except (OSError, ValueError, SceneSequenceError) as error:
        print(f"scene_sequence=failed error={error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
