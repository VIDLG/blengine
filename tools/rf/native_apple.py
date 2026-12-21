"""Run one macOS Apple GATT scene with an independently pinned native nrfix peer."""

from __future__ import annotations

import argparse
import hashlib
import os
import select
import subprocess
import sys
import tempfile
import time
import uuid
from builtins import BaseExceptionGroup
from contextlib import contextmanager
from pathlib import Path

from tools.fixture_runtime import rf_runtime, runtime_identity
from tools.io import host_command
from tools.io.capture import publish_new_json
from tools.io.digest import sha256_file
from tools.io.evidence_io import canonical, check_deadline, read_small, require
from tools.rf import candidate_apple, candidate_replay
from tools.rf.candidate_compare import _check_facts, _checked
from tools.rf.candidate_replay import _document, _hex, _match

_SCOPE = "nrfix-native-apple-gatt-v2"
_LINE = 2048
_SECONDS = 60


def _uint(value, minimum=0, maximum=2**64 - 1):
    require(
        type(value) is int and minimum <= value <= maximum, "invalid native counter"
    )
    return value


def _inspection(row, inputs, generation, publications, *, seconds=_SECONDS):
    # Advertising may carry additional diagnostics. Retain only verified public fields.
    advertising = row["advertising"]
    connection = advertising["connection"]
    link = {
        "binding_sha256": _hex(connection["binding_sha256"], "connection binding"),
        "generation": generation,
        "database_epoch": generation + len(publications),
        "mtu": _uint(connection["mtu"], 23, 517),
    }
    _match({key: connection[key] for key in link}, link)
    resumed = {
        "opening_generation": generation,
        "requested_ms": seconds * 1000,
        "observed_ms": _uint(advertising["observed_ms"], 1, seconds * 1000 - 1),
        "restarts": 1,
    }
    if "opening_snapshot_sha256" in inputs:
        resumed["opening_snapshot_sha256"] = inputs["opening_snapshot_sha256"]
    _match({key: advertising[key] for key in resumed}, resumed)
    notifications = [p for p in publications if p.get("delivery") == "notify"]
    require(
        all(
            isinstance(p.get("transmission"), dict)
            and "observation" in p["transmission"]
            for p in notifications
        ),
        "missing native notification evidence",
    )
    closed = {
        "manifest_sha256": inputs["candidate_manifest_sha256"],
        "image_sha256": inputs["image_sha256"],
        "profile_sha256": inputs["profile_sha256"],
        "generation": generation + 2,
        "records": _uint(row["records"], len(notifications), 0xFFFFFFFF),
        "disconnects": _uint(row["disconnects"], 1, 0xFFFFFFFF),
        "evictions": max(0, row["records"] - 8),
        "idle": True,
        "observation_enabled": False,
        "snapshot_sha256": _hex(row["snapshot_sha256"], "snapshot"),
    }
    if "profile_bin_sha256" in inputs:
        closed["profile_bin_sha256"] = inputs["profile_bin_sha256"]
    _match({key: row[key] for key in closed}, closed)
    require(
        not notifications
        or closed["records"] == notifications[-1]["transmission"]["observation"],
        "unexpected final notification history",
    )
    return closed | {"advertising": resumed | {"connection": link}}


def expect_connected(row):
    """Validate a native GATT Connected event (with optional 64-hex binding_sha256)."""
    if row == {"event": "connected"}:
        return row
    if (
        isinstance(row, dict)
        and row.keys() == {"event", "binding_sha256"}
        and row["event"] == "connected"
    ):
        _hex(row["binding_sha256"], "connected binding")
        return row
    require(False, "unexpected native connected event")


def _terminal(receipt, ticket, generation, database, reject):
    _match(
        receipt,
        {
            "generation": generation,
            "database_epoch": database,
            "outcome": "rejected" if reject else "read-completed",
            "att_code": 14 if reject else 0,
            "status_sha256": _hex(receipt["status_sha256"], "native status"),
            "ticket_sha256": _hex(receipt["ticket_sha256"], "native ticket"),
        }
        | ticket,
    )


