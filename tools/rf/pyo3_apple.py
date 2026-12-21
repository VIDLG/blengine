"""Run one Apple scene against an installed DK with a separately pinned PyO3 owner."""

from __future__ import annotations

import argparse
import io
import json
import os
import platform
import re
import stat
import struct
import subprocess
import sys
import sysconfig
import tempfile
import time
import uuid
import zipfile
from builtins import BaseExceptionGroup
from contextlib import contextmanager
from email.parser import BytesHeaderParser
from pathlib import Path
from types import SimpleNamespace

from tools.fixture_runtime import pinned_wheel, rf_runtime
from tools.io import host_command
from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.io.evidence_files import zip_directory_bound
from tools.io.evidence_io import read_small, require, strict_json
from tools.rf import candidate_apple, native_compare, pyo3_held
from tools.rf import native_apple as native
from tools.rf.candidate_compare import _checked
from tools.rf.candidate_replay import _PROFILES, _hex, _match

SCOPE = "nrfix-pyo3-apple-read-v1"
GATT_SCOPE = "nrfix-pyo3-apple-gatt-v1"
READ = "read-once"
TEST = candidate_apple.TESTS["gatt"][1]
TAG = "cp312-abi3-macosx_11_0_arm64"
ABI = "cpython-313-darwin"
PACKAGE = ("__init__.py", "_native.abi3.so", "_native.pyi", "receipts.py", "py.typed")


def _distribution():
    _, version, _ = pinned_wheel()
    return version, f"nrfix-{version}.dist-info"


MARKERS = ("read-verified", "disposed")
SECONDS = 30


def _platform():
    require(
        sys.platform == "darwin"
        and sys.implementation.name == "cpython"
        and sysconfig.get_config_var("SOABI") == ABI
        and platform.machine() == "arm64"
        and int(platform.mac_ver()[0].split(".")[0]) >= 11,
        "expected standard CPython 3.13 on macOS arm64",
    )


def _wheel(path, pin, target=None):
    # This lane admits only the reviewed layout. Never install or extract a wheel.
    version, dist = _distribution()
    require(path.name == f"nrfix-{version}-{TAG}.whl", "unexpected wheel name")
    stream = io.BytesIO(_checked(path, _hex(pin, "PyO3 wheel")))
    names = {f"nrfix/{name}" for name in PACKAGE} | {
        f"{dist}/{name}" for name in ("METADATA", "WHEEL", "RECORD", "licenses/LICENSE")
    }
    zip_directory_bound(stream, max_entries=len(names), require=require)
    with zipfile.ZipFile(stream) as wheel:
        entries = wheel.infolist()
        require(
            len(entries) == len(names)
            and set(wheel.namelist()) == names
            and all(
                item.orig_filename == item.filename
                and stat.S_IFMT(item.external_attr >> 16) in (0, stat.S_IFREG)
                and item.file_size <= 16 * 1024 * 1024
                for item in entries
            ),
            "unexpected PyO3 wheel inventory",
        )
        for file, fields in (
            (
                "METADATA",
                {"Name": "nrfix", "Version": version, "Requires-Python": ">=3.12"},
            ),
            ("WHEEL", {"Root-Is-Purelib": "false", "Tag": TAG}),
        ):
            headers = BytesHeaderParser().parsebytes(wheel.read(f"{dist}/{file}"))
            require(
                not headers.defects and not headers.get_all("Requires-Dist"),
                "unexpected wheel dependency or malformed metadata",
            )
            for key, value in fields.items():
                require(headers.get_all(key) == [value], "wrong wheel metadata")
        payload = {name: wheel.read(f"nrfix/{name}") for name in PACKAGE}
    # Thin little-endian mach_header_64, CPU_TYPE_ARM64, ARM64_ALL, MH_DYLIB.
    extension = payload["_native.abi3.so"]
    require(
        len(extension) >= 32
        and struct.unpack_from("<4I", extension) == (0xFEEDFACF, 0x0100000C, 0, 6),
        "wrong Mach-O extension",
    )
    if target is not None:
        package = target / "nrfix"
        package.mkdir(mode=0o700)
        for name, data in payload.items():
            with (package / name).open("xb") as output:
                output.write(data)


