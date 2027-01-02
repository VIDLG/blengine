"""Keep the two independently shipped JS facades self-contained."""

import argparse
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RN_SRC = Path("integrations/react-native-bleng/src")
RN_TYPES = RN_SRC / "types"
GUEST = Path("integrations/tauri-plugin-bleng/guest-js")
CORE_TYPES = "crates/bleng-core/ts/index.ts"

_RELATIVE_BLENG_IMPORT = re.compile(
    r"^(?:import type (?:\{[\s\S]*?\}|\w+) from '\./Bleng[^']+'|/// <reference lib=\"esnext\.disposable\" preserve=\"true\" />)\n?",
    re.MULTILINE,
)


def _projection(root: Path, source: str) -> bytes:
    header = f"// Generated from {source} by `pixi run just binding::shared-js-update`. Do not edit.\n"
    text = (root / source).read_text(encoding="utf-8")
    if source == CORE_TYPES:
        # ts-rs leaves spaces before line breaks in documented record fields.
        text = "\n".join(line.rstrip(" \t") for line in text.split("\n"))
    return (header + text).encode("utf-8")


def _bleng_types_projection(root: Path) -> bytes:
    header = (
        '/// <reference lib="esnext.disposable" preserve="true" />\n'
        "// Generated from integrations/react-native-bleng/src/types/*.ts "
        "by `pixi run just binding::shared-js-update`. Do not edit.\n"
    )
    sections: list[str] = []
    for path in sorted((root / RN_TYPES).glob("*.ts")):
        body = _RELATIVE_BLENG_IMPORT.sub("", path.read_text(encoding="utf-8")).strip()
        if body:
            sections.append(body)
    return (header + "\n" + "\n\n".join(sections) + "\n").encode("utf-8")


def _reason_projection(root: Path) -> bytes:
    source = (RN_SRC / "reason.ts").as_posix()
    header = f"// Generated from {source} by `pixi run just binding::shared-js-update`. Do not edit.\n"
    text = (
        (root / source)
        .read_text(encoding="utf-8")
        .replace(
            "from './types/BlengFailure'",
            "from './bleng-types'",
        )
    )
    return (header + text).encode("utf-8")


def sync(root: Path, *, check: bool) -> None:
    helper = _projection(root, "tools/abi/shared-js.ts")
    outputs = {
        root / RN_SRC / "shared-js.ts": helper,
        root / GUEST / "shared-js.ts": helper,
        root / GUEST / "core-types.ts": _projection(root, CORE_TYPES),
    }
    if (root / RN_TYPES).is_dir():
        outputs[root / GUEST / "bleng-types.ts"] = _bleng_types_projection(root)
    if (root / RN_SRC / "reason.ts").is_file():
        outputs[root / GUEST / "reason.ts"] = _reason_projection(root)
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