def _delivery(role, store_only):
    return (
        "store-only"
        if store_only
        else {"updates": "notify", "indications": "indicate"}[role]
    )


def _publication(receipt, generation, sequence, role, value, *, store_only=False):
    before = generation + sequence - 1
    delivery = _delivery(role, store_only)
    expected = {
        "sequence": sequence,
        "generation": generation,
        "database_before": before,
        "database_after": before + 1,
        "role": role,
        "delivery": delivery,
        "value": value,
        "status_sha256": _hex(receipt["status_sha256"], "native status"),
    }
    if delivery == "notify":
        tx = receipt["transmission"]
        pdu_ms = _uint(tx["pdu_ms"])
        expected["transmission"] = {
            "observation": _uint(tx["observation"], 1, 0xFFFFFFFF),
            "pdu_sequence": _uint(tx["pdu_sequence"], 1, tx["observation"]),
            "pdu_ms": pdu_ms,
            "completed_ms": _uint(tx["completed_ms"], pdu_ms),
        }
    _match(receipt, expected)


def _distinct(receipts):
    pins = [
        r[key]
        for r in receipts
        for key in ("status_sha256", "ticket_sha256", "witness_sha256")
        if key in r
    ]
    require(len(pins) == len(set(pins)), "reused native receipt")


def operation_name(operation):
    from nrfix.btp.fault import Operation

    return {
        Operation.RESPONSE_WRITE: "write",
        Operation.READ: "read",
        Operation.CCC_WRITE: "ccc",
    }[operation]