def _inputs(source, build, wheel, central, pins, target=None):
    slot = pins["slot"]
    session = pins["session_id"]
    require(slot in ("a", "b"), "wrong slot")
    require(str(uuid.UUID(session, version=4)) == session, "invalid session")
    manifest = build / "manifest.json"
    dk = _hex(pins["candidate_manifest_sha256"], "DK manifest")
    host = SimpleNamespace(
        source=source,
        slot=slot,
        pin=pins["host_manifest_sha256"],
        candidate_manifest=(manifest, dk),
    )
    with tempfile.TemporaryDirectory() as archive:
        copied = Path(archive).resolve()
        identities = native._host(host, copied)
        projection = sha256_file(copied / "profile.bin")
    candidate = strict_json(_checked(manifest, dk))
    for key in ("image_sha256", "profile_sha256"):
        _match(candidate[key], identities[key])
    _match(candidate["profile_bin_sha256"], projection)
    for name, key in (
        ("profile.bin", "profile_bin"),
        ("image.bin", "bin"),
        ("image.elf", "elf"),
    ):
        _checked(build / name, _hex(candidate[f"{key}_sha256"], key))
    _wheel(wheel, pins["wheel_sha256"], target)
    require(
        central.is_file()
        and sha256_file(central) == _hex(pins["central_sha256"], "Central"),
        "wrong Apple binary",
    )
    inputs = identities | {
        "scope": SCOPE,
        "slot": slot,
        "session_id": session,
        "host_manifest_sha256": host.pin,
        "candidate_manifest_sha256": dk,
        "profile_bin_sha256": projection,
        "central_sha256": pins["central_sha256"],
        "wheel_sha256": pins["wheel_sha256"],
        "wheel_tag": TAG,
        "python_abi": ABI,
        "opening_snapshot_sha256": _hex(
            pins["opening_snapshot_sha256"], "opening snapshot"
        ),
    }
    # Preserve the original read-once attempt and pass inventories exactly.
    scene = pins.get("scene", READ)
    flags = candidate.get("inputs", {}).get("rustflags", [])
    lab = "--cfg=nrfix_ack_lab"
    require(
        type(flags) is list and flags.count(lab) == int(scene == pyo3_held.RESOLVE),
        "wrong UART ACK lab selection",
    )
    if scene == pyo3_held.RESOLVE:
        require(
            slot == "a"
            and pins.get("target") in ("read", "write")
            and "ccc_role" not in pins,
            "UART ACK lab requires a DK A read or write",
        )
        inputs.update(
            scope=pins.get("scope", pyo3_held.RESOLVE_SCOPE),
            scene=scene,
            protocol="pyo3",
            target=pins["target"],
            hold_ms=pyo3_held.RESOLVE_HOLD_MS,
        )
        require(inputs["scope"] in pyo3_held.RESOLVE_SCOPES, "unexpected RESOLVE scope")
    elif scene in pyo3_held.EXPIRY_SCENES:
        # Only archived, explicitly pinned read evidence can omit the target.
        scope = pins.get("scope", pyo3_held.SCOPE)
        if scope == pyo3_held.SCOPE:
            require(
                pins.get("target") in pyo3_held.TARGETS,
                "missing or unknown held target",
            )
            inputs["target"] = pins["target"]
            if "ccc_role" in pins:
                require(
                    pins["target"] in ("enable", "disable")
                    and pins["ccc_role"] in pyo3_held.CCC_VALUES,
                    "CCC role requires enable or disable",
                )
                inputs["ccc_role"] = pins["ccc_role"]
        else:
            require(
                scope in (pyo3_held.LEGACY_SCOPE, pyo3_held.READ_SCOPE)
                and "target" not in pins,
                "unexpected legacy held scope or target",
            )
        inputs.update(
            scope=scope, scene=scene, protocol="pyo3", hold_ms=pyo3_held.HOLD_MS
        )
    elif scene != READ:
        require(scene in candidate_apple.TESTS, "unknown Apple scene")
        inputs.update(scope=GATT_SCOPE, scene=scene, protocol="pyo3")
    profile = _checked(
        _PROFILES / f"multifunction-rf-v2-{slot}.json", inputs["profile_sha256"]
    )
    return inputs, strict_json(profile)


# Keep the candidate out of the coordinator's import path. The worker runs from
# the private package directory with no site hooks or project imports.
_WORKER = Path(__file__).with_name("pyo3_worker.py").read_text(encoding="utf-8")


