"""Verify the test wheel before Pixi setup and the actual SDK used by RF runs."""

from __future__ import annotations

import hashlib
import platform
import re
import sys
import sysconfig
import tempfile
import zipfile
from collections.abc import Iterator
from contextlib import contextmanager
from contextvars import ContextVar
from importlib import metadata
from importlib.util import find_spec
from pathlib import Path

import tomllib

ROOT = Path(__file__).resolve().parents[1]
WHEELS = Path("tests/peripherals/wheels")
PURE_WHEEL_PATH = re.compile(r"([0-9a-f]{64})/nrfix-(\d+\.\d+\.\d+)-py3-none-any\.whl")
NATIVE_WHEEL_PATH = re.compile(
    r"([0-9a-f]{64})/nrfix-(\d+\.\d+\.\d+)-(cp312-abi3-[A-Za-z0-9_.]+)\.whl"
)
# Kept as an alias for tests/callers that reference the legacy pure-Python pattern.
WHEEL_PATH = PURE_WHEEL_PATH
_ADMITTED: ContextVar[tuple[str, str] | None] = ContextVar("rf_wheel", default=None)

_MACHO_CPU_BY_MACHINE = {
    "arm64": 0x0100000C,
    "x86_64": 0x01000007,
}


def _host_pixi_target() -> str | None:
    machine = platform.machine().lower()
    if sys.platform == "darwin":
        return {"arm64": "osx-arm64", "x86_64": "osx-64"}.get(machine)
    if sys.platform.startswith("linux"):
        return {"x86_64": "linux-64", "amd64": "linux-64"}.get(machine)
    if sys.platform == "win32":
        return {"amd64": "win-64", "x86_64": "win-64"}.get(machine)
    return None


def _expected_native_tag_pattern() -> re.Pattern[str]:
    if sysconfig.get_config_var("Py_GIL_DISABLED"):
        raise ValueError(
            "free-threaded CPython is not admitted for native nrfix wheels"
        )
    machine = platform.machine().lower()
    if sys.platform == "darwin" and machine in ("arm64", "x86_64"):
        return re.compile(rf"cp312-abi3-macosx_\d+_\d+_{machine}")
    if sys.platform.startswith("linux") and machine in ("x86_64", "amd64"):
        return re.compile(r"cp312-abi3-(?:manylinux[0-9_]+_x86_64|linux_x86_64)")
    if sys.platform == "win32" and machine in ("amd64", "x86_64"):
        return re.compile(r"cp312-abi3-win_amd64")
    raise ValueError(
        f"unsupported host platform for native nrfix wheel: {sys.platform}/{machine}"
    )


def _check_native_binary(archive: zipfile.ZipFile) -> None:
    native_members = [
        name
        for name in archive.namelist()
        if name.startswith("nrfix/_native.") and name.endswith((".so", ".pyd"))
    ]
    if len(native_members) != 1:
        raise ValueError(
            "native nrfix wheel must contain exactly one _native extension"
        )
    if sys.platform == "darwin":
        machine = platform.machine().lower()
        cpu = _MACHO_CPU_BY_MACHINE.get(machine)
        if cpu is None:
            raise ValueError(f"unsupported macOS architecture: {machine}")
        header = archive.read(native_members[0])[:8]
        if header != b"\xcf\xfa\xed\xfe" + cpu.to_bytes(4, "little"):
            raise ValueError(
                f"native nrfix extension architecture mismatch for {machine}"
            )


def _resolve_wheel_entry(project: dict) -> Path | None:
    target = _host_pixi_target()
    target_dep = None
    if target is not None:
        target_dep = (
            project.get("target", {})
            .get(target, {})
            .get("pypi-dependencies", {})
            .get("nrfix")
        )
    common_dep = project.get("pypi-dependencies", {}).get("nrfix")
    entry = target_dep if target_dep is not None else common_dep
    if entry is None:
        has_any_target_pin = any(
            isinstance(section, dict)
            and section.get("pypi-dependencies", {}).get("nrfix") is not None
            for section in project.get("target", {}).values()
        )
        if has_any_target_pin:
            return None
        raise ValueError("expected a pinned nrfix wheel in pixi.toml")
    try:
        return Path(entry["path"])
    except (KeyError, TypeError) as error:
        raise ValueError("expected a pinned nrfix wheel in pixi.toml") from error