class NativePeer:
    """The Central owns the handoffs. Only the native child owns the DK."""

    def __init__(
        self,
        child,
        profile,
        session_id,
        scene="gatt",
        *,
        deferred_ms=None,
        read_role="read-only",
    ):
        self.child = child
        self.profile = profile
        self.session_id = session_id
        self.scene = scene
        self.read_role = read_role
        self.deferred_ms = 15000 if scene == "cancellation" else deferred_ms
        self.pending = b""
        self.terminals = []
        self.publications = []
        self.generation = None
        os.set_blocking(child.stdin.fileno(), False)
        os.set_blocking(child.stdout.fileno(), False)

    def _read(self, deadline):
        fd = self.child.stdout.fileno()
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([fd], [], [], remaining)[0]:
            raise TimeoutError("native response deadline")
        return os.read(fd, _LINE)

    def _receive(self, deadline, *, peek=False):
        # HELD and terminal (or finished and inspection) can share one pipe read.
        while b"\n" not in self.pending:
            require(len(self.pending) < _LINE, "oversized native line")
            block = self._read(deadline)
            require(bool(block), "unexpected native EOF")
            self.pending += block
        line, _, rest = self.pending.partition(b"\n")
        if not peek:
            self.pending = rest
        require(len(line) < _LINE, "oversized native line")
        row = _document(line, "native response")
        check_deadline(deadline)
        return row

    def _send(self, command, deadline):
        data = canonical(command) + b"\n"
        require(not self.pending and len(data) <= _LINE, "unexpected native framing")
        check_deadline(deadline)
        # A short or uncertain write fails the run. Never reissue a mutation.
        require(os.write(self.child.stdin.fileno(), data) == len(data), "short write")

    def _receipt(self, event, deadline):
        row = self._receive(deadline)
        require(
            row.keys() == {"event", "receipt"}
            and row["event"] == event
            and isinstance(row["receipt"], dict),
            "unexpected native receipt",
        )
        receipt = row["receipt"]
        _distinct([*self.terminals, *self.publications, receipt])
        return receipt

    def arm(self, operation, role, before, requested, deadline):
        return self.arm_operation(
            operation_name(operation), role, before, requested, deadline
        )

    def arm_operation(self, kind, role, before, requested, deadline):
        sequence = len(self.terminals) + 1
        if sequence == 1 and not self.publications:
            # A subscription may already have consumed Connected to publish a value.
            expect_connected(self._receive(deadline))
        command = {
            "op": "fault",
            "operation": kind,
            "role": role,
            "decision": "reject",
            "before": before.hex(),
            "requested": requested.hex(),
            "arm_ms": 5000,
            "hold_ms": 5000,
        }
        if self.deferred_ms is not None:
            require(sequence == 1, "only one deferred operation is allowed")
            if self.scene == "cancellation":
                require(
                    kind == "read" and role == self.read_role, "unexpected held read"
                )
            command.update(defer=True, hold_ms=self.deferred_ms)
            if self.scene != "gatt":
                command["decision"] = "commit"
        self._send(command, deadline)
        _match(self._receive(deadline), {"event": "armed", "sequence": sequence})
        return {
            "sequence": sequence,
            "operation": kind,
            "role": role,
            "after": before.hex(),
        }

    def held(self, ticket, deadline):
        row = self._receive(deadline)
        expected = {"event": "held", "sequence": ticket["sequence"]}
        if self.deferred_ms is not None:
            expected["ticket_sha256"] = _hex(row["ticket_sha256"], "held ticket")
        _match(row, expected)
        if self.deferred_ms is not None:
            ticket["ticket_sha256"] = row["ticket_sha256"]

    def finish(self, ticket, reject, deadline):
        require(
            self.scene in ("gatt", "cancellation") and reject == (self.scene == "gatt"),
            "decision differs from the selected scene",
        )
        if self.deferred_ms is not None:
            self._send(
                {
                    "op": "release",
                    "ticket_sha256": _hex(ticket["ticket_sha256"], "held ticket"),
                },
                deadline,
            )
        receipt = self._receipt("terminal", deadline)
        if self.generation is None:
            self.generation = _uint(receipt["generation"], 1, 0xFFFFFFFF - 2)
        _terminal(
            receipt,
            ticket,
            self.generation,
            self.generation + len(self.publications),
            reject,
        )
        self.terminals.append(receipt)
        return receipt["status_sha256" if reject else "ticket_sha256"]

    def publish(self, role, deadline):
        return self.publish_value(role, deadline, self.profile.notification_value)[
            "value"
        ]

    def publish_value(self, role, deadline, value, *, submitted=None, store_only=False):
        deadline = min(deadline, time.monotonic() + 7)
        sequence = len(self.publications) + 1
        command = {
            "op": "publish",
            "role": role,
            "expect": _delivery(role, store_only),
            "value": value.hex(),
        }
        if submitted is not None:
            command["report_submitted"] = True
        self._send(command, deadline)
        if submitted is not None:
            _match(
                self._receive(deadline), {"event": "submitted", "sequence": sequence}
            )
            submitted()
        receipt = self._receipt("publication", deadline)
        if self.generation is None:
            self.generation = _uint(receipt["generation"], 1, 0xFFFFFFFF - 2)
        _publication(
            receipt, self.generation, sequence, role, value.hex(), store_only=store_only
        )
        self.publications.append(receipt)
        return receipt

    def close(self, inputs):
        expected = (4, 2) if self.scene == "gatt" else (1, 0)
        require(
            (len(self.terminals), len(self.publications)) == expected, "incomplete GATT"
        )
        return self.finish_session(inputs)

    def finish_channel(self, deadline):
        self._send({"op": "finish"}, deadline)
        _match(self._receive(deadline), {"event": "finished"})

    def finish_session(self, inputs):
        deadline = time.monotonic() + 10
        self.finish_channel(deadline)
        row = self._receive(deadline)
        generation = self.generation
        if generation is None:
            # App-only GATT traffic has no native operation receipt. The opening
            # snapshot and independent readbacks bind this generation on replay.
            require(
                not self.terminals
                and not self.publications
                and "opening_snapshot_sha256" in inputs,
                "missing native operation generation",
            )
            generation = _uint(
                row["advertising"]["opening_generation"], 1, 0xFFFFFFFF - 2
            )
        close = _inspection(row, inputs, generation, self.publications)
        self.require_exit(deadline)
        return close

    def require_exit(self, deadline):
        self.child.stdin.close()
        require(not self.pending and not self._read(deadline), "extra native output")
        try:
            code = self.child.wait(timeout=deadline - time.monotonic())
        except subprocess.TimeoutExpired:
            raise TimeoutError("native exit deadline") from None
        check_deadline(deadline)
        require(code == 0, "native exit failed")


