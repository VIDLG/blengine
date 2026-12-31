"""Stage a trusted local CLI on macOS; audit its archive on any release host."""

import hashlib
import json
import struct
import subprocess
import tarfile
import tempfile
import zlib
from pathlib import Path

from tools.packaging.archive import PackageError, _deterministic_tarball
from tools.packaging.release_assets import DESKTOP

BINARY = DESKTOP.package
LICENSE = Path(__file__).resolve().parents[2] / "LICENSE"

# Check embedded names even when the tools are hidden by startup policy.
_DEV_TOOLS = (
    "test_list_scenes",
    "fixture_list_profiles",
    "evidence_list_runs",
    "evidence_verify",
    "evidence_compare",
    "test_run",
    "test_list_jobs",
    "test_job_status",
    "test_cancel_job",
    # Reject candidates built before the developer tools moved out of bleng-mcp.
    "lab_list_scenes",
    "lab_list_profiles",
    "lab_list_runs",
    "lab_verify_evidence",
    "lab_compare_runs",
    "lab_run_offline",
    "lab_list_jobs",
    "lab_job_status",
    "lab_cancel_job",
)


def _check_binary(data: bytes, version: str) -> None:
    # A thin 64-bit little-endian Mach-O executable. CPU alone also matches iOS.
    if len(data) < 32 or struct.unpack_from("<4I", data) != (
        0xFEEDFACF,
        0x100000C,
        0,
        2,
    ):
        raise PackageError("expected a thin arm64 Mach-O executable")
    count, size = struct.unpack_from("<II", data, 16)
    offset, end = 32, 32 + size
    if end > len(data) or count > size // 8:
        raise PackageError("truncated Mach-O load commands")
    platforms = []
    core_bluetooth = False
    for _ in range(count):
        if offset + 8 > end:
            raise PackageError("truncated Mach-O load command")
        cmd, length = struct.unpack_from("<II", data, offset)
        if length < 8 or length % 8 or offset + length > end:
            raise PackageError("invalid Mach-O load command")
        if cmd == 0x32 and length >= 24:  # LC_BUILD_VERSION
            platforms.append(struct.unpack_from("<I", data, offset + 8)[0])
        elif cmd == 0xC and length >= 24:  # LC_LOAD_DYLIB
            start = struct.unpack_from("<I", data, offset + 8)[0]
            library = data[offset + start : offset + length].split(b"\0", 1)[0]
            if library.startswith(
                b"/System/Library/Frameworks/CoreBluetooth.framework/"
            ):
                core_bluetooth = True
        offset += length
    if offset != end or platforms != [1] or not core_bluetooth:
        raise PackageError("expected a macOS CLI linked with CoreBluetooth")
    if version.encode() not in data:
        raise PackageError(f"CLI missing embedded version {version}")
    if any(name.encode() in data for name in _DEV_TOOLS):
        raise PackageError("CLI contains developer MCP tools")


def _probe(binary: Path, version: str) -> None:
    """Only execute the explicit staging input, never a downloaded or manifest-named file."""
    init = {
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "bleng-packaging", "version": "1"},
        },
    }
    initialized = {"jsonrpc": "2.0", "method": "notifications/initialized"}

    def run(args: list[str], stdin: str = "") -> str:
        return subprocess.run(
            [str(binary), "mcp", *args],
            cwd=binary.parent,
            env={},
            input=stdin,
            text=True,
            capture_output=True,
            check=True,
            timeout=15,
        ).stdout

    try:
        help_text = run(["--help"])
        if "--backend" not in help_text or any(
            marker in help_text
            for marker in ("--lab-", "--offline-tests", "--evidence", *_DEV_TOOLS)
        ):
            raise PackageError("expected MCP CLI without lab options")
        reply = run(
            ["--backend", "fake"], f"{json.dumps(init)}\n{json.dumps(initialized)}\n"
        )
        info = json.loads(reply)["result"]["serverInfo"]
        if info["name"] != BINARY or info["version"] != version:
            raise PackageError(f"expected MCP server {BINARY} version {version}")
    except (
        OSError,
        subprocess.SubprocessError,
        ValueError,
        KeyError,
        TypeError,
    ) as error:
        raise PackageError(f"CLI MCP probe failed: {error}") from error