def verify_wheel_file(path: Path, expected_sha256: str) -> tuple[str, str, str]:
    """Verify a standalone pure-Python or host-compatible native abi3 nrfix wheel.

    Returns ``(version, sha256, kind)`` where ``kind`` is ``"pure"`` or ``"native"``.
    """
    if (
        not re.fullmatch(r"[0-9a-f]{64}", expected_sha256)
        or expected_sha256 == "0" * 64
    ):
        raise ValueError("expected a lowercase non-zero SHA-256 wheel pin")
    if not path.is_file() or path.is_symlink():
        raise ValueError(f"nrfix wheel is not a regular file: {path.name}")
    data = path.read_bytes()
    actual = hashlib.sha256(data).hexdigest()
    if actual != expected_sha256:
        raise ValueError(f"nrfix wheel SHA-256 mismatch: {path.name}")
    pure = re.fullmatch(r"nrfix-(\d+\.\d+\.\d+)-py3-none-any\.whl", path.name)
    if pure:
        return pure.group(1), actual, "pure"
    native = re.fullmatch(
        r"nrfix-(\d+\.\d+\.\d+)-(cp312-abi3-[A-Za-z0-9_.]+)\.whl", path.name
    )
    if not native:
        raise ValueError(f"unsupported nrfix wheel filename: {path.name}")
    version, tag = native.groups()
    if not _expected_native_tag_pattern().fullmatch(tag):
        raise ValueError(
            f"native nrfix wheel tag {tag!r} does not match this host platform"
        )
    with zipfile.ZipFile(path) as archive:
        _check_native_binary(archive)
    return version, actual, "native"


def has_host_wheel(root: Path = ROOT) -> bool:
    """Return True when ``pixi.toml`` pins a ``nrfix`` wheel for the current host."""
    project = tomllib.loads((root / "pixi.toml").read_text("utf-8"))
    return _resolve_wheel_entry(project) is not None


def pinned_wheel(root: Path = ROOT) -> tuple[Path, str, str]:
    """The path itself pins content, including rebuilds with the same package version."""
    project = tomllib.loads((root / "pixi.toml").read_text("utf-8"))
    relative = _resolve_wheel_entry(project)
    if relative is None:
        raise ValueError(
            f"no nrfix wheel is pinned for host platform {_host_pixi_target()!r}"
        )
    try:
        under_wheels = relative.relative_to(WHEELS).as_posix()
    except ValueError as error:
        raise ValueError(
            "expected a regular nrfix wheel under tests/peripherals/wheels/<sha256>/"
        ) from error
    pure_match = PURE_WHEEL_PATH.fullmatch(under_wheels)
    native_match = NATIVE_WHEEL_PATH.fullmatch(under_wheels)
    path = root / relative
    if (
        not pure_match and not native_match
    ) or path.resolve() != root.resolve() / relative:
        raise ValueError(
            "expected a regular nrfix wheel under tests/peripherals/wheels/<sha256>/"
        )
    digest = (pure_match or native_match).group(1)  # type: ignore[union-attr]
    version, verified_digest, _kind = verify_wheel_file(path, digest)
    return path, version, verified_digest