@contextmanager
def _native(binary, board, manifest, pin, *, snapshot=None, end_link=False):
    if end_link:
        _hex(snapshot, "opening snapshot")
    child = subprocess.Popen(
        [
            str(binary),
            "end-link" if end_link else "gatt",
            "--port",
            board.port,
            "--probe-serial",
            str(board.probe_serial),
            "--manifest",
            str(manifest),
            "--pin",
            pin,
            "--seconds",
            str(_SECONDS),
            *(
                [
                    "--profile",
                    str(manifest.with_name("profile.bin")),
                    "--expect-snapshot",
                    snapshot,
                ]
                if snapshot is not None
                else []
            ),
        ],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        bufsize=0,
        start_new_session=True,
    )
    with child.stdin, child.stdout:
        try:
            yield child
        except BaseException as primary:
            try:
                if child.poll() is None:
                    child.stdin.close()
                    try:
                        require(child.wait(timeout=10) == 0, "native cleanup failed")
                    except subprocess.TimeoutExpired:
                        host_command.stop(child, grace=2)
                        raise TimeoutError("native cleanup deadline") from None
            except BaseException as cleanup:  # noqa: BLE001 - preserve both failures
                raise BaseExceptionGroup(
                    "GATT and native cleanup failed", [primary, cleanup]
                ) from None
            raise


def _copy(pair, target, limit):
    source, pin = pair
    _hex(pin, "input digest")
    data = read_small(Path(source), limit=limit)
    require(bool(data), "empty native input")
    with target.open("xb") as stream:
        stream.write(data)
    require(sha256_file(target) == pin, "native input digest mismatch")
    return pin


def _host(args, copied):
    # Reuse schema-8 admission as data only. Never import the archived host.
    host, sdk, version = candidate_replay._stage(
        args.source, copied, _hex(args.pin, "host")
    )
    require(host.get("schema_version") == 8, "schema 8 host required")
    require(
        host["artifact_sha256"] == args.candidate_manifest[1],
        "host and DK manifest mismatch",
    )
    _, _, profile_sha = candidate_replay._profile_values(
        copied, args.slot, sdk, version
    )
    runtime = runtime_identity()
    require(
        runtime["sha256"] == host["files"][f"{sdk}-{version}-py3-none-any.whl"],
        "SDK drift",
    )
    return {
        "image_sha256": host["image_sha256"],
        "profile_sha256": profile_sha,
        "sdk": runtime,
    }


def _check_projection(candidate, frozen_pin, report=None):
    # The original CLI receipt only records the JSON profile digest. The
    # build and frozen host still have to agree on the entire projection.
    require(candidate.get("profile_bin_sha256") == frozen_pin, "foreign projection")
    if report is not None and "profile_bin_sha256" in report:
        _match(report["profile_bin_sha256"], frozen_pin)


def _stage_inputs(args, copied):
    host = _host(args, copied)
    native = copied / "nrfix"
    manifest = copied / "candidate.json"
    native_pin = _copy(args.native, native, 128 * 1024 * 1024)
    manifest_pin = _copy(args.candidate_manifest, manifest, 1024 * 1024)
    candidate = _document(_checked(manifest, manifest_pin), "DK manifest")
    _check_projection(candidate, sha256_file(copied / "profile.bin"))
    require(
        candidate["image_sha256"] == host["image_sha256"]
        and candidate["profile_sha256"] == host["profile_sha256"],
        "build and host identities differ",
    )
    native.chmod(0o500)
    return (
        native,
        manifest,
        host
        | {
            "slot": args.slot,
            "host_manifest_sha256": args.pin,
            "candidate_manifest_sha256": manifest_pin,
            "native_sha256": native_pin,
        },
    )