@contextmanager
def _worker(target, profile, session, scene):
    child = subprocess.Popen(
        [sys.executable, "-IBS", "-c", _WORKER],
        cwd=target,
        env={
            k: os.environ[k]
            for k in ("HOME", "TMPDIR", "XDG_CACHE_HOME")
            if k in os.environ
        },
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        bufsize=0,
        start_new_session=True,
    )
    with child.stdin, child.stdout:
        try:
            deferred_ms = None
            if scene == pyo3_held.RESOLVE:
                deferred_ms = pyo3_held.RESOLVE_HOLD_MS
            elif scene in pyo3_held.EXPIRY_SCENES:
                deferred_ms = pyo3_held.HOLD_MS
            peer = native.NativePeer(
                child, profile, session, scene=scene, deferred_ms=deferred_ms
            )
            yield peer
            child.stdin.close()
            require(
                not peer.pending and not peer._read(time.monotonic() + 5),
                "extra worker output",
            )
            require(child.wait(timeout=5) == 0, "worker exit failed")
        except BaseException as primary:
            # EOF cancels a pending handshake. Once serving, allow passive close.
            try:
                child.stdin.close()
                if child.poll() is None:
                    try:
                        child.wait(timeout=SECONDS + 10)
                    except subprocess.TimeoutExpired:
                        host_command.stop(child, grace=2)
                        raise TimeoutError("worker cleanup deadline") from None
            except BaseException as cleanup:  # noqa: BLE001 - retain both failures
                raise BaseExceptionGroup(
                    "Apple and PyO3 cleanup failed", [primary, cleanup]
                ) from None
            raise


def _close(receipt, report, profile, reference=None):
    before = receipt["before"]
    generation = native_compare.opening(before, report)
    scene = report.get("scene", READ)
    if scene in pyo3_held.SCENES:
        return pyo3_held.validate(receipt, report, profile, reference)
    cycle = receipt["cycle"]
    if scene == READ:
        _match(
            cycle, native._inspection(cycle, report, generation, [], seconds=SECONDS)
        )
        if reference is not None:
            _read_binding(
                report, profile, reference, cycle["advertising"]["connection"]
            )
    else:
        native_compare.check_gatt(
            report | {"close": cycle}, profile, reference, seconds=SECONDS
        )
    require(
        cycle["generation"] == generation + 2
        and cycle["disconnects"] == before["disconnects"] + 1
        and cycle["records"] == before["records"] + (1 if scene == "gatt" else 0)
        and cycle["snapshot_sha256"] != before["snapshot_sha256"],
        "unexpected idle transition",
    )
    _match(
        receipt,
        {
            "session_id": report["session_id"],
            "before": before,
            "cycle": cycle,
            "after": {k: v for k, v in cycle.items() if k != "advertising"},
        },
    )
    return {
        "scope": report["scope"],
        **({"scene": scene} if scene != READ else {}),
        "generation": generation,
        "closed": cycle["generation"],
        "snapshot_sha256": cycle["snapshot_sha256"],
        "mtu": cycle["advertising"]["connection"]["mtu"],
        "binding_verified": reference is not None,
    }


