"""Run the installed Rust host's peer-free readiness check for the configured DK pair."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from tools.io.evidence_io import canonical, read_small, require, strict_json
from tools.local_config import LOCAL_CONFIG_PATH, PROJECT_ROOT

from .device_config import read_device_settings, select_devices

SCOPE = "nrfix-native-readiness-v1"
SLOTS = ("a", "b")


def _digest(value: object) -> str:
    require(
        type(value) is str and re.fullmatch(r"[0-9a-f]{64}", value) is not None,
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
        request[slot] = {
            "port": device.port,
            "probe_serial": device.probe_serial,
            "image": str(Path(folder).absolute()),
            "pin": _digest(pin),
            "profile_sha256": hashlib.sha256(
                read_small(device.profile, 1024 * 1024)
            ).hexdigest(),
        }
    return request


def _proof(raw: bytes, request: dict) -> dict:
    proof = strict_json(raw)
    require(proof["scope"] == SCOPE, "unexpected readiness scope")
    overlap = proof["overlap_ms_min"]
    require(type(overlap) is int and overlap > 0, "no proven overlap")
    # Only return the public fields needed by the next run. Never forward a process log.
    result = {"scope": SCOPE, "overlap_ms_min": overlap}
    snapshots = set()
    for slot in SLOTS:
        row = proof[slot]
        cycle = row["advertising"]
        before = _digest(cycle["opening_snapshot_sha256"])
        after = _digest(row["snapshot_sha256"])
        generation = row["generation"]
        observed = cycle["observed_ms"]
        require(
            row["manifest_sha256"] == request[slot]["pin"]
            and row["profile_sha256"] == request[slot]["profile_sha256"]
            and row["idle"] is True
            and row["observation_enabled"] is False
            and type(generation) is int
            and 2 <= generation <= 0xFFFFFFFF
            and type(observed) is int
            and observed >= max(2000, overlap)
            and canonical(cycle)
            == canonical(
                {
                    "opening_generation": generation - 1,
                    "opening_snapshot_sha256": before,
                    "requested_ms": 2000,
                    "observed_ms": observed,
                    "restarts": 0,
                }
            ),
            "inconsistent readiness proof",
        )
        snapshots.update((before, after))
        result[slot] = {
            "manifest_sha256": request[slot]["pin"],
            "image_sha256": _digest(row["image_sha256"]),
            "profile_sha256": request[slot]["profile_sha256"],
            "profile_bin_sha256": _digest(row["profile_bin_sha256"]),
            "generation": generation,
            "opening_snapshot_sha256": before,
            "snapshot_sha256": after,
            "observed_ms": observed,
        }
    require(len(snapshots) == 4, "reused board snapshot")
    return result


def run(args: argparse.Namespace) -> dict:
    require(args.authorize_advertising is True, "advertising authorization required")
    request = _inputs(args)
    binary, pin = args.native
    program = read_small(Path(binary).absolute(), 128 * 1024 * 1024)
    require(
        bool(program) and hashlib.sha256(program).hexdigest() == _digest(pin),
        "unverified native CLI",
    )
    with TemporaryDirectory() as tmp:
        private = Path(tmp).resolve()
        cli = private / "nrfix"
        with cli.open("xb") as stream:
            stream.write(program)
        cli.chmod(0o500)
        process = subprocess.run(
            [cli, "dk", "readiness", "--authorize-advertising"],
            input=canonical(request),
            cwd=private,
            env={"HOME": str(Path.home()), "PATH": str(private / "empty")},
            capture_output=True,
            timeout=45,
            check=False,
        )
        require(process.returncode == 0 and not process.stderr, "native check failed")
        require(
            read_small(cli) == program and _inputs(args) == request,
            "inputs changed during run",
        )
        return _proof(process.stdout, request) | {"native_sha256": pin}


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--native", nargs=2, required=True, metavar=("CLI", "SHA256"))
    for flag in ("--image", "--b-image"):
        parser.add_argument(
            flag, nargs=2, required=True, metavar=("DIR", "MANIFEST_SHA256")
        )
    parser.add_argument("--authorize-advertising", required=True, action="store_true")
    args = parser.parse_args(argv)
    try:
        result = run(args)
    except (
        OSError,
        ValueError,
        RuntimeError,
        KeyError,
        TypeError,
        subprocess.TimeoutExpired,
    ) as error:
        print(f"native DK readiness failed ({type(error).__name__})", file=sys.stderr)
        return 1
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
