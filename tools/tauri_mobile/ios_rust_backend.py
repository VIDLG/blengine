"""Patch a Tauri iOS project for the Rust CoreBluetooth backend.

`tests/consumers/tauri-bleng/gen/apple` is generated and git-ignored, and `tauri ios init`
overwrites it, so the platform wiring is a **re-runnable patch** rather than a committed edit. It
adds two things:

* `CoreBluetooth.framework` to the app target's link dependencies. The Rust backend is linked as a
  static library (`libapp.a`), so the undefined `CBErrorDomain`/`CBATTErrorDomain` symbols are
  resolved by Xcode, not by Cargo.
* the two Bluetooth usage strings iOS requires before a process may create a central manager.

Every anchor is required and named: a Tauri template change fails here instead of producing an app
that only looks wired. After writing, `xcodegen generate` regenerates the `.xcodeproj` (the Tauri
archive step does not).
"""

from __future__ import annotations

import argparse
import shutil
import subprocess
import sys
from pathlib import Path

PROJECT = Path("tests/consumers/tauri-bleng/gen/apple/project.yml")

DEPENDENCY_ANCHOR = "      - sdk: Security.framework\n"
DEPENDENCY_LINE = "      - sdk: CoreBluetooth.framework\n"
PRODUCT_NAME_SPACED = "      PRODUCT_NAME: BLEngine Workbench\n"
PRODUCT_NAME_PATCHED = "      PRODUCT_NAME: BLEngineWorkbench\n"

INFO_ANCHOR = "        LSRequiresIPhoneOS: true\n"
BACKGROUND_MODES_BLOCK = "        UIBackgroundModes:\n          - bluetooth-central\n"
INFO_BLOCK = (
    "        NSBluetoothAlwaysUsageDescription: BLEngine uses Bluetooth to scan for, connect to "
    "and exchange data with Bluetooth Low Energy peripherals.\n"
    "        NSBluetoothPeripheralUsageDescription: BLEngine uses Bluetooth to scan for, connect "
    "to and exchange data with Bluetooth Low Energy peripherals.\n"
    + BACKGROUND_MODES_BLOCK
)


class PatchError(RuntimeError):
    """The generated project does not have the shape this patch knows how to change."""


def missing(spec: str) -> list[str]:
    """What the patch still has to add, by name (empty when already applied)."""
    absent: list[str] = []
    if DEPENDENCY_LINE not in spec:
        absent.append("CoreBluetooth.framework")
    if "NSBluetoothAlwaysUsageDescription" not in spec:
        absent.append("usage strings")
    if "bluetooth-central" not in spec:
        absent.append("background modes")
    if PRODUCT_NAME_SPACED in spec:
        absent.append("product name (no spaces)")
    return absent


def apply(spec: str) -> str:
    """Return `spec` with the framework dependency, usage strings and background mode."""
    if DEPENDENCY_LINE not in spec:
        if DEPENDENCY_ANCHOR not in spec:
            raise PatchError(
                f"anchor {DEPENDENCY_ANCHOR.strip()!r} is gone from the template"
            )
        spec = spec.replace(DEPENDENCY_ANCHOR, DEPENDENCY_ANCHOR + DEPENDENCY_LINE, 1)
    if "NSBluetoothAlwaysUsageDescription" not in spec:
        if INFO_ANCHOR not in spec:
            raise PatchError(
                f"anchor {INFO_ANCHOR.strip()!r} is gone from the template"
            )
        spec = spec.replace(INFO_ANCHOR, INFO_ANCHOR + INFO_BLOCK, 1)
    elif "bluetooth-central" not in spec:
        if INFO_ANCHOR not in spec:
            raise PatchError(
                f"anchor {INFO_ANCHOR.strip()!r} is gone from the template"
            )
        spec = spec.replace(INFO_ANCHOR, INFO_ANCHOR + BACKGROUND_MODES_BLOCK, 1)
    # Physical iOS candidate ownership (`IosCandidateOwner`) and `verify_scan_bundle`
    # require `CFBundleExecutable` to match `[A-Za-z0-9_-]+` (no spaces).
    spec = spec.replace(PRODUCT_NAME_SPACED, PRODUCT_NAME_PATCHED)
    return spec


def regenerate(project: Path) -> None:
    """Run `xcodegen generate` in the generated project's directory."""
    tool = shutil.which("xcodegen")
    if tool is None:
        raise PatchError(
            "xcodegen is required to regenerate the project (brew install xcodegen)"
        )
    subprocess.run(
        [tool, "generate"],
        cwd=project.parent,
        check=True,
        capture_output=True,
        text=True,
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--project",
        type=Path,
        default=PROJECT,
        help="the generated project.yml (default: the workbench's gen/apple)",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="report what is missing instead of writing the patch",
    )
    arguments = parser.parse_args(argv)

    try:
        spec = arguments.project.read_text(encoding="utf-8")
        absent = missing(spec)
        if arguments.check:
            print(
                "ios_rust_backend=applied"
                if not absent
                else f"ios_rust_backend=missing {', '.join(absent)}"
            )
            return 0 if not absent else 1
        if absent:
            arguments.project.write_text(apply(spec), encoding="utf-8")
        regenerate(arguments.project)
        print(f"ios_rust_backend=applied project={arguments.project}")
        return 0
    except (OSError, PatchError, subprocess.CalledProcessError) as error:
        print(f"ios_rust_backend=error {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
