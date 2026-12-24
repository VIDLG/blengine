"""CLI entry point for `python -m tools.rf`."""

from __future__ import annotations

import sys
from collections.abc import Sequence

from tools.fixture_runtime import rf_runtime

from .cli import dispatch, parse_args


def main(argv: Sequence[str] | None = None) -> int:
    # Parse flags and handle `--help` / usage errors before entering `rf_runtime()` so help
    # inspection works on hosts without a pinned platform `nrfix` wheel (for example Linux CI).
    mode, surface, platform, forwarded = parse_args(
        sys.argv[1:] if argv is None else argv
    )
    try:
        with rf_runtime():
            return dispatch(mode, surface, platform, forwarded)
    except (OSError, ValueError) as error:
        print(f"RF command failed: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
