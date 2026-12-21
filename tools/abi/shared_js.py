"""Keep the two independently shipped JS facades self-contained."""

import argparse
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GUEST = Path("integrations/tauri-plugin-bleng/guest-js")
CORE_TYPES = "crates/bleng-core/ts/index.ts"


def _projection(root: Path, source: str) -> bytes:
    header = f"// Generated from {source} by `pixi run just binding::shared-js-update`. Do not edit.\n"
    text = (root / source).read_text(encoding="utf-8")
    if source == CORE_TYPES:
        # ts-rs leaves spaces before line breaks in documented record fields.
        text = "\n".join(line.rstrip(" \t") for line in text.split("\n"))
    return (header + text).encode("utf-8")


def sync(root: Path, *, check: bool) -> None:
    helper = _projection(root, "tools/abi/shared-js.ts")
    outputs = {
        root / "integrations/react-native-bleng/src/shared-js.ts": helper,
        root / GUEST / "shared-js.ts": helper,
        root / GUEST / "core-types.ts": _projection(root, CORE_TYPES),
    }
    stale = [
        path
        for path, expected in outputs.items()
        if not path.is_file() or path.read_bytes() != expected
    ]
    if stale and check:
        paths = ", ".join(str(path.relative_to(root)) for path in stale)
        raise SystemExit(
            f"Missing or stale: {paths}. Run `pixi run just binding::shared-js-update`."
        )
    for path in stale:
        path.write_bytes(outputs[path])


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("check", "update"))
    args = parser.parse_args()
    sync(ROOT, check=args.action == "check")


if __name__ == "__main__":
    main()
