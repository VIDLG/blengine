"""Read the display product name a Tauri config declares.

The name lives in exactly one place per app (`tauri.conf.json`). Host tools derive the built
`.app` path from it instead of carrying a literal that a rename would silently miss.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

DEFAULT_CONFIG = Path("tests/consumers/tauri-bleng/tauri.conf.json")


def product_name(config: Path = DEFAULT_CONFIG) -> str:
    """The `productName` `config` declares; the built app is named `<productName>.app`."""
    return json.loads(config.read_text(encoding="utf-8"))["productName"]


def main(argv: list[str] | None = None) -> int:
    """Print the product name; the first argument is a config path, or the workbench default."""
    arguments = sys.argv[1:] if argv is None else argv
    print(product_name(Path(arguments[0]) if arguments else DEFAULT_CONFIG))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
