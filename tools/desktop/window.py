"""Fail-closed check that the Tauri window binary carries its frontend.

A Tauri build without its `custom-protocol` feature runs in "dev" mode: it embeds
`frontendDist` nowhere and points the webview at `devUrl`. Nothing fails — the window
simply opens blank, which is exactly the kind of defect that otherwise needs a person to
click before anyone notices.

This gate reads the linked binary and requires the asset paths Vite emitted to be present,
so "the window has no UI" is a failed gate instead of a manual discovery. It never runs the
binary, opens a window or needs a GUI session.
"""

from __future__ import annotations

import argparse
import re
import sys
from collections.abc import Sequence
from dataclasses import dataclass
from pathlib import Path

#: Vite emits hashed asset names under `assets/`; Tauri stores those paths as plain strings
#: in the asset map it embeds, so they are visible in the binary even though the bytes are
#: compressed. `index.html` alone is not a signal: Tauri mentions it for unrelated reasons.
ASSET_PATTERN = re.compile(r"assets/[A-Za-z0-9._-]+\.(?:js|css)")


@dataclass(frozen=True)
class Report:
    """What the binary carries. Empty script assets mean a blank window."""

    script_assets: tuple[str, ...]
    style_assets: tuple[str, ...]

    @property
    def ok(self) -> bool:
        """Whether an entry script is embedded (CSS is reported, not required)."""
        return bool(self.script_assets)


def inspect(data: bytes) -> Report:
    """Scan a binary's bytes for the frontend asset names it embedded."""
    text = data.decode("latin-1")
    assets = set(ASSET_PATTERN.findall(text))
    return Report(
        script_assets=tuple(sorted(name for name in assets if name.endswith(".js"))),
        style_assets=tuple(sorted(name for name in assets if name.endswith(".css"))),
    )


def verify(binary: Path) -> Report:
    """Inspect one linked binary; raises `FileNotFoundError` when it is absent."""
    if not binary.is_file():
        raise FileNotFoundError(binary)
    return inspect(binary.read_bytes())


def main(argv: Sequence[str] | None = None) -> int:
    """CLI entry point: verify one Tauri window binary."""
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    _ = parser.add_argument("action", choices=("verify",))
    _ = parser.add_argument("binary", type=Path)
    arguments = parser.parse_args(argv)

    try:
        report = verify(arguments.binary)
    except FileNotFoundError:
        print(f"desktop_window: binary not found: {arguments.binary}", file=sys.stderr)
        return 2
    except OSError as error:
        print(f"desktop_window: inspection failed: {error}", file=sys.stderr)
        return 2

    if report.ok:
        print(
            "verified embedded frontend: "
            f"{arguments.binary} ({len(report.script_assets)} script, "
            f"{len(report.style_assets)} style asset(s))"
        )
        return 0

    print(
        "no script asset embedded — the binary was built in Tauri dev mode "
        "(missing the `custom-protocol` feature): the window would open blank",
        file=sys.stderr,
    )
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
