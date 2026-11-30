"""Add the shared Apple launcher to a Tauri iOS project created by `tauri ios init`.

`tests/consumers/tauri-bleng/gen/apple` is generated and git-ignored, and `init` overwrites it, so the
platform wiring is a **re-runnable patch** rather than a committed edit. It adds four things:

* the local SwiftPM package that carries the `@_cdecl` Apple launcher
  (`platforms/apple-host`, the same package `bleng-host/build.rs` links on macOS),
* the app target's dependency on that package's product, so the final app link resolves the
  launcher symbol (Cargo cannot build a SwiftPM package for an iOS destination),
* the two Bluetooth usage strings iOS requires before CoreBluetooth may be created,
* the app's deployment target, raised to what those packages declare. Tauri's template starts
  at iOS 15.0 while `platforms/apple` and the launcher package are `.iOS(.v16)`; linking 16.0
  objects into a 15.0 target produces four `was built for newer 'iOS-simulator' version`
  warnings and a minimum-OS claim the binary does not meet.

Every anchor is required and named: a Tauri template change fails here instead of producing an app
that only looks wired. `--check` reports without writing.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

PACKAGE = "BlengAppleLauncher"
# Relative to `gen/apple`, where XcodeGen resolves package paths.
PACKAGE_PATH = "../../../../../platforms/apple-host"

PACKAGES_BLOCK = f"""packages:
  {PACKAGE}:
    path: {PACKAGE_PATH}
"""

DEPENDENCY_ANCHOR = "      - framework: libapp.a\n        embed: false\n"
DEPENDENCY_BLOCK = f"""      - package: {PACKAGE}
        product: {PACKAGE}
"""

INFO_ANCHOR = "        LSRequiresIPhoneOS: true\n"
INFO_BLOCK = """        NSBluetoothAlwaysUsageDescription: Bleng needs Bluetooth to scan for and talk to BLE peripherals.
        NSBluetoothPeripheralUsageDescription: Bleng needs Bluetooth to scan for and talk to BLE peripherals.
"""

# `options.deploymentTarget.iOS`, one four-space indented line in Tauri's template.
DEPLOYMENT_RE = re.compile(r"(?m)^    iOS: (\S+)$")
MINIMUM_IOS = (16, 0)


class PatchError(RuntimeError):
    """The generated project does not have the shape this patch knows how to change."""


def _ios_version(spec: str) -> tuple[int, ...] | None:
    """The app's declared minimum iOS version, or `None` when the anchor is gone."""
    match = DEPLOYMENT_RE.search(spec)
    if match is None:
        return None
    return tuple(int(part) for part in match.group(1).split(".")[:2])


def missing(spec: str) -> list[str]:
    """Which parts of the patch are absent from `spec` (empty means fully applied)."""
    absent: list[str] = []
    # The exact package path matters: a checkout that moved leaves the block in place with a
    # stale relative path, which a presence-only test would call applied.
    if f"{PACKAGE}:\n    path: {PACKAGE_PATH}" not in spec:
        absent.append("packages")
    if f"- package: {PACKAGE}" not in spec:
        absent.append("dependency")
    if "NSBluetoothAlwaysUsageDescription" not in spec:
        absent.append("bluetooth-usage")
    version = _ios_version(spec)
    if version is None or version < MINIMUM_IOS:
        absent.append("deployment-target")
    return absent


def apply(spec: str) -> str:
    """Return `spec` with the patch applied; idempotent, and anchor-checked."""
    absent = missing(spec)
    if not absent:
        return spec
    if DEPENDENCY_ANCHOR not in spec:
        raise PatchError(
            "the generated app target no longer links `libapp.a` the way this patch anchors on"
        )
    if INFO_ANCHOR not in spec:
        raise PatchError(
            "the generated app target no longer declares `LSRequiresIPhoneOS`"
        )
    if _ios_version(spec) is None:
        raise PatchError(
            "the generated project no longer declares `deploymentTarget: iOS`"
        )

    if "dependency" in absent:
        spec = spec.replace(DEPENDENCY_ANCHOR, DEPENDENCY_ANCHOR + DEPENDENCY_BLOCK, 1)
    if "bluetooth-usage" in absent:
        spec = spec.replace(INFO_ANCHOR, INFO_ANCHOR + INFO_BLOCK, 1)
    if "deployment-target" in absent:
        spec = DEPLOYMENT_RE.sub(
            f"    iOS: {'.'.join(str(part) for part in MINIMUM_IOS)}", spec, count=1
        )
    if "packages" in absent:
        stale = re.search(
            rf"^(\s*{re.escape(PACKAGE)}:\n\s*path: )[^\n]+$", spec, re.MULTILINE
        )
        if stale is not None:
            # A moved checkout leaves the block behind with an old path; rewrite in place
            # instead of appending a second `packages:` block.
            spec = (
                spec[: stale.start()]
                + f"{stale.group(1)}{PACKAGE_PATH}"
                + spec[stale.end() :]
            )
        else:
            spec = spec.rstrip("\n") + "\n\n" + PACKAGES_BLOCK
    return spec


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--spec",
        type=Path,
        default=Path("tests/consumers/tauri-bleng/gen/apple/project.yml"),
        help="the project.yml produced by `cargo tauri ios init`",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="report what is missing instead of writing the patch",
    )
    args = parser.parse_args(argv)

    try:
        current = args.spec.read_text(encoding="utf-8")
    except OSError as error:
        print(f"ios_apple_link: cannot read {args.spec}: {error}", file=sys.stderr)
        return 1
    absent = missing(current)
    if args.check:
        if absent:
            print(f"ios_apple_link=missing parts={','.join(absent)}", file=sys.stderr)
            return 1
        print("ios_apple_link=applied")
        return 0
    try:
        patched = apply(current)
    except PatchError as error:
        print(f"ios_apple_link: {error}", file=sys.stderr)
        return 1
    if patched != current:
        args.spec.write_text(patched, encoding="utf-8", newline="\n")
    print(f"ios_apple_link=applied parts={','.join(absent) if absent else 'none'}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