def _scene(peer, board, build, binary, root, inputs, failure, held_target):
    from tools.rf.apple_watchdog import _wait_marker

    session = peer.session_id
    deadline = time.monotonic() + 15
    peer._send(
        {
            "session_id": session,
            "scene": peer.scene,
            "build": str(build),
            "pin": inputs["candidate_manifest_sha256"],
            "serial": str(board.probe_serial),
            "port": str(board.port),
            "snapshot": inputs["opening_snapshot_sha256"],
        },
        deadline,
    )
    opening = peer._receive(deadline)
    before = opening["before"]
    _match(opening, {"session_id": session, "before": before})
    native_compare.opening(before, inputs)
    require(sha256_file(binary) == inputs["central_sha256"], "changed Central")
    peer._send({"serve": session}, deadline)
    _match(peer._receive(deadline), {"serving": session})
    exited = peer.child.poll() is not None
    end = time.monotonic() + SECONDS
    if held_target is not None:
        failure["stage"] = "held-central"
        # A worker that has already exited may have flushed the rejection with serving.
        pyo3_held.admission(peer, end, failure)
    require(not exited, "worker exited before Central")

    if held_target is not None:
        for name, value in held_target.handoffs.items():
            with (root / name).open("xb") as stream:
                stream.write(value)
        facts = candidate_apple.run_central(
            peer,
            binary,
            root,
            held_target.test,
            lambda peer, root, child, limit: pyo3_held.drive(
                peer, root, child, min(limit, end), held_target, failure
            ),
            extra_env={"BLENG_RF_HELD_TARGET": held_target.apple_target}
            if held_target.name != "read"
            else None,
        )
        resolving = held_target.resolving
        failure["stage"] = "verify-resolution" if resolving else "verify-hold-expiry"
        peer._send({"disposed": session}, end + 10)
        observed = peer._receive(end + 10)
        error_key = "resolution_error" if resolving else "expiry_error"
        if error_key in observed:
            kind = observed[error_key]
            if kind in (
                "Fault",
                "Timeout",
                "Changed",
                "Interrupted",
                "NotIdle",
                "Frame",
                "Io",
                "Rejected",
                "Device",
                "LostLease",
                "Open",
                "Handshake",
                "Cleanup",
            ):
                failure["diagnostic"] = kind
            require(False, "held operation diagnostic failed")
        if resolving:
            require(
                observed.keys() == {"resolution", "consumed"}
                and observed["consumed"] is True,
                "resolution was not consumed",
            )
            facts.update(observed)
        else:
            facts["expiry"] = observed
        failure["stage"] = (
            "post-resolution-inspection" if resolving else "post-expiry-inspection"
        )
        final = pyo3_held.wait_for_idle(peer, end + 10)
        failure["stage"] = "held-evidence"
        require(
            final.keys() == {"session_id", "after", "reacquired"},
            "unexpected held operation inspection",
        )
        return final | facts | {"before": before, "pending": "NotIdle"}, {}

    def drive(peer, root, child, deadline):
        deadline = min(deadline, end)
        if peer.scene != READ:
            return candidate_apple._drive(peer, peer.scene, root, child, deadline)
        for marker in MARKERS:
            _wait_marker(root, marker, session, child, deadline)

    read = peer.scene == READ
    facts = candidate_apple.run_central(
        peer,
        binary,
        root,
        TEST if read else candidate_apple.TESTS[peer.scene][1],
        drive,
        extra_env={"BLENG_RF_READ_ONCE": "1"} if read else None,
    )
    history = {}
    if not read:
        peer.finish_channel(min(end + 10, time.monotonic() + 10))
        history = {
            "facts": facts,
            "terminals": peer.terminals,
            "publications": peer.publications,
        }
    # Keep the lease until both the DK and the Central have finished.
    peer._send({"disposed": session}, end + 10)
    final = peer._receive(end + 10)
    require("before" not in final, "duplicate opening")
    return final | {"before": before}, history


def _handoffs(root, inputs, profile, raw, output=None):
    scene = inputs.get("scene", READ)
    handoffs = native_compare.handoffs(profile)
    markers = MARKERS
    held_target = (
        pyo3_held.target(inputs, profile) if scene in pyo3_held.SCENES else None
    )
    if held_target is not None:
        markers = held_target.markers
        handoffs.update(held_target.handoffs)
    elif scene == "commit-write":
        held_target = pyo3_held.target(
            {"target": "write", "scene": pyo3_held.RESOLVE}, profile
        )
        markers = held_target.markers
        handoffs.update(held_target.handoffs)
    elif scene == "cancellation":
        markers = ("discovered", "armed", "held", "cancelled", "disposed")
    elif scene == "gatt":
        markers = (
            *(
                f"reject-{action}{suffix}"
                for action in ("write", "read", "enable", "disable")
                for suffix in ("", "-armed", "-rejected")
            ),
            "subscription-enabled",
            "value-applied",
            "indication-enabled",
            "indication-applied",
            "disposed",
        )
    handoffs.update(dict.fromkeys(markers, inputs["session_id"].encode()))
    files = {*handoffs, "host.log"}
    if output is None:
        files.update(("attempt.json", "close.json", "passed.json"))
    require({file.name for file in root.iterdir()} == files, "unexpected scene files")
    for name, value in handoffs.items():
        require(read_small(root / name, limit=1024) == value, "foreign handoff")

    # The full debug log can include a CoreBluetooth identifier or private paths.
    def value_line(label, name):
        value = ", ".join(f"{byte:02x}" for byte in handoffs[name])
        return f"{label}=[{value}]".encode()

    lines = [
        line
        for line in raw.splitlines()
        if line in (b"connected", b"discovered the hold target")
        or line.startswith(
            (
                b"held_target=",
                b"held_elapsed_ms=",
                b"held_state=",
                b"committed-write=",
                b"read-only=",
                b"read-back=",
                b"notification=",
                b"disconnected",
                b"disposed",
                b"test ",
            )
        )
    ]
    summary = re.fullmatch(
        rb"test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; \d+ filtered out; finished in ([0-9.]+)s",
        lines[-1] if lines else b"",
    )
    require(summary, "wrong Apple read or test result")
    if held_target is not None:
        expected = held_target.log(lines, summary[1])
        test = held_target.test
    else:
        test = TEST if scene == READ else candidate_apple.TESTS[scene][1]
        if scene == "cancellation":
            expected = [b"connected", b"discovered the hold target"]
        else:
            expected = [value_line("read-only", "expected-read")]
            if scene == "gatt":
                expected.extend(
                    (
                        b"read-back=[5a]",
                        value_line("notification", "expected-notification"),
                    )
                )
            expected.extend((b"disconnected", b"disposed"))
    expected.append(f"test {test} ... ok".encode())
    require(lines[:-1] == expected, "wrong Apple read or test result")
    public = b"\n".join(lines) + b"\n"
    if output is None:
        require(raw == public, "unexpected public log")
    else:
        for name, value in (handoffs | {"host.log": public}).items():
            with (output / name).open("xb") as stream:
                stream.write(value)


