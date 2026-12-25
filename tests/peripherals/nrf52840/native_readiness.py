"""Run the pinned single-protocol Rust ``nrfix inspect`` readiness check for DK-A and DK-B."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from tools.io import host_command
from tools.io.evidence_io import read_small, require, strict_json
from tools.local_config import LOCAL_CONFIG_PATH, PROJECT_ROOT

from .device_config import read_device_settings, select_devices

SCOPE = "nrfix-native-readiness-v2"
SLOTS = ("a", "b")
REQUIRED_HANDLES = (
    "service_changed",
    "service_changed_ccc",
    "read_write",
    "updates",
    "updates_ccc",
    "indications",
    "indications_ccc",
    "read_only",
    "write_only",
    "description",
)


def _digest(value: object) -> str:
    require(
        type(value) is str
        and re.fullmatch(r"[0-9a-f]{64}", value) is not None
        and value != "0" * 64,
        "invalid SHA-256",
    )
    return value


def _inputs(args: argparse.Namespace) -> dict:
    devices = select_devices(
        read_device_settings(LOCAL_CONFIG_PATH),
        names=("dk_a", "dk_b"),
        project_root=PROJECT_ROOT,
    )
    request = {}
    for slot, device, (folder, pin) in zip(
        SLOTS, devices, (args.image, args.b_image), strict=True
    ):
        image_dir = Path(folder).absolute()
        manifest = image_dir / "manifest.json" if image_dir.is_dir() else image_dir
        request[slot] = {
            "port": device.port,
            "probe_serial": device.probe_serial,
            "manifest": str(manifest),
            "pin": _digest(pin),
            "profile_sha256": hashlib.sha256(
                read_small(device.profile, 1024 * 1024)
            ).hexdigest(),
        }
    return request


def _is_zero_int(value: object) -> bool:
    return type(value) is int and value == 0


def _is_non_negative_int(value: object) -> bool:
    return type(value) is int and value >= 0


def _verify_inspection(raw: bytes, expected: dict) -> dict:
    doc = strict_json(raw)
    image_sha = _digest(doc.get("image_sha256"))
    profile_sha = _digest(doc.get("profile_sha256"))
    handles = doc.get("handles")
    require(
        profile_sha == expected["profile_sha256"]
        and _is_zero_int(doc.get("mode"))
        and _is_zero_int(doc.get("active_connections"))
        and _is_zero_int(doc.get("active_fault_rules"))
        and _is_zero_int(doc.get("active_burst_id"))
        and _is_zero_int(doc.get("resyncs"))
        and _is_non_negative_int(doc.get("generation"))
        and _is_non_negative_int(doc.get("database_epoch"))
        and _is_non_negative_int(doc.get("disconnects"))
        and isinstance(handles, dict)
        and all(
            type(handles.get(name)) is int and handles[name] > 0
            for name in REQUIRED_HANDLES
        ),
        "inconsistent readiness inspection",
    )
    return {
        "manifest_sha256": expected["pin"],
        "image_sha256": image_sha,
        "profile_sha256": profile_sha,
        "generation": doc["generation"],
        "database_epoch": doc["database_epoch"],
        "disconnects": doc["disconnects"],
        "handles": {name: handles[name] for name in REQUIRED_HANDLES},
    }


def _proof(inspections: dict[str, bytes], request: dict) -> dict:
    result: dict[str, object] = {"scope": SCOPE}
    images: set[str] = set()
    profiles: set[str] = set()
    for slot in SLOTS:
        verified = _verify_inspection(inspections[slot], request[slot])
        images.add(verified["image_sha256"])
        profiles.add(verified["profile_sha256"])
        result[slot] = verified
    require(len(images) == 2 and len(profiles) == 2, "duplicate slot image or profile")
    return result


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--native", nargs=2, required=True, metavar=("CLI", "SHA256"))
    parser.add_argument(
        "--image", nargs=2, required=True, metavar=("RUSTBUILD_OR_MANIFEST", "SHA256")
    )
    parser.add_argument(
        "--b-image", nargs=2, required=True, metavar=("RUSTBUILD_OR_MANIFEST", "SHA256")
    )
    args = parser.parse_args(argv)
    try:
        native_pin = _digest(args.native[1])
        binary = read_small(Path(args.native[0]).absolute(), 64 * 1024 * 1024)
        require(hashlib.sha256(binary).hexdigest() == native_pin, "native CLI mismatch")
        request = _inputs(args)
        env = {
            k: v
            for k, v in os.environ.items()
            if k in ("HOME", "PATH", "USER", "TMPDIR")
        }
        inspections: dict[str, bytes] = {}
        with TemporaryDirectory(prefix="nrfix-readiness-") as tmp:
            copied = Path(tmp) / "nrfix"
            copied.write_bytes(binary)
            copied.chmod(0o500)
            for slot in SLOTS:
                entry = request[slot]
                try:
                    completed = host_command.run(
                        [
                            str(copied),
                            "inspect",
                            "--port",
                            entry["port"],
                            "--probe-serial",
                            entry["probe_serial"],
                            "--manifest",
                            entry["manifest"],
                            "--pin",
                            entry["pin"],
                        ],
                        cwd=None,
                        env=env,
                        timeout=30,
                        check=False,
                        merge_stderr=False,
                    )
                except host_command.HostCommandError:
                    raise ValueError(
                        f"nrfix inspect failed to start for {slot}"
                    ) from None
                except subprocess.TimeoutExpired:
                    raise ValueError(f"nrfix inspect timed out for {slot}") from None
                require(completed.returncode == 0, f"nrfix inspect failed for {slot}")
                inspections[slot] = (completed.stdout or "").encode("utf-8")
        require(_inputs(args) == request, "device config or profile drifted")
        report = _proof(inspections, request)
        report["native_sha256"] = native_pin
        print(json.dumps(report, sort_keys=True))
        return 0
    except (
        OSError,
        ValueError,
        KeyError,
        subprocess.SubprocessError,
        host_command.HostCommandError,
    ) as error:
        print(f"native_readiness=failed error={error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
