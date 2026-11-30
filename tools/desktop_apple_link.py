"""Verify the macOS desktop binary's Apple backend linkage.

The Rust desktop host links the Swift `AppleBleBackend`, and that Swift package
references the canonical `uniffi_blehub_*` symbols provided by the Rust binary.
This gate inspects the *linked* binary, not the source graph:

- the Apple launcher symbol is present (the Swift shim was compiled in),
- the Rust `deliver_backend` export is present (the Rust side resolved it),
- no separate `libblehub_uniffi`/`libbleng_uniffi` dynamic library is linked. A
  second runtime copy would own a second ticket registry and break the backend
  handoff, so it fails closed,
- every `@rpath/...` dependency is resolvable: at least one `LC_RPATH` must lead
  to it, or it must live in the dyld shared cache (`/usr/lib/swift`, where the
  Swift runtime dylibs live on macOS 11+). A binary can link and still abort at
  launch with `Library not loaded: @rpath/libswift_Concurrency.dylib`, so the link
  is not the proof.

It never runs the binary, touches the radio, or requires a device.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from pathlib import Path

REQUIRED_SYMBOLS: tuple[str, ...] = (
    "_bleng_apple_launch_backend",
    "_uniffi_blehub_fn_func_deliver_backend",
)
FORBIDDEN_DYLIB_MARKERS: tuple[str, ...] = (
    "libblehub_uniffi.",
    "libbleng_uniffi.",
)
#: Where the OS keeps the Swift runtime. The dylibs are in the dyld shared cache and have
#: no file on disk, so they cannot be tested with `is_file()`.
SHARED_CACHE_PREFIX = "/usr/lib/swift/"

Command = Callable[[Sequence[str]], str]


def _run(command: Sequence[str]) -> str:
    """Run one inspection command and return its standard output."""
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout


def parse_nm(output: str) -> set[str]:
    """Return the symbol names in `nm -gU` output."""
    symbols: set[str] = set()
    for line in output.splitlines():
        tokens = line.split()
        if not tokens:
            continue
        name = tokens[-1]
        if name.startswith("_"):
            symbols.add(name)
    return symbols


def parse_otool(output: str) -> list[str]:
    """Return the dynamic library paths in `otool -L` output."""
    dependencies: list[str] = []
    for index, line in enumerate(output.splitlines()):
        stripped = line.strip()
        if index == 0 or not stripped or ".dylib" not in stripped:
            # The first line names the inspected binary itself.
            continue
        path = stripped.split(" (", 1)[0].strip()
        if path:
            dependencies.append(path)
    return dependencies


@dataclass(frozen=True)
class Report:
    """The linkage violations for one binary. Empty fields mean a pass."""

    missing_symbols: tuple[str, ...]
    forbidden_dependencies: tuple[str, ...]
    unresolvable_rpath_dependencies: tuple[str, ...] = ()

    @property
    def ok(self) -> bool:
        """Whether the binary passed every linkage check."""
        return not (
            self.missing_symbols
            or self.forbidden_dependencies
            or self.unresolvable_rpath_dependencies
        )


def parse_otool_load(output: str) -> list[str]:
    """Return the `LC_RPATH` paths in `otool -l` output."""
    lines = output.splitlines()
    rpaths: list[str] = []
    for index, line in enumerate(lines):
        if line.strip() != "cmd LC_RPATH":
            continue
        for following in lines[index + 1 : index + 4]:
            stripped = following.strip()
            if stripped.startswith("path "):
                # `path /usr/lib/swift (offset 12)`
                rpaths.append(stripped.removeprefix("path ").split(" (", 1)[0].strip())
                break
    return rpaths


def _expand(rpath: str, binary_dir: Path) -> Path:
    """Resolve the dyld placeholders a macOS rpath may contain."""
    for placeholder in ("@executable_path", "@loader_path"):
        if rpath.startswith(placeholder):
            return Path(str(binary_dir) + rpath[len(placeholder) :])
    return Path(rpath)


def unresolvable_rpath_dependencies(
    dependencies: Sequence[str], rpaths: Sequence[str], binary_dir: Path
) -> tuple[str, ...]:
    """`@rpath/...` entries dyld could not resolve.

    dyld tries every `LC_RPATH` as a prefix, so a dependency is resolvable when one of
    those prefixes yields the path. The dyld shared cache counts: on macOS 11+ the Swift
    runtime has no file on disk, so anything under `/usr/lib/swift/` is accepted as-is.
    """
    unresolved: list[str] = []
    for dependency in dependencies:
        if not dependency.startswith("@rpath/"):
            continue
        name = dependency.removeprefix("@rpath/")
        resolved = [_expand(rpath, binary_dir) / name for rpath in rpaths]
        if any(
            candidate.is_file() or str(candidate).startswith(SHARED_CACHE_PREFIX)
            for candidate in resolved
        ):
            continue
        unresolved.append(dependency)
    return tuple(unresolved)


def evaluate(
    symbols: set[str],
    dependencies: Sequence[str],
    rpaths: Sequence[str] = (),
    binary_dir: Path | None = None,
) -> Report:
    """Evaluate parsed symbol and dependency facts against the linkage rules."""
    missing = tuple(symbol for symbol in REQUIRED_SYMBOLS if symbol not in symbols)
    forbidden = tuple(
        dependency
        for dependency in dependencies
        if any(marker in dependency for marker in FORBIDDEN_DYLIB_MARKERS)
    )
    unresolved = unresolvable_rpath_dependencies(
        dependencies, rpaths, Path.cwd() if binary_dir is None else binary_dir
    )
    return Report(missing, forbidden, unresolved)


def verify(binary: Path, *, run: Command = _run) -> Report:
    """Inspect one linked binary and return its linkage report."""
    if not binary.is_file():
        raise FileNotFoundError(binary)
    symbols = parse_nm(run(("nm", "-gU", str(binary))))
    dependencies = parse_otool(run(("otool", "-L", str(binary))))
    rpaths = parse_otool_load(run(("otool", "-l", str(binary))))
    return evaluate(symbols, dependencies, rpaths, binary.resolve().parent)


def main(argv: Sequence[str] | None = None) -> int:
    """CLI entry point: verify one Apple-linked desktop binary."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("verify",))
    parser.add_argument("binary", type=Path)
    arguments = parser.parse_args(argv)

    try:
        report = verify(arguments.binary)
    except FileNotFoundError:
        print(
            f"desktop_apple_link: binary not found: {arguments.binary}",
            file=sys.stderr,
        )
        return 2
    except (OSError, subprocess.CalledProcessError) as error:
        print(f"desktop_apple_link: inspection failed: {error}", file=sys.stderr)
        return 2

    if report.ok:
        print(f"verified Apple backend linkage: {arguments.binary}")
        return 0

    for symbol in report.missing_symbols:
        print(f"missing symbol: {symbol}", file=sys.stderr)
    for dependency in report.forbidden_dependencies:
        print(
            "forbidden second runtime copy (would own a second ticket registry): "
            f"{dependency}",
            file=sys.stderr,
        )
    for dependency in report.unresolvable_rpath_dependencies:
        print(
            "unresolvable @rpath dependency (the binary would abort at launch): "
            f"{dependency}",
            file=sys.stderr,
        )
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