def verify_all_target_wheels(root: Path = ROOT) -> list[tuple[str, str, str]]:
    """Verify SHA-256 and path integrity for all target-pinned wheels in ``pixi.toml``."""
    project = tomllib.loads((root / "pixi.toml").read_text("utf-8"))
    results: list[tuple[str, str, str]] = []
    for target_name, section in sorted(project.get("target", {}).items()):
        if not isinstance(section, dict):
            continue
        entry = section.get("pypi-dependencies", {}).get("nrfix")
        if entry is None:
            continue
        relative = Path(entry["path"])
        under_wheels = relative.relative_to(WHEELS).as_posix()
        match = NATIVE_WHEEL_PATH.fullmatch(under_wheels) or PURE_WHEEL_PATH.fullmatch(
            under_wheels
        )
        path = root / relative
        if not match or path.resolve() != root.resolve() / relative:
            raise ValueError(f"invalid nrfix wheel pin for {target_name}: {relative}")
        digest = match.group(1)
        version = match.group(2)
        if not path.is_file() or path.is_symlink():
            raise ValueError(f"nrfix wheel is not a regular file: {path.name}")
        actual = hashlib.sha256(path.read_bytes()).hexdigest()
        if actual != digest:
            raise ValueError(f"nrfix wheel SHA-256 mismatch: {path.name}")
        results.append((target_name, version, actual))
    if not results:
        raise ValueError("expected a pinned nrfix wheel in pixi.toml")
    return results


def runtime_identity(root: Path = ROOT) -> dict[str, str]:
    """Check the installed files against the pin and any active RF admission.

    File equality alone cannot attest previously imported Python code. Managed
    entry points must enter `rf_runtime()` before loading the SDK.
    """
    path, version, digest = pinned_wheel(root)
    admitted = _ADMITTED.get()
    if admitted is not None and admitted != (version, digest):
        raise ValueError(
            "nrfix pin changed during RF execution. Restart in a fresh process"
        )
    spec = find_spec("nrfix")
    if not spec or not spec.origin or metadata.version("nrfix") != version:
        raise ValueError(
            f"install the pinned nrfix {version} wheel with pixi install --locked"
        )
    installed = Path(spec.origin).resolve().parent
    with zipfile.ZipFile(path) as wheel:
        expected = {
            name
            for name in wheel.namelist()
            if name.startswith("nrfix/") and not name.endswith("/")
        }
        actual = {
            file.relative_to(installed.parent).as_posix()
            for file in installed.rglob("*")
            if file.is_file() and "__pycache__" not in file.parts
        }
        if not expected or actual != expected:
            raise ValueError(
                "installed nrfix package files differ from the pinned wheel"
            )
        for member in sorted(expected):
            if (installed.parent / member).read_bytes() != wheel.read(member):
                raise ValueError(f"installed {member} differs from the pinned wheel")
    return {"version": version, "sha256": digest}


@contextmanager
def rf_runtime() -> Iterator[None]:
    """Admit one cold managed RF command, including its deferred SDK imports."""
    for name in tuple(sys.modules):
        package = name.partition(".")[0]
        if package in {"nrfix", "nrftest"}:
            raise ValueError(
                f"{package} was imported before RF runtime verification. "
                "Run in a fresh Python process"
            )
    identity = runtime_identity()
    # -B suppresses writes but Python still reads timestamp-valid caches. Keep
    # the private cache for the whole command, including lazy fault replay.
    with tempfile.TemporaryDirectory(prefix="bleng-rf-pycache-") as cache:
        previous = sys.pycache_prefix
        token = _ADMITTED.set((identity["version"], identity["sha256"]))
        try:
            sys.pycache_prefix = cache
            yield
        finally:
            sys.pycache_prefix = previous
            _ADMITTED.reset(token)


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "--verify-wheel":
        version, digest, kind = verify_wheel_file(Path(sys.argv[2]), sys.argv[3])
        print(f"nrfix={version} kind={kind} sha256={digest}")
    elif len(sys.argv) == 1:
        project = tomllib.loads((ROOT / "pixi.toml").read_text("utf-8"))
        if _resolve_wheel_entry(project) is not None:
            _, version, digest = pinned_wheel()
            print(f"nrfix={version} sha256={digest}")
        else:
            verified = verify_all_target_wheels()
            for target_name, version, digest in verified:
                print(f"nrfix={version} target={target_name} sha256={digest}")
    else:
        raise SystemExit(
            "usage: python -m tools.fixture_runtime [--verify-wheel <wheel> <sha256>]"
        )
