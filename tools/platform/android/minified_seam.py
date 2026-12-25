"""Prove a built APK still carries what only run-time name lookups reach.

R8 cannot see calls made from Rust (`GetStaticMethodID`) or from native code by class name, so a
minified build silently drops them: measured on the Tauri quickstart, 26 of the Android seam's 28
public static methods disappeared; on the RN host the same seam lost 29 of 30 and Nitro's hybrid
object could not be constructed. No compiler checks any of that — this reads the shipped dex.

Input is an APK and a Java source file that declares the surface; output is one evidence line
(`minified_seam=passed class=… methods=30/30`) and a non-zero exit when anything is missing.

`--expect-minified` guards the gate itself: a non-minified APK would pass trivially, so the run
also requires R8's obfuscated class names to be present.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

from tools.platform.android.toolchain import sdk_root

#: Class descriptors R8 leaves behind when it obfuscates: `La/a;`, `La/b/c;`, … (one-letter names).
OBFUSCATED = re.compile(r"^L[a-z](/[a-z])*;$")
CLASS_DESCRIPTOR = re.compile(r"Class descriptor\s+: 'L([^']+);'")
PUBLIC_STATIC = re.compile(r"public static \w[\w<>\[\], .]*?\s+(\w+)\(")
PACKAGE = re.compile(r"^package ([\w.]+);$", re.MULTILINE)
METHOD = re.compile(r"name\s+:\s+'([^']+)'\n\s+type\s+:\s+'\([^)]*\)")


def java_class_name(source: Path) -> str:
    """`dev.blengine.bleng.rust.BlengSeam`, from the file itself."""
    match = PACKAGE.search(source.read_text(encoding="utf-8"))
    if match is None:
        raise SystemExit(f"{source} declares no package")
    return f"{match.group(1)}.{source.stem}"


def declared_methods(source: Path) -> set[str]:
    return set(PUBLIC_STATIC.findall(source.read_text(encoding="utf-8")))


def descriptor(class_name: str) -> str:
    """A dex descriptor path: `dev.blengine.bleng.rust.BlengSeam` -> `dev/blengine/…/BlengSeam`."""
    return class_name.replace(".", "/")


def class_block(dump: str, class_name: str) -> str | None:
    """The dexdump text for one class, or `None` when the dex has no such class."""
    marker = f"Class descriptor  : 'L{descriptor(class_name)};'"
    start = dump.find(marker)
    if start < 0:
        return None
    rest = dump[start:]
    end = rest.find("Class descriptor", 1)
    return rest if end < 0 else rest[:end]


def methods_in(dump: str, class_name: str) -> set[str] | None:
    block = class_block(dump, class_name)
    return None if block is None else set(METHOD.findall(block))


def obfuscated_classes(dump: str) -> int:
    return sum(
        1 for name in CLASS_DESCRIPTOR.findall(dump) if OBFUSCATED.match(f"L{name};")
    )


def _build_tools_version_key(path: Path) -> tuple[tuple[int, str], ...]:
    parts: list[tuple[int, str]] = []
    for token in re.split(r"[.-]", path.parent.name):
        parts.append(
            (int(token), "") if token.isascii() and token.isdigit() else (-1, token)
        )
    return tuple(parts)


def find_dexdump(root: Path) -> Path:
    candidates = sorted(
        root.glob("build-tools/*/dexdump"), key=_build_tools_version_key
    )
    if not candidates:
        raise SystemExit(
            f"no `dexdump` under {root}/build-tools/*; install any build-tools package"
        )
    return candidates[-1]


def apk_dump(apk: Path, dexdump: Path) -> str:
    with tempfile.TemporaryDirectory() as directory:
        with zipfile.ZipFile(apk) as archive:
            dexes = [
                n for n in archive.namelist() if re.fullmatch(r"classes\d*\.dex", n)
            ]
            if not dexes:
                raise SystemExit(f"{apk} contains no classes*.dex")
            for name in dexes:
                Path(directory, name).write_bytes(archive.read(name))
        parts = [
            subprocess.run(
                [str(dexdump), str(Path(directory, name))],
                check=True,
                capture_output=True,
                text=True,
                errors="replace",
            ).stdout
            for name in sorted(dexes)
        ]
    return "\n".join(parts)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    _ = parser.add_argument("--apk", type=Path, required=True)
    _ = parser.add_argument(
        "--surface",
        type=Path,
        default=Path("backends/android/java/dev/blengine/bleng/rust/BlengSeam.java"),
        help="Java source declaring the methods a native caller looks up by name",
    )
    _ = parser.add_argument("--expect-minified", action="store_true")
    _ = parser.add_argument(
        "--dexdump", type=Path, help="override the SDK build-tools binary"
    )
    args = parser.parse_args()

    apk: Path = args.apk
    surface: Path = args.surface
    dexdump: Path = args.dexdump or find_dexdump(sdk_root())

    name = java_class_name(surface)
    wanted = declared_methods(surface)
    if not wanted:
        print(
            f"minified_seam=failed class={name} reason=no-declared-methods",
            flush=True,
        )
        return 1
    dump = apk_dump(apk, dexdump)
    present = methods_in(dump, name)

    print(f"minified_seam_apk={apk}")
    if present is None:
        print(f"minified_seam=failed class={name} reason=class-absent", flush=True)
        return 1
    missing = sorted(wanted - present)
    if args.expect_minified:
        count = obfuscated_classes(dump)
        print(f"minified_seam_obfuscated_classes={count}")
        if count == 0:
            print("minified_seam=failed reason=not-minified", flush=True)
            return 1
    if missing:
        print(
            f"minified_seam=failed class={name} methods={len(wanted) - len(missing)}/{len(wanted)} "
            f"missing={','.join(missing)}",
            flush=True,
        )
        return 1
    print(
        f"minified_seam=passed class={name} methods={len(wanted)}/{len(wanted)}",
        flush=True,
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