def _device(inputs):
    from nrfix.profile import ProfileSnapshot

    from tests.peripherals.nrf52840 import multi_fixture

    name = f"dk_{inputs['slot']}"
    (board,) = multi_fixture.load_devices(names=(name,))
    require(board.name == name, "wrong configured DK")
    raw = _checked(board.profile, inputs["profile_sha256"])
    profile = ProfileSnapshot(raw).plan
    multi_fixture.validate_device_mappings((board,))
    return board, raw, profile


def _errors(error):
    if isinstance(error, BaseExceptionGroup):
        return [_errors(item) for item in error.exceptions]
    # OS, mapping and subprocess exceptions can contain private arguments.
    return type(error).__name__


def run(args):
    from tools.rf.apple_watchdog import _test_binary

    root = args.output.absolute()
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    stage = "inputs"
    try:
        with tempfile.TemporaryDirectory() as tmp:
            copied = Path(tmp).resolve()
            native, manifest, host = _stage_inputs(args, copied)
            manifest_pin = host["candidate_manifest_sha256"]
            native_pin = host["native_sha256"]
            target, test = candidate_apple.TESTS[args.scene]
            binary = _test_binary(target)
            inputs = host | {
                "scope": _SCOPE,
                "scene": args.scene,
                "protocol": "native",
                "session_id": str(uuid.uuid4()),
                "central_sha256": sha256_file(binary),
            }
            attempt = publish_new_json(root / "attempt.json", inputs)
            stage = "device"
            board, raw, profile = _device(inputs)
            stage = args.scene
            with _native(native, board, manifest, manifest_pin) as child:
                peer = NativePeer(child, profile, inputs["session_id"], args.scene)
                deadline = time.monotonic() + _SECONDS
                facts = candidate_apple.run_central(
                    peer,
                    binary,
                    root,
                    test,
                    lambda peer, root, child, end: candidate_apple._drive(
                        peer, args.scene, root, child, min(end, deadline)
                    ),
                )
                stage = "close"
                close = peer.close(inputs)
            stage = "evidence"
            _check_facts(inputs | {"facts": facts}, _document(raw, "profile"))
            require(
                sha256_file(binary) == inputs["central_sha256"]
                and sha256_file(native) == native_pin
                and sha256_file(manifest) == manifest_pin,
                "executable or manifest changed",
            )
            _checked(root / "attempt.json", attempt)
            log = read_small(root / "host.log")
            require(
                log.splitlines().count(f"test {test} ... ok".encode()) == 1
                and b"test result: ok. 1 passed" in log,
                "wrong Apple test",
            )
            report = inputs | {
                "attempt_sha256": attempt,
                "log_sha256": hashlib.sha256(log).hexdigest(),
                "facts": facts,
                "terminals": peer.terminals,
                "publications": peer.publications,
                "close": close,
                "close_sha256": publish_new_json(root / "close.json", close),
            }
        return publish_new_json(root / "passed.json", report)
    except BaseException as error:
        publish_new_json(
            root / "failed.json", {"stage": stage, "errors": _errors(error)}
        )
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("source", type=Path)
    parser.add_argument("--pin", required=True)
    parser.add_argument("--slot", choices=("a", "b"), required=True)
    parser.add_argument("--scene", choices=tuple(candidate_apple.TESTS), default="gatt")
    parser.add_argument("--native", nargs=2, metavar=("FILE", "SHA256"), required=True)
    parser.add_argument(
        "--candidate-manifest", nargs=2, metavar=("FILE", "SHA256"), required=True
    )
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("macOS required")
    try:
        with rf_runtime():
            pin = run(args)
    except BaseException as error:  # noqa: BLE001 - never print private subprocess or USB diagnostics
        raise SystemExit(f"Native Apple GATT failed ({_errors(error)})") from None
    print(f"PASS native Apple GATT passed.json SHA256 {pin}")


if __name__ == "__main__":
    main()
