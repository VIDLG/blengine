"""Keep the two independently shipped JS facades self-contained."""

import argparse
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "tools/abi/shared-js.ts"
OUTPUTS = (
    ROOT / "integrations/react-native-bleng/src/shared-js.ts",
    ROOT / "integrations/tauri-plugin-bleng/guest-js/shared-js.ts",
)
HEADER = b"// Generated from tools/abi/shared-js.ts by `pixi run just binding::shared-js-update`. Do not edit.\n"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("check", "update"))
    args = parser.parse_args()
    expected = HEADER + SOURCE.read_text(encoding="utf-8").encode("utf-8")
    stale = [
        path for path in OUTPUTS if not path.is_file() or path.read_bytes() != expected
    ]
    if stale and args.action == "check":
        paths = ", ".join(str(path.relative_to(ROOT)) for path in stale)
        raise SystemExit(
            f"Missing or stale: {paths}. Run `pixi run just binding::shared-js-update`."
        )
    for path in stale:
        path.write_bytes(expected)


if __name__ == "__main__":
    main()