def run(args):
    _platform()
    root = args.output.absolute()
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    failure = {}
    try:
        build, wheel, binary = (
            Path(item[0]).absolute() for item in (args.image, args.wheel, args.central)
        )
        pins = {
            "scene": getattr(args, "scene", READ),
            "slot": args.slot,
            "session_id": str(uuid.uuid4()),
            "host_manifest_sha256": args.pin,
            "candidate_manifest_sha256": args.image[1],
            "wheel_sha256": args.wheel[1],
            "central_sha256": args.central[1],
            "opening_snapshot_sha256": args.snapshot,
        }
        requested = getattr(args, "target", None)
        ccc_role = getattr(args, "ccc_role", None)
        if pins["scene"] in pyo3_held.SCENES:
            if pins["scene"] == pyo3_held.RESOLVE:
                require(
                    requested in ("read", "write"),
                    "explicit read or write target required",
                )
            pins["target"] = "read" if requested is None else requested
            if ccc_role is not None:
                pins["ccc_role"] = ccc_role
        else:
            require(
                requested is None and ccc_role is None, "target requires a held scene"
            )
        with (
            tempfile.TemporaryDirectory() as package,
            tempfile.TemporaryDirectory() as work,
        ):
            target, private = Path(package).resolve(), Path(work).resolve()
            inputs, profile = _inputs(args.source, build, wheel, binary, pins, target)
            require(os.access(binary, os.X_OK), "Central is not executable")
            attempt = publish_new_json(root / "attempt.json", inputs)
            held_target = (
                pyo3_held.target(inputs, profile)
                if pins["scene"] in pyo3_held.SCENES
                else None
            )
            board, _, plan = native._device(inputs)
            with _worker(target, plan, inputs["session_id"], pins["scene"]) as peer:
                receipt, history = _scene(
                    peer, board, build, binary, private, inputs, failure, held_target
                )
            result = _close(receipt, inputs | history, profile)
            current, _ = _inputs(args.source, build, wheel, binary, pins)
            _match(current, inputs)
            _handoffs(private, inputs, profile, read_small(private / "host.log"), root)
        _checked(root / "attempt.json", attempt)
        report = (
            inputs
            | history
            | {
                "attempt_sha256": attempt,
                "close_sha256": publish_new_json(root / "close.json", receipt),
                "log_sha256": sha256_file(root / "host.log"),
            }
        )
        return result | {"sha256": publish_new_json(root / "passed.json", report)}
    except BaseException as error:
        publish_new_json(
            root / "failed.json", {"errors": native._errors(error), **failure}
        )
        raise


def verify(args):
    report = strict_json(
        _checked(args.directory / "passed.json", _hex(args.pin, "pass"))
    )
    result, _ = _verify_report(args, report)
    return result