def _metadata(data: bytes, version: str) -> dict:
    return {
        "binary": BINARY,
        "binary_sha256": hashlib.sha256(data).hexdigest(),
        "binary_bytes": len(data),
        "platform": "macos",
        "arch": "arm64",
        "features": ["apple-backend"],
        "extract_to": DESKTOP.filename(version).removesuffix(".tar.gz"),
    }


def _documents(metadata: dict, version: str) -> dict[str, bytes]:
    manifest = {"name": BINARY, "version": version, "kind": DESKTOP.kind, **metadata}
    readme = f"""# BLEngine {version} — macOS (Apple Silicon)

Run `./bleng-desktop --help` from this directory. For MCP over stdio, launch
`./bleng-desktop mcp` (use an absolute path in your client). On macOS this uses
the native Apple backend by default and exposes only `ble_info`, `ble_status`
and `ble_close`. Start with `ble_info` for a check without Bluetooth I/O.
`ble_status` can prompt for Bluetooth permission.

- `--allow-scan` allows bounded scanning without connections.
- `--allow-service UUID` allows service-filtered scanning, connection, discovery
  and reads within that service.
- With a service selected, add `--allow-write` for acknowledged writes or
  `--allow-subscribe` for subscriptions. These permissions are independent.

For an offline demo, explicitly use `mcp --backend fake`. This build does not
include developer tools and is not distribution-signed or notarized.

[CLI and MCP guide](https://github.com/VIDLG/blengine/blob/v{version}/apps/bleng-cli/README.md)
"""
    return {
        "LICENSE": LICENSE.read_bytes(),
        "README.md": readme.encode(),
        "manifest.json": (
            json.dumps(manifest, indent=2, sort_keys=True) + "\n"
        ).encode(),
    }


def stage(source: Path, asset: Path, version: str) -> dict:
    try:
        if (
            source.is_symlink()
            or not source.is_file()
            or not source.stat().st_mode & 0o100
        ):
            raise PackageError(f"expected a regular executable CLI input: {source}")
        data = source.read_bytes()
        _check_binary(data, version)
        metadata = _metadata(data, version)
        with tempfile.TemporaryDirectory() as scratch:
            payload = Path(scratch) / metadata["extract_to"]
            payload.mkdir()
            binary = payload / BINARY
            binary.write_bytes(data)
            binary.chmod(0o755)
            _probe(binary, version)
            for name, content in _documents(metadata, version).items():
                (payload / name).write_bytes(content)
            _deterministic_tarball(payload, asset)
    except OSError as error:
        raise PackageError(f"cannot package CLI {source}: {error}") from error
    return metadata


def verify(asset: Path, version: str, entry: dict) -> dict:
    """Check the exact flat allowlist in memory; never extract or run archive entries."""
    root = DESKTOP.filename(version).removesuffix(".tar.gz")
    try:
        with tarfile.open(asset, "r:gz") as archive:
            files = {}
            for member in archive:
                name = member.name.removeprefix(f"{root}/")
                if (
                    member.name != f"{root}/{name}"
                    or name not in {BINARY, "LICENSE", "README.md", "manifest.json"}
                    or name in files
                    or member.type != tarfile.REGTYPE
                    or member.mode != (0o755 if name == BINARY else 0o644)
                    or not 0 < member.size <= (128 << 20 if name == BINARY else 1 << 20)
                ):
                    raise PackageError(f"invalid CLI archive member: {member.name}")
                stream = archive.extractfile(member)
                if stream is None:
                    raise PackageError(f"missing CLI archive member: {name}")
                files[name] = stream.read()
        if BINARY not in files:
            raise PackageError("missing CLI executable")
        data = files.pop(BINARY)
        _check_binary(data, version)
        metadata = _metadata(data, version)
        if any(entry.get(k) != v for k, v in metadata.items()):
            raise PackageError("CLI binary digest or metadata mismatch")
        if files != _documents(metadata, version):
            raise PackageError("CLI manifest, license or README mismatch")
        return metadata
    except (tarfile.TarError, OSError, EOFError, zlib.error) as error:
        raise PackageError(f"invalid CLI archive {asset}: {error}") from error
