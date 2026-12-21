"""CLI entry point for `python -m tools.rf`."""

from __future__ import annotations

import sys

from tools.fixture_runtime import rf_runtime


def main() -> int:
    try:
        with rf_runtime():
            from .cli import main as run

            return run(sys.argv[1:])
    except (OSError, ValueError) as error:
        print(f"RF command failed: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