def _verify_report(args, report):
    root = args.directory
    inputs, profile = _inputs(args.source, args.image, args.wheel, args.central, report)

    _match(
        strict_json(_checked(root / "attempt.json", report["attempt_sha256"])), inputs
    )
    fields = ("attempt_sha256", "close_sha256", "log_sha256")
    if inputs["scope"] == GATT_SCOPE:
        fields += ("facts", "terminals", "publications")
    _match(report, inputs | {k: report[k] for k in fields})
    _handoffs(root, inputs, profile, _checked(root / "host.log", report["log_sha256"]))
    receipt = strict_json(_checked(root / "close.json", report["close_sha256"]))
    swd = getattr(args, "swd", None)
    resolving = inputs["scope"] in pyo3_held.RESOLVE_SCOPES
    if resolving:
        require(
            args.binding is not None and swd is not None,
            "resolution requires binding and SWD boundaries",
        )
    bind_operation = resolving or (
        inputs["scope"] in (pyo3_held.SCOPE, pyo3_held.READ_SCOPE)
        and args.binding is not None
    )
    if swd is None and not bind_operation:
        return _close(receipt, report, profile, args.binding), receipt
    require(
        inputs.get("scene") in pyo3_held.SCENES and args.binding is not None,
        "SWD boundaries require a held operation and a separate Python reference",
    )
    result = _close(receipt, report, profile)
    # The legacy read receipt retains only the ticket, without a terminal status.
    operation = (
        receipt["resolution" if resolving else "expiry"]
        if bind_operation
        else receipt["ticket"]
    )
    binding = native_compare.reference_binding(
        report, profile, args.binding, completed=(result["closed"], [operation])
    )
    scopes = []
    if bind_operation:
        native_compare.check_binding(binding, operation)
        scopes.append("operation")
    if swd is not None:
        native_compare.verify_boundaries(
            receipt, binding, swd, args.image, inputs["candidate_manifest_sha256"]
        )
        scopes.append("idle-boundaries")
    return result | {
        "binding_verified": True,
        "binding_scope": "+".join(scopes),
    }, receipt


def _read_binding(report, profile, reference, connection):
    native_compare.check_binding(
        native_compare.reference_binding(report, profile, reference), connection
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    actions = parser.add_subparsers(dest="action", required=True)
    live = actions.add_parser("run", allow_abbrev=False)
    live.add_argument("source", type=Path)
    live.add_argument("--pin", required=True)
    live.add_argument("--slot", choices=("a", "b"), required=True)
    live.add_argument(
        "--scene",
        choices=(READ, *candidate_apple.TESTS, *pyo3_held.SCENES),
        default=READ,
    )
    live.add_argument(
        "--target",
        choices=pyo3_held.TARGETS,
        help="held operation (default: read), required for resolve-timeout",
    )
    live.add_argument(
        "--ccc-role",
        choices=tuple(pyo3_held.CCC_VALUES),
        help="enable or disable only (default: updates)",
    )
    for key in ("image", "wheel", "central"):
        live.add_argument(
            "--" + key, nargs=2, metavar=("PATH", "SHA256"), required=True
        )
    live.add_argument("--snapshot", required=True)
    live.add_argument("--output", type=Path, required=True)
    offline = actions.add_parser("verify", allow_abbrev=False)
    matrix = actions.add_parser("verify-matrix", allow_abbrev=False)
    for check in (offline, matrix):
        check.add_argument("directory", type=Path)
        check.add_argument("--pin", required=True)
        for key in ("source", "image", "wheel"):
            check.add_argument("--" + key, type=Path, required=True)
        check.add_argument(
            "--binding",
            nargs=2,
            required=check is matrix,
            metavar=("PYTHON_DIR", "PIN"),
            help="bind the original operation to a Python reference (held-read v1 requires --swd)",
        )
    for key in ("index", "read-central", "gatt-central"):
        matrix.add_argument("--" + key, type=Path, required=True)
    offline.add_argument("--central", type=Path, required=True)
    offline.add_argument(
        "--swd",
        nargs=5,
        metavar=("BEFORE", "BEFORE_PIN", "AFTER", "AFTER_PIN", "WORKER_PIN"),
        help="verify held operation idle boundaries with --binding (both required for resolve-timeout)",
    )
    args = parser.parse_args()
    try:
        if args.action == "verify":
            result = verify(args)
        elif args.action == "verify-matrix":
            result = pyo3_held.verify_matrix(args, _verify_report)
        else:
            with rf_runtime():
                result = run(args)
    except BaseException as error:  # noqa: BLE001 - keep private process and USB details local
        raise SystemExit(
            f"Apple PyO3 {args.action} failed ({native._errors(error)})"
        ) from None
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
