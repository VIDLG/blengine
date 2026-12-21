"""Exercise the isolated worker with a synthetic SDK and a mocked Central only."""

from __future__ import annotations

import hashlib
import json
import struct
import sys
import tempfile
import time
import unittest
import uuid
import zipfile
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from nrfix.profile import ProfileSnapshot

from tools.fixture_runtime import pinned_wheel
from tools.io.digest import sha256_file
from tools.io.evidence_io import EvidenceError, canonical
from tools.rf import apple_watchdog, candidate_replay
from tools.rf import pyo3_apple as scene
from tools.tests.support.apple_gatt import gatt_plan

_FAKE = rb"""
import json, queue, sys, threading
from pathlib import Path
assert sys.flags.isolated and sys.flags.dont_write_bytecode and sys.flags.no_site
assert not any('site-packages' in path for path in sys.path)
assert Path.cwd().stat().st_mode & 0o777 == 0o700
assert {p.name for p in Path(__file__).parent.iterdir()} == {
    '__init__.py', 'receipts.py', 'py.typed', '_native.pyi', '_native.abi3.so'}
assert sys.argv == ['-c']
class VerifiedImage:
    @staticmethod
    def load(directory, pin):
        global plan, trace
        plan = json.loads((Path(directory) / 'plan').read_bytes())
        assert plan['before']['manifest_sha256'] == pin
        trace = Path(directory) / 'trace'
        return pin
class GattChannel:
    def __init__(self):
        self.events = queue.Queue()
        self.commands = queue.Queue()
        self.finished = False
    def receive(self, *, timeout_ms):
        assert 0 < timeout_ms <= 35000
        line = self.events.get(timeout=2)
        self.finished = json.loads(line)['event'] == 'finished'
        return line
    def send(self, line):
        assert type(line) is bytes and line.endswith(b'\n') and line.count(b'\n') == 1
        self.commands.put(json.loads(line))
    def close(self):
        trace.with_name('closed' if self.finished else 'cancelled').touch()
        self.commands.put(None)
class DeviceLease:
    @staticmethod
    def acquire(serial):
        assert serial == 'private-serial'
        trace.with_name('acquired').touch()
        return DeviceLease()
    def __enter__(self):
        trace.write_text('leased')
        return self
    def inspect(self, port, image):
        assert image == plan['before']['manifest_sha256'] and port == 'private-port'
        start = trace.read_text() == 'leased'
        trace.write_text('inspected' if start else 'closed')
        return plan['before' if start else 'after']
    def serve_once(self, port, image, *, seconds):
        assert trace.read_text() == 'inspected' and seconds == 30
        assert port == 'private-port' and image == plan['before']['manifest_sha256']
        trace.write_text('served')
        return plan['cycle']
    def gatt(self, port, image, ch, *, seconds, expect_snapshot):
        assert trace.read_text() == 'inspected' and seconds == 30
        assert image == plan['before']['manifest_sha256'] and port == 'private-port'
        assert expect_snapshot == plan['before']['snapshot_sha256']
        assert threading.current_thread() is threading.main_thread()
        trace.write_text('serving')
        ch.events.put(b'{"event":"connected"}\n')
        for command, marker, responses in plan['steps']:
            assert ch.commands.get(timeout=2) == command
            for event in responses:
                ch.events.put(json.dumps(event).encode() + b'\n')
        assert ch.commands.get(timeout=2) is None
        assert trace.with_name('closed').is_file()
        trace.write_text('finished')
        return plan['cycle']
    def __exit__(self, *args):
        trace.write_text(trace.read_text() + '-released')
"""


_HELD = rb"""
class HoldExpiryProof:
    __required_keys__ = {'before', 'requested', 'after'}
class NrfixError(Exception):
    pass
class BusyError(NrfixError):
    kind = 'InUse'
class CancelledError(NrfixError):
    kind = 'Cancelled'
class TimeoutError(NrfixError):
    kind = 'Timeout'
class CancellationToken(threading.Event):
    cancel = threading.Event.set
class DeviceLease(DeviceLease):
    def __enter__(self):
        if trace.exists() and trace.read_text() == 'closed-released':
            trace.write_text('fresh')
            return self
        return super().__enter__()
    def close(self):
        assert trace.read_text() == 'held'
        raise BusyError
    def verify(self):
        assert trace.read_text() in ('stopped', 'pending')
    def verify_hold_expiry(self, port, image, *, ticket_sha256, timeout_ms=5000):
        assert trace.read_text() == 'stopped' and trace.with_name('disposed').is_file()
        assert image == plan['before']['manifest_sha256'] and port == 'private-port'
        assert ticket_sha256 == 'c' * 64 and timeout_ms == 5000
        trace.write_text('expiry')
        if 'expiry_error' in plan:
            error = NrfixError()
            error.kind = plan['expiry_error']
            raise error
        return plan['expiry']
    def inspect(self, port, image):
        if trace.read_text() == 'fresh':
            trace.write_text('reacquired')
            return plan['after']
        if trace.read_text() == 'expiry':
            trace.write_text('pending')
            error = NrfixError()
            error.kind = plan.get('pending', 'NotIdle')
            raise error
        return super().inspect(port, image)
    def gatt(self, port, image, ch, *, seconds, expect_snapshot, cancel):
        assert trace.read_text() == 'inspected'
        assert expect_snapshot == plan['before']['snapshot_sha256']
        ch.events.put(b'{"event":"connected"}\n')
        assert ch.commands.get(timeout=2) == dict(op='fault', decision='commit', defer=True,
            arm_ms=5000, hold_ms=2000, **plan['expected_command'])
        ch.events.put(b'{"event":"armed","sequence":1}\n')
        trace.write_text('held')
        ch.events.put(json.dumps(dict(event='held', sequence=1, ticket_sha256='c' * 64)).encode() + b'\n')
        cancelled = cancel.wait(timeout=1.95)
        assert ch.commands.empty()
        trace.write_text('stopped')
        if plan.get('success'):
            return plan['cycle']
        raise CancelledError if cancelled else TimeoutError
"""

_RESOLUTION = rb"""
class ResolutionProof:
    __required_keys__ = {'before', 'requested', 'after', 'decision'}
class FaultError(NrfixError):
    kind = 'Fault'
class UnconfirmedError(NrfixError):
    kind = 'Unconfirmed'
    operation = 'RESOLVE'
class DeviceLease(DeviceLease):
    def gatt(self, port, image, ch, *, seconds, expect_snapshot, cancel):
        import time
        assert trace.read_text() == 'inspected' and expect_snapshot == plan['before']['snapshot_sha256']
        ch.events.put(b'{"event":"connected"}\n')
        assert ch.commands.get(timeout=2) == dict(op='fault', decision='commit', defer=True,
            arm_ms=5000, hold_ms=5000, **plan['expected_command'])
        ch.events.put(b'{"event":"armed","sequence":1}\n')
        trace.write_text('held')
        ch.events.put(json.dumps(dict(event='held', sequence=1, ticket_sha256='c' * 64)).encode() + b'\n')
        assert ch.commands.get(timeout=2) == {'op':'release', 'ticket_sha256':'c'*64}
        trace.with_name('released-ticket').touch()
        exc = UnconfirmedError()
        exc.cause = TimeoutError()
        if plan.get('bad_cause'):
            raise exc from TimeoutError()
        time.sleep(1.95)
        assert ch.commands.empty() and not cancel.is_set()
        trace.write_text('stopped')
        raise exc from exc.cause
    def verify_resolution(self, port, image, *, ticket_sha256, timeout_ms=5000):
        assert port == 'private-port' and image == plan['before']['manifest_sha256'] and ticket_sha256 == 'c'*64
        assert trace.with_name('disposed').is_file()
        if trace.read_text() == 'verified':
            trace.write_text('expiry')
            raise FaultError
        assert trace.read_text() == 'stopped'
        trace.write_text('verified')
        return plan['resolution']
    def verify_hold_expiry(self, *a, **kw):
        raise AssertionError('unexpected expiry path')
"""

_ADMISSION = rb"""
import time
class RejectedError(NrfixError):
    kind = 'Rejected'
class UnconfirmedError(NrfixError):
    kind = 'Unconfirmed'
class GattChannel(GattChannel):
    def __init__(self):
        super().__init__()
        self.waiting = threading.Event()
        self.closed = threading.Event()
    def receive(self, *, timeout_ms):
        if self.waiting.is_set():
            return super().receive(timeout_ms=timeout_ms)
        assert 30000 <= timeout_ms <= 35000
        self.waiting.set()
        mode = plan['admission']['channel']
        if mode == 'connect':
            return super().receive(timeout_ms=timeout_ms)
        if mode == 'silent':
            assert self.closed.wait(3)
        if mode == 'empty':
            raise queue.Empty
        raise CancelledError('private channel detail')
    def close(self):
        self.closed.set()
        super().close()
class DeviceLease(DeviceLease):
    def gatt(self, port, image, ch, **kwargs):
        with trace.with_name('calls').open('a') as calls:
            calls.write('gatt\n')
        assert ch.waiting.wait(2)
        case = plan['admission']
        if case['channel'] == 'connect':
            time.sleep(0.25)
            return super().gatt(port, image, ch, **kwargs)
        if case.get('scan'):
            for _ in range(200):
                if trace.with_name('scanning').exists():
                    break
                time.sleep(0.01)
            else:
                raise AssertionError('Central never started')
            time.sleep(0.15)
        error = globals()[case['error']]('private-serial /private/path private-port')
        if 'kind' in case:
            error.kind = case['kind']
        if 'status' in case:
            error.status = case['status']
        raise error
"""

_LEGACY_HELD = _FAKE + _HELD + b"\ndel DeviceLease.verify_hold_expiry\n"


def _write(path, data):
    path.write_bytes(canonical(data))
    return sha256_file(path)


class PyO3AppleTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        host, build = self.root / "host", self.root / "build"
        host.mkdir()
        build.mkdir()
        source = candidate_replay._PROFILES / "multifunction-rf-v2-a.json"
        profile = source.read_bytes()
        self.profile = json.loads(profile)
        self.plan = ProfileSnapshot(profile).plan
        profile_pin = sha256_file(source)
        manifest = {"image_sha256": "1" * 64, "profile_sha256": profile_pin}
        for name, key in (
            ("profile.bin", "profile_bin"),
            ("image.bin", "bin"),
            ("image.elf", "elf"),
        ):
            (build / name).write_bytes(
                bytes.fromhex(profile_pin) if key == "profile_bin" else name.encode()
            )
            manifest[f"{key}_sha256"] = sha256_file(build / name)
        dk = _write(build / "manifest.json", manifest)
        sdk, _, _ = pinned_wheel()
        files = {}
        for name in candidate_replay._PAYLOAD | {
            "dk_access.py",
            "candidate_wire.py",
            sdk.name,
        }:
            data = b"raise AssertionError('frozen code executed')"
            if name == sdk.name:
                data = sdk.read_bytes()
            elif name == "profile.bin":
                data = (build / name).read_bytes()
            (host / name).write_bytes(data)
            files[name] = sha256_file(host / name)
        pin = _write(
            host / "manifest.json",
            {
                "schema_version": 8,
                "files": files,
                "artifact_sha256": dk,
                "image_sha256": manifest["image_sha256"],
            },
        )
        self.version, self.dist = scene._distribution()
        self.wheel = self.root / f"nrfix-{self.version}-{scene.TAG}.whl"
        binary = self.root / "central"
        binary.write_bytes(b"synthetic Central")
        binary.chmod(0o700)
        self.args = SimpleNamespace(
            source=host,
            slot="a",
            pin=pin,
            image=(build, dk),
            wheel=(self.wheel, self.package()),
            central=(binary, sha256_file(binary)),
            snapshot="2" * 64,
            output=self.root / "output",
        )
        before = {
            "manifest_sha256": dk,
            "image_sha256": manifest["image_sha256"],
            "profile_sha256": profile_pin,
            "profile_bin_sha256": manifest["profile_bin_sha256"],
            "idle": True,
            "observation_enabled": False,
            "records": 10,
            "evictions": 2,
            "generation": 7,
            "disconnects": 2,
            "snapshot_sha256": self.args.snapshot,
        }
        after = before | {
            "generation": 9,
            "disconnects": 3,
            "snapshot_sha256": "3" * 64,
        }
        connection = {
            "mtu": 185,
            "generation": 7,
            "database_epoch": 7,
            "binding_sha256": hashlib.sha256(
                b"nrfix:gatt:v1\0jlink:123\0"
                + bytes([9]) * 16
                + (7).to_bytes(4, "little")
            ).hexdigest(),
        }
        cycle = after | {
            "advertising": {
                "opening_generation": 7,
                "opening_snapshot_sha256": self.args.snapshot,
                "requested_ms": 30000,
                "observed_ms": 2000,
                "restarts": 1,
                "connection": connection,
            }
        }
        self.receipt = {"before": before, "cycle": cycle, "after": after}
        _write(build / "plan", self.receipt)
        self.trace = build / "trace"
        self.enterContext(patch.object(scene, "_platform"))
        board = SimpleNamespace(port="private-port", probe_serial="private-serial")
        self.device = self.enterContext(
            patch.object(
                scene.native, "_device", return_value=(board, profile, self.plan)
            )
        )
        self.central = self.enterContext(
            patch.object(scene.host_command, "start", side_effect=self.start_central)
        )
        self.signal = apple_watchdog._signal
        self.enterContext(
            patch.object(apple_watchdog, "_signal", side_effect=self.signal_central)
        )

    def signal_central(self, root, name, session):
        self.signal(root, name, session)
        if name == "held" and self.args.scene in scene.pyo3_held.SCENES:
            self.assertEqual((root / "armed").read_text(), session)
            if self.args.scene == scene.pyo3_held.RESOLVE:
                marker = "cancelled" if self.args.target == "read" else "release-ready"
                (root / marker).write_text(session)
                return
            check = "read-verified" if self.args.target == "read" else "state-verified"
            for marker in ("expired", check, "disposed"):
                (root / marker).write_text(session)

    def package(self, changes=None):
        files = {
            "nrfix/__init__.py": _FAKE,
            "nrfix/_native.abi3.so": struct.pack(
                "<8I", 0xFEEDFACF, 0x0100000C, 0, 6, 0, 0, 0, 0
            ),
            "nrfix/_native.pyi": b"",
            "nrfix/receipts.py": b"",
            "nrfix/py.typed": b"",
            f"{self.dist}/METADATA": f"Name: nrfix\nVersion: {self.version}\nRequires-Python: >=3.12\n".encode(),
            f"{self.dist}/WHEEL": f"Tag: {scene.TAG}\nRoot-Is-Purelib: false\n".encode(),
            f"{self.dist}/licenses/LICENSE": b"license",
            f"{self.dist}/RECORD": b"",
        }
        with zipfile.ZipFile(self.wheel, "w") as wheel:
            for name, data in (files | (changes or {})).items():
                if data is not None:
                    wheel.writestr(name, data)
        return sha256_file(self.wheel)

    def start_central(self, argv, *, env):
        selected = getattr(self.args, "scene", scene.READ)
        target = getattr(self.args, "target", "read")
        if getattr(self.args, "ccc_role", None) == "indications":
            target += "-indication"
        if selected == scene.pyo3_held.RESOLVE and target == "write":
            target = "commit-write"
        self.assertEqual(
            env.get("BLENG_RF_HELD_TARGET"), None if target == "read" else target
        )
        if selected == scene.pyo3_held.RESOLVE:
            test = (
                scene.candidate_apple.TESTS["cancellation"][1]
                if target == "read"
                else scene.TEST
            )
        elif selected in scene.pyo3_held.SCENES:
            test = scene.pyo3_held.TEST if target == "read" else scene.TEST
        else:
            test = (
                scene.TEST
                if selected == scene.READ
                else scene.candidate_apple.TESTS[selected][1]
            )
        self.assertEqual(
            argv,
            [
                str(self.args.central[0]),
                "--ignored",
                "--exact",
                test,
                "--nocapture",
            ],
        )
        self.assertEqual(
            env.get("BLENG_RF_READ_ONCE"), "1" if selected == scene.READ else None
        )
        self.assertEqual(env["BLENG_RF_PARITY"], "1")
        self.assertNotIn("BLENG_RF_STREAM", env)
        self.assertNotIn("BLENG_RF_CHANGE_UUID", env)
        self.assertTrue(self.trace.is_file())
        self.assertNotIn("released", self.trace.read_text())
        root = Path(env["BLENG_RF_COORDINATION"])
        self.assertNotEqual(root, self.args.output)
        markers = list(scene.MARKERS)
        log = "connected: private-peer /private/debug\nread-only=[52, 45, 41, 44, 5f, 31]\n"
        if selected == "gatt":
            markers = ["subscription-enabled", "indication-enabled", "disposed"]
            for _, marker, _ in self.receipt["steps"]:
                if marker:
                    markers.extend((marker, marker + "-rejected"))
            log += "read-back=[5a]\nnotification=[ef]\n"
        if selected == scene.pyo3_held.RESOLVE:
            markers = ["discovered"]
            if target == "read":
                log = "connected\ndiscovered the hold target\n"
            else:
                self.assertEqual((root / "expected-before").read_bytes(), b"\0")
                self.assertEqual((root / "requested-write").read_bytes(), b"\x53\x0c")
                log = "committed-write=verified\ndisconnected\ndisposed\n"
        elif selected in scene.pyo3_held.SCENES:
            markers = ["discovered"]
            if target == "read":
                log = "connected\ndiscovered the hold target\nheld_elapsed_ms=2017\n"
            else:
                log = f"held_target={target}\nheld_elapsed_ms=2017\nheld_state=verified\ndisconnecting\ndisconnect accepted\ndisconnected\ndisposed\n"
                if target == "write":
                    self.assertEqual((root / "expected-before").read_bytes(), b"\x00")
                    self.assertEqual(
                        (root / "requested-write").read_bytes(), b"\x53\x0c"
                    )
        elif selected == "cancellation":
            markers = ["discovered", "cancelled", "disposed"]
            log = "connected\ndiscovered the hold target\n"
        else:
            log += "disconnected\ndisposed\n"
        for marker in markers:
            (root / marker).write_text(env["BLENG_RF_SESSION"])
        child = Mock(returncode=0)

        def poll():
            if (
                selected == scene.pyo3_held.RESOLVE
                and self.trace.with_name("released-ticket").exists()
            ):
                if target == "commit-write":
                    (root / "state-verified").write_text(env["BLENG_RF_SESSION"])
                (root / "disposed").write_text(env["BLENG_RF_SESSION"])
                return None
            return 0 if (root / "disposed").exists() else None

        child.poll.side_effect = poll
        raw = (
            f"{log}test {test} ... ok\n"
            "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.50s\n"
        )

        def communicate(*, timeout):
            if selected in scene.pyo3_held.SCENES:
                self.trace.with_name("disposed").touch()
            return raw.encode(), None

        child.communicate.side_effect = communicate
        return child

    def exercise(self):
        result = scene.run(self.args)
        self.assertEqual(
            (result["generation"], result["closed"], result["mtu"]), (7, 9, 185)
        )
        self.assertEqual(self.trace.read_text(), "closed-released")
        self.assertFalse(result["binding_verified"])
        return SimpleNamespace(
            directory=self.args.output,
            pin=result["sha256"],
            source=self.args.source,
            image=self.args.image[0],
            wheel=self.wheel,
            central=self.args.central[0],
            binding=None,
        )

    def prepare_gatt(self, selected="gatt"):
        self.args.scene = selected
        cycle = self.receipt["cycle"]
        steps = gatt_plan(self.profile, cycle)["steps"]
        # The SDK returns the inspection separately from the last channel event.
        steps[-1][2].pop()
        for _, _, events in steps:
            for row in events:
                if "receipt" in row:
                    for key in (
                        "generation",
                        "database_epoch",
                        "database_before",
                        "database_after",
                    ):
                        if key in row["receipt"]:
                            row["receipt"][key] -= 10
        if selected == "gatt":
            for row in (cycle, self.receipt["after"]):
                row.update(records=11, evictions=3)
            cycle["advertising"]["connection"]["database_epoch"] = 9
            steps[3][2][0]["receipt"]["transmission"].update(
                observation=11, pdu_sequence=8
            )
        else:
            request, _, (armed, held, terminal) = steps[1]
            request.update(decision="commit", defer=True, hold_ms=15000)
            ticket = terminal["receipt"]["ticket_sha256"]
            armed.update(sequence=1)
            held.update(sequence=1, ticket_sha256=ticket)
            terminal["receipt"].update(sequence=1, att_code=0, outcome="read-completed")
            steps = [
                (request, "discovered", [armed, held]),
                ({"op": "release", "ticket_sha256": ticket}, None, [terminal]),
                steps[-1],
            ]
        self.receipt["steps"] = steps
        _write(self.args.image[0] / "plan", self.receipt)
        return steps

    def reference(self, boot, selected=None):
        folder = self.root / "reference"
        folder.mkdir(exist_ok=True)
        session = str(uuid.uuid4())
        report = json.loads((self.args.output / "passed.json").read_bytes())
        selected = selected or report.get("scene", "cancellation")
        attempt = {
            "scope": "nrfix-apple-comparison",
            "protocol": "candidate",
            "slot": "a",
            "scene": selected,
            "host_manifest_sha256": self.args.pin,
        }
        _write(folder / "attempt.json", attempt)
        if selected == "gatt":
            facts = {"notification": [1, 2, 6], "indication": [2, 4, 7]}
            steps = gatt_plan(self.profile, self.receipt["cycle"])["steps"]
            for command, name, _ in steps:
                if name is None:
                    continue
                facts[name] = {
                    "role": command["role"],
                    "before": command["before"],
                    "request": command["requested"],
                    "status_sha256": hashlib.sha256(
                        ("python" + name).encode()
                    ).hexdigest(),
                }
                for suffix in ("", "-armed", "-rejected"):
                    (folder / (name + suffix)).write_text(session)
            for marker in (
                "subscription-enabled",
                "value-applied",
                "indication-enabled",
                "indication-applied",
                "disposed",
            ):
                (folder / marker).write_text(session)
        else:
            facts = {
                "discovered": {
                    "role": "read-only",
                    "before": "524541445f31",
                    "request": "",
                    "ticket_sha256": "d" * 64,
                }
            }
            for name in ("discovered", "armed", "held", "cancelled", "disposed"):
                (folder / name).write_text(session)
        for name, value in scene.native_compare.handoffs(self.profile).items():
            (folder / name).write_bytes(value)
        test = scene.candidate_apple.TESTS[selected][1]
        (folder / "host.log").write_text(
            f"test {test} ... ok\ntest result: ok. 1 passed\n"
        )
        pin = _write(
            folder / "passed.json",
            attempt
            | {
                **{
                    k: report[k]
                    for k in ("image_sha256", "profile_sha256", "central_sha256", "sdk")
                },
                "session_id": session,
                "log_sha256": sha256_file(folder / "host.log"),
                "binding_sha256": _write(
                    folder / "binding.json",
                    {
                        "session_id": session,
                        "boot": boot,
                        "resource_identity": "jlink:123",
                    },
                ),
                "close_sha256": _write(
                    folder / "close.json",
                    {
                        "session_id": session,
                        "generation": 7,
                        "restarts": 1,
                        "idle": True,
                    },
                ),
                "resume": {"before": 0, "after": 1},
                "facts": facts,
            },
        )
        return folder, pin

    def prepare_held(self, selected="held-cancel", target="read", ccc_role=None):
        self.args.scene = selected
        self.args.target = target
        self.args.ccc_role = ccc_role
        operation, role, before, requested = {
            "read": ("read", "read-only", "524541445f31", ""),
            "write": ("write", "read-write", "00", "530c"),
            "enable": ("ccc", "updates", "0000", "0100"),
            "disable": ("ccc", "updates", "0100", "0000"),
        }[target]
        if ccc_role == "indications":
            role = "indications"
            before, requested = (
                ("0000", "0200") if target == "enable" else ("0200", "0000")
            )
        self.receipt["expected_command"] = {
            "operation": operation,
            "role": role,
            "before": before,
            "requested": requested,
        }
        self.args.wheel = (
            self.wheel,
            self.package({"nrfix/__init__.py": _FAKE + _HELD}),
        )
        connection = self.receipt["cycle"]["advertising"]["connection"]
        self.receipt["expiry"] = {
            "scope": "nrfix-held-expiry-v2",
            "manifest_sha256": self.args.image[1],
            "opening_snapshot_sha256": self.args.snapshot,
            "binding_sha256": connection["binding_sha256"],
            "generation": 7,
            "database_epoch": 7,
            "sequence": 1,
            "ticket_sha256": "c" * 64,
            "status_sha256": "e" * 64,
            "arm_ms": 5000,
            "hold_ms": 2000,
            **self.receipt["expected_command"],
            "winner": "hold-expiry",
            "outcome": "hold-expired",
            "captured": True,
            "callback": "not-invoked",
            "att_code": 14,
            "response": "tx-completed",
            "infrastructure": "none",
            "after": before,
            "retired": True,
            "rearmable": True,
            "references_zero": True,
            "restarts": 1,
        }
        _write(self.args.image[0] / "plan", self.receipt)
        clock = self.enterContext(
            patch.object(scene.pyo3_held, "time", wraps=scene.pyo3_held.time)
        )
        self.quiet = clock.sleep = Mock(
            side_effect=lambda seconds: self.assertEqual(
                self.trace.read_text(), "pending"
            )
        )

    def prepare_resolution(self, target):
        self.prepare_held(scene.pyo3_held.RESOLVE, target)
        build = self.args.image[0]
        manifest = json.loads((build / "manifest.json").read_bytes())
        manifest["inputs"] = {"rustflags": ["--cfg=nrfix_ack_lab"]}
        pin = _write(build / "manifest.json", manifest)
        self.args.image = (build, pin)
        source = self.args.source / "manifest.json"
        self.args.pin = _write(
            source, json.loads(source.read_bytes()) | {"artifact_sha256": pin}
        )
        for side in ("before", "after"):
            self.receipt[side]["manifest_sha256"] = pin
        self.receipt["resolution"] = self.receipt.pop("expiry") | {
            "manifest_sha256": pin,
            "scope": "nrfix-resolve-observation-v1",
            "hold_ms": 5000,
            "decision": "commit",
            "winner": "commit",
            "outcome": "read-completed" if target == "read" else "committed",
            "callback": "returned",
            "att_code": 0,
            "after": "524541445f31" if target == "read" else "530c",
        }
        _write(build / "plan", self.receipt)
        self.args.wheel = (
            self.wheel,
            self.package({"nrfix/__init__.py": _FAKE + _HELD + _RESOLUTION}),
        )

    def check_resolution(self, target):
        self.prepare_resolution(target)
        result = scene.run(self.args)
        self.assertEqual(result["exception"], "UnconfirmedError")
        self.assertEqual(result["scope"], scene.pyo3_held.RESOLVE_SCOPE)
        self.assertGreaterEqual(result["release_elapsed_ms"], 1800)
        self.assertEqual(result["outcome"], self.receipt["resolution"]["outcome"])
        self.assertEqual(self.trace.read_text(), "reacquired-released")
        self.quiet.assert_called_once_with(122)
        args = SimpleNamespace(
            directory=self.args.output,
            pin=result["sha256"],
            source=self.args.source,
            image=self.args.image[0],
            wheel=self.wheel,
            central=self.args.central[0],
            binding=None,
        )
        with self.assertRaisesRegex(EvidenceError, "requires binding"):
            scene.verify(args)
        before, after, worker = self.swd_boundaries(args)
        args.swd = [*before, *after, worker]
        args.binding = self.reference("09" * 16, "gatt")
        self.assertEqual(
            scene.verify(args)["binding_scope"], "operation+idle-boundaries"
        )
        close = json.loads((args.directory / "close.json").read_bytes())
        report = json.loads((args.directory / "passed.json").read_bytes())
        for row, change in (
            (close, {"consumed": False}),
            (close["stopped"], {"cause": "Io"}),
            (close["stopped"], {"release_elapsed_ms": 5000, "elapsed_ms": 5100}),
            (close["stopped"], {"release_elapsed_ms": True}),
            (close["stopped"], {"operation": "ARM"}),
            (close["stopped"], {"elapsed_ms": 0}),
            (close["resolution"], {"winner": "hold-expiry"}),
            (close["resolution"], {"decision": "reject"}),
            (close["resolution"], {"ticket_sha256": "1" * 64}),
        ):
            with (
                self.subTest(change=change),
                patch.dict(row, change),
                self.assertRaises(EvidenceError),
            ):
                scene._close(close, report, self.profile)

    def test_resolution_after_uart_read_timeout(self):
        self.check_resolution("read")

    def test_resolution_after_uart_write_timeout(self):
        self.check_resolution("write")

    def test_resolution_requires_lab_build_and_explicit_supported_target(self):
        self.prepare_held(scene.pyo3_held.RESOLVE, "read")
        with self.assertRaisesRegex(EvidenceError, "lab selection"):
            scene.run(self.args)
        self.prepare_resolution("write")
        for target in ("enable", None):
            self.args.output = self.root / str(target)
            self.args.target = target
            with self.assertRaisesRegex(EvidenceError, "explicit"):
                scene.run(self.args)
        self.device.assert_not_called()

    def test_resolution_rejects_an_unrelated_cause(self):
        self.prepare_resolution("read")
        _write(self.args.image[0] / "plan", self.receipt | {"bad_cause": True})
        with self.assertRaises((RuntimeError, EvidenceError, EOFError)):
            scene.run(self.args)
        self.assertFalse((self.args.output / "passed.json").exists())
        self.quiet.assert_not_called()

    def verify_held(self):
        result = scene.run(self.args)
        self.assertEqual((result["generation"], result["closed"]), (7, 9))
        self.assertEqual(result["scope"], "nrfix-pyo3-held-v3")
        self.assertEqual(result["target"], self.args.target)
        self.quiet.assert_called_once_with(122)
        self.assertEqual(self.trace.read_text(), "reacquired-released")
        close = json.loads((self.args.output / "close.json").read_bytes())
        self.assertEqual(close["expiry"], self.receipt["expiry"])
        self.assertNotIn("cycle", close)
        args = SimpleNamespace(
            directory=self.args.output,
            pin=result.pop("sha256"),
            source=self.args.source,
            image=self.args.image[0],
            wheel=self.wheel,
            central=self.args.central[0],
            binding=None,
        )
        self.assertEqual(scene.verify(args), result)
        self.assertFalse(result["binding_verified"])
        return args, result

    def test_held_cancellation_requires_the_error_then_a_fresh_idle_inspection(self):
        self.prepare_held()
        args, result = self.verify_held()
        self.assertEqual(result["exception"], "CancelledError")
        close = args.directory / "close.json"
        passed = args.directory / "passed.json"
        row = json.loads(close.read_bytes())
        report = json.loads(passed.read_bytes())
        for target, change in (
            (row["stopped"], {"exception": "TimeoutError"}),
            (row["stopped"], {"elapsed_ms": 1800}),
            (row["stopped"], {"busy_close_refused": 1}),
            (row["ticket"], {"ticket_sha256": "a" * 64}),
            (row["ticket"], {"before": "00"}),
            (row["ticket"], {"requested": "01"}),
            (row["after"], {"records": 11}),
            (row["reacquired"], {"snapshot_sha256": "1" * 64}),
            (row, {"pending": "Timeout"}),
            (row, {"cycle": self.receipt["cycle"]}),
        ):
            with (
                self.subTest(change=change),
                patch.dict(target, change),
                self.assertRaises(EvidenceError),
            ):
                report["close_sha256"] = _write(close, row)
                args.pin = _write(passed, report)
                scene.verify(args)
        report["close_sha256"] = _write(close, row)
        log = args.directory / "host.log"
        data = log.read_bytes()
        for bad in (b"1", b"1799", b"5001", b"2017\nheld_elapsed_ms=2017"):
            with self.subTest(duration=bad), self.assertRaises(EvidenceError):
                log.write_bytes(data.replace(b"2017", bad))
                report["log_sha256"] = sha256_file(log)
                args.pin = _write(passed, report)
                scene.verify(args)

    def test_held_log_duration_must_fit_the_single_apple_test(self):
        self.prepare_held(target="write")
        args, _ = self.verify_held()
        passed, log = args.directory / "passed.json", args.directory / "host.log"
        report = json.loads(passed.read_bytes())
        original = log.read_bytes()

        def verify(held_ms, seconds):
            log.write_bytes(
                original.replace(b"2017", held_ms).replace(b"2.50s", seconds + b"s")
            )
            args.pin = _write(passed, report | {"log_sha256": sha256_file(log)})
            return scene.verify(args)

        self.assertEqual(verify(b"2010", b"2.00")["target"], "write")
        for held_ms, seconds in (
            (b"2011", b"2.00"),
            (b"2017", b"1.50"),
            (b"2017", b"2..50"),
            (b"2017", b"2.5"),
        ):
            with (
                self.subTest(seconds=seconds),
                self.assertRaisesRegex(EvidenceError, "duration"),
            ):
                verify(held_ms, seconds)

    def test_held_reference_cannot_reuse_a_ticket_or_status(self):
        self.prepare_held()
        args, _ = self.verify_held()
        for selected, step, key in (
            ("cancellation", "discovered", "ticket_sha256"),
            ("gatt", "reject-read", "status_sha256"),
        ):
            args.binding = self.reference("09" * 16, selected)
            self.assertTrue(scene.verify(args)["binding_verified"])
            directory, _ = args.binding
            passed = directory / "passed.json"
            report = json.loads(passed.read_bytes())
            for field in ("ticket_sha256", "status_sha256"):
                with self.subTest(reference=selected, reused=field):
                    report["facts"][step][key] = self.receipt["expiry"][field]
                    args.binding = directory, _write(passed, report)
                    with self.assertRaisesRegex(EvidenceError, "reused native receipt"):
                        scene.verify(args)

    def test_held_reference_must_have_a_disjoint_generation_range(self):
        self.prepare_held(target="enable", ccc_role="indications")
        args, _ = self.verify_held()
        directory, _ = self.reference("09" * 16, "cancellation")
        passed, close = directory / "passed.json", directory / "close.json"
        report, row = (json.loads(p.read_bytes()) for p in (passed, close))
        for generation in (7, 8, 9, 10, 11):
            with self.subTest(generation=generation):
                report["close_sha256"] = _write(close, row | {"generation": generation})
                args.binding = directory, _write(passed, report)
                if generation in (7, 11):
                    self.assertTrue(scene.verify(args)["binding_verified"])
                else:
                    with self.assertRaisesRegex(
                        EvidenceError, "overlapping generations"
                    ):
                        scene.verify(args)

    def test_held_timeout_binds_the_original_operation_after_failure(self):
        self.prepare_held("held-timeout")
        args, result = self.verify_held()
        self.assertEqual(result["exception"], "TimeoutError")
        args.binding = self.reference("09" * 16, "cancellation")
        self.assertEqual(
            scene.verify(args),
            result | {"binding_verified": True, "binding_scope": "operation"},
        )
        args.binding = self.reference("08" * 16, "cancellation")
        with self.assertRaisesRegex(EvidenceError, "physical"):
            scene.verify(args)

    def swd_boundaries(self, args):
        binary = args.image / "image.bin"
        digest = sha256_file(binary)
        worker = "8" * 64

        def boundary(side):
            snapshot = self.receipt[side]
            device = hashlib.sha256(
                b"nrfix:gatt:v1\0jlink:123\0"
                + bytes([9]) * 16
                + snapshot["generation"].to_bytes(4, "little")
            ).hexdigest()
            row = {
                "scope": "nrfix-native-dk-v1",
                "action": "verify",
                "worker_sha256": worker,
                "checked_flash_bytes": binary.stat().st_size,
                "checkpoints": 1,
                "original_bin_sha256": digest,
                "readback_sha256": digest,
                "before": snapshot,
                "after": snapshot,
                "before_binding_sha256": device,
                "after_binding_sha256": device,
            }
            path = self.root / (side + ".json")
            return path, _write(path, row)

        return boundary("before"), boundary("after"), worker

    def test_held_swd_checks_both_boundaries_and_the_independent_boot(self):
        self.prepare_held()
        args, _ = self.verify_held()
        before, after, worker = self.swd_boundaries(args)
        args.swd = [*before, *after, worker]
        with self.assertRaisesRegex(EvidenceError, "separate Python reference"):
            scene.verify(args)
        args.binding = self.reference("09" * 16, "cancellation")
        result = scene.verify(args)
        self.assertTrue(result["binding_verified"])
        self.assertEqual(result["binding_scope"], "operation+idle-boundaries")
        args.binding = self.reference("08" * 16, "cancellation")
        with self.assertRaisesRegex(EvidenceError, "physical"):
            scene.verify(args)
        args.binding = self.reference("09" * 16, "cancellation")
        args.swd = [*after, *before, worker]
        with self.assertRaises(EvidenceError):
            scene.verify(args)
        row = json.loads(after[0].read_bytes())
        for change in (
            {"action": "install"},
            {"worker_sha256": "2" * 64},
            {"checkpoints": True},
            {"after_binding_sha256": "3" * 64},
            {"readback_sha256": "4" * 64},
            {"before": self.receipt["before"]},
            {"checked_flash_bytes": 1},
        ):
            with self.subTest(change=change), self.assertRaises(EvidenceError):
                args.swd = [*before, after[0], _write(after[0], row | change), worker]
                scene.verify(args)

    def test_held_expiry_requires_the_exact_retired_read(self):
        self.prepare_held()
        args, _ = self.verify_held()
        passed = args.directory / "passed.json"
        report = json.loads(passed.read_bytes())
        close = args.directory / "close.json"
        row = json.loads(close.read_bytes())
        expiry = row["expiry"]
        for change in (
            {"scope": "nrfix-held-read-expiry-v2"},
            {"manifest_sha256": "f" * 64},
            {"opening_snapshot_sha256": row["after"]["snapshot_sha256"]},
            {"binding_sha256": "0" * 64},
            {"generation": 9},
            {"database_epoch": 8},
            {"sequence": True},
            {"ticket_sha256": "a" * 64},
            {"status_sha256": "E" * 64},
            {"status_sha256": expiry["ticket_sha256"]},
            {"arm_ms": 2000},
            {"hold_ms": 5000},
            {"role": "read-write"},
            {"operation": "write"},
            {"winner": "release"},
            {"outcome": "rejected"},
            {"captured": 1},
            {"callback": "invoked"},
            {"att_code": 0},
            {"response": "submitted"},
            {"infrastructure": "timeout"},
            {"after": expiry["after"].upper()},
            {"retired": False},
            {"rearmable": False},
            {"references_zero": False},
            {"restarts": True},
            {"extra": True},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                report["close_sha256"] = _write(
                    close, row | {"expiry": expiry | change}
                )
                args.pin = _write(passed, report)
                scene.verify(args)
        del expiry["references_zero"]
        report["close_sha256"] = _write(close, row)
        args.pin = _write(passed, report)
        with self.assertRaisesRegex(EvidenceError, "references_zero"):
            scene.verify(args)

    def test_held_swd_cannot_substitute_for_the_operation_binding(self):
        self.prepare_held()
        args, _ = self.verify_held()
        args.binding = self.reference("09" * 16, "cancellation")
        before, after, worker = self.swd_boundaries(args)
        args.swd = [*before, *after, worker]
        close = args.directory / "close.json"
        row = json.loads(close.read_bytes())
        passed = args.directory / "passed.json"
        report = json.loads(passed.read_bytes())
        row["expiry"]["binding_sha256"] = "f" * 64
        report["close_sha256"] = _write(close, row)
        args.pin = _write(passed, report)
        with self.assertRaisesRegex(EvidenceError, "physical"):
            scene.verify(args)
        del row["expiry"]
        report["close_sha256"] = _write(close, row)
        args.pin = _write(passed, report)
        with self.assertRaisesRegex(EvidenceError, "expiry"):
            scene.verify(args)

    def test_legacy_held_inventory_and_boundary_only_binding(self):
        self.prepare_held()
        args, result = self.verify_held()
        passed = args.directory / "passed.json"
        report = json.loads(passed.read_bytes())
        attempt = args.directory / "attempt.json"
        inputs = json.loads(attempt.read_bytes())
        close = args.directory / "close.json"
        row = json.loads(close.read_bytes())
        expiry = row.pop("expiry")
        report["close_sha256"] = _write(close, row)
        args.pin = _write(passed, report)
        with self.assertRaisesRegex(EvidenceError, "expiry"):
            scene.verify(args)

        legacy = "nrfix-pyo3-held-read-v1"
        report["scope"] = legacy
        args.pin = _write(passed, report)
        with self.assertRaisesRegex(EvidenceError, "scope"):
            scene.verify(args)
        for data in (inputs, report, result):
            del data["target"]
        row["ticket"]["expected_read"] = row["ticket"].pop("before")
        del row["ticket"]["requested"]
        report["close_sha256"] = _write(close, row)
        inputs.update(
            scope=legacy,
            wheel_sha256=self.package({"nrfix/__init__.py": _LEGACY_HELD}),
        )
        report.update(inputs, attempt_sha256=_write(attempt, inputs))
        args.pin = _write(passed, report)
        self.assertEqual(scene.verify(args), result | {"scope": legacy})
        args.binding = self.reference("09" * 16, "cancellation")
        with self.assertRaisesRegex(EvidenceError, "no successful connection"):
            scene.verify(args)
        before, after, worker = self.swd_boundaries(args)
        args.swd = [*before, *after, worker]
        self.assertEqual(
            scene.verify(args),
            result
            | {
                "scope": legacy,
                "binding_verified": True,
                "binding_scope": "idle-boundaries",
            },
        )
        reference, _ = args.binding
        previous = reference / "passed.json"
        data = json.loads(previous.read_bytes())
        data["facts"]["discovered"]["ticket_sha256"] = row["ticket"]["ticket_sha256"]
        args.binding = reference, _write(previous, data)
        with self.assertRaisesRegex(EvidenceError, "reused native receipt"):
            scene.verify(args)
        args.binding = self.reference("09" * 16, "cancellation")
        report["close_sha256"] = _write(close, row | {"expiry": expiry})
        args.pin = _write(passed, report)
        with self.assertRaises(EvidenceError):
            scene.verify(args)

    def test_legacy_read_with_expiry_still_binds_its_operation(self):
        self.prepare_held()
        args, _ = self.verify_held()
        close, passed, attempt = (
            args.directory / name
            for name in ("close.json", "passed.json", "attempt.json")
        )
        row, report, inputs = (
            json.loads(p.read_bytes()) for p in (close, passed, attempt)
        )
        for data in (inputs, report):
            del data["target"]
            data["scope"] = "nrfix-pyo3-held-read-v2"
        row["ticket"]["expected_read"] = row["ticket"].pop("before")
        del row["ticket"]["requested"]
        row["expiry"]["scope"] = "nrfix-held-read-expiry-v1"
        del row["expiry"]["before"], row["expiry"]["requested"]
        report.update(
            attempt_sha256=_write(attempt, inputs), close_sha256=_write(close, row)
        )
        args.pin = _write(passed, report)
        args.binding = self.reference("09" * 16, "cancellation")
        self.assertEqual(scene.verify(args)["binding_scope"], "operation")
        report["target"] = "write"
        args.pin = _write(passed, report)
        with self.assertRaises(EvidenceError):
            scene.verify(args)

    def test_wire_target_requires_the_matching_before_and_request(self):
        for target in ("write", "enable", "disable"):
            with self.subTest(target=target):
                self.args.output = self.root / target
                self.trace.unlink(missing_ok=True)
                self.trace.with_name("disposed").unlink(missing_ok=True)
                self.prepare_held(target=target)
                args, _ = self.verify_held()
                passed, close = (
                    args.directory / "passed.json",
                    args.directory / "close.json",
                )
                report, row = (
                    json.loads(passed.read_bytes()),
                    json.loads(close.read_bytes()),
                )
                for key in ("before", "requested", "after"):
                    bad = row["expiry"] | {key: "ff"}
                    report["close_sha256"] = _write(close, row | {"expiry": bad})
                    args.pin = _write(passed, report)
                    with self.assertRaises(EvidenceError):
                        scene.verify(args)
                report["close_sha256"] = _write(close, row)
                args.pin = _write(passed, report)
                (args.directory / "state-verified").write_text(str(uuid.uuid4()))
                with self.assertRaisesRegex(EvidenceError, "foreign handoff"):
                    scene.verify(args)

    def test_indication_direction_and_characteristic_are_independently_bound(self):
        for action in ("enable", "disable"):
            with self.subTest(action=action):
                self.trace.unlink(missing_ok=True)
                self.trace.with_name("disposed").unlink(missing_ok=True)
                self.args.output = self.root / action
                self.prepare_held(target=action, ccc_role="indications")
                args, result = self.verify_held()
                self.assertEqual(result["ccc_role"], "indications")
                passed, close = (
                    args.directory / "passed.json",
                    args.directory / "close.json",
                )
                report, row = (json.loads(p.read_bytes()) for p in (passed, close))
                row["expiry"]["role"] = "updates"
                row["ticket"]["role"] = "updates"
                report["close_sha256"] = _write(close, row)
                args.pin = _write(passed, report)
                with self.assertRaises(EvidenceError):
                    scene.verify(args)
                log = args.directory / "host.log"
                log.write_bytes(log.read_bytes().replace(b"-indication", b""))
                report["log_sha256"] = sha256_file(log)
                args.pin = _write(passed, report)
                with self.assertRaisesRegex(EvidenceError, "wrong Apple"):
                    scene.verify(args)

    def test_ccc_role_cannot_retarget_a_write(self):
        self.prepare_held(target="write")
        self.args.ccc_role = "indications"
        with self.assertRaisesRegex(EvidenceError, "CCC role"):
            scene.run(self.args)
        self.device.assert_not_called()

    def test_incompatible_target_fails_before_acquiring_a_lease(self):
        self.args.target = "disable"
        self.args.scene = "cancellation"
        with self.assertRaisesRegex(EvidenceError, "target requires"):
            scene.run(self.args)
        self.device.assert_not_called()

    def test_read_only_expiry_wheel_cannot_start_new_operations(self):
        self.args.scene = "held-cancel"
        self.args.target = "write"
        data = _FAKE + _HELD + b"\nHoldExpiryProof.__required_keys__ = {'after'}\n"
        self.args.wheel = self.wheel, self.package({"nrfix/__init__.py": data})
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertFalse(self.trace.exists())
        self.central.assert_not_called()

    def test_held_requires_expiry_api_before_acquisition(self):
        self.args.scene = "held-cancel"
        self.args.wheel = self.wheel, self.package({"nrfix/__init__.py": _LEGACY_HELD})
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertFalse(self.trace.with_name("acquired").exists())
        self.central.assert_not_called()
        self.assertTrue((self.args.output / "failed.json").is_file())
        self.assertFalse((self.args.output / "passed.json").exists())

    def prepare_admission(self):
        self.prepare_held("held-timeout", target="disable", ccc_role="indications")
        data = _FAKE + _HELD + _ADMISSION
        self.args.wheel = self.wheel, self.package({"nrfix/__init__.py": data})

    def check_admission_failure(self, case, expected):
        self.args.output = self.root / str(uuid.uuid4())
        calls = self.trace.with_name("calls")
        calls.unlink(missing_ok=True)
        scanning = self.trace.with_name("scanning")
        scanning.unlink(missing_ok=True)
        _write(self.args.image[0] / "plan", self.receipt | {"admission": case})

        def scan(argv, *, env):
            scanning.touch()
            child = Mock()
            child.poll.return_value = None
            child.communicate.return_value = (b"private scan log /private/path", None)
            return child

        self.central.side_effect = scan
        with (
            patch.object(scene.host_command, "stop") as stop,
            patch.object(apple_watchdog, "_wait_marker") as marker,
            self.assertRaisesRegex(EvidenceError, "held admission failed"),
        ):
            scene.run(self.args)
        marker.assert_not_called()
        if case.get("scan"):
            stop.assert_called_once()
        self.assertEqual(calls.read_text(), "gatt\n")
        self.assertEqual(self.trace.read_text(), "inspected-released")
        self.quiet.assert_not_called()
        self.assertEqual(
            {p.name for p in self.args.output.iterdir()},
            {"attempt.json", "failed.json"},
        )
        self.assertEqual(
            json.loads((self.args.output / "failed.json").read_bytes()),
            {"stage": "held-admission", "errors": "EvidenceError"} | expected,
        )

    def test_held_reads_buffered_rejection_even_if_worker_has_exited(self):
        self.prepare_admission()
        child = Mock()
        child.poll.return_value = 1
        session = str(uuid.uuid4())
        before = self.receipt["before"]
        inputs = before | {
            "candidate_manifest_sha256": before["manifest_sha256"],
            "opening_snapshot_sha256": self.args.snapshot,
            "central_sha256": self.args.central[1],
        }
        with patch.object(scene.native.os, "set_blocking"):
            peer = scene.native.NativePeer(
                child, self.plan, session, scene=self.args.scene
            )
        peer._send = Mock()
        peer._read = Mock(
            side_effect=[
                canonical({"session_id": session, "before": before}) + b"\n",
                canonical({"serving": session}) + b"\n"
                b'{"event":"admission-failed","diagnostic":"Rejected","status":6,"detail":"private-port"}\n',
            ]
        )
        failure = {}
        with self.assertRaisesRegex(EvidenceError, "held admission failed"):
            scene._scene(
                peer,
                self.device.return_value[0],
                self.args.image[0],
                self.args.central[0],
                self.root,
                inputs,
                failure,
                scene.pyo3_held.target(
                    {"target": "disable", "ccc_role": "indications"}, self.profile
                ),
            )
        self.assertEqual(
            failure, {"stage": "held-admission", "diagnostic": "Rejected", "status": 6}
        )
        self.central.assert_not_called()
        self.assertEqual(peer._send.call_count, 2)

    def test_held_gets_delayed_rejection_after_channel_closes_during_scan(self):
        self.prepare_admission()
        self.check_admission_failure(
            {"channel": "closed", "scan": True, "error": "RejectedError", "status": 6},
            {"diagnostic": "Rejected", "status": 6},
        )

    def test_held_admission_does_not_need_a_channel_event_to_report_rejection(self):
        self.prepare_admission()
        for channel in ("silent", "empty"):
            with self.subTest(channel=channel):
                self.check_admission_failure(
                    {"channel": channel, "error": "RejectedError", "status": 5},
                    {"diagnostic": "Rejected", "status": 5},
                )

    def test_held_admission_never_guesses_busy_or_publishes_untrusted_status(self):
        self.prepare_admission()
        rejection = {"channel": "closed", "error": "RejectedError"}
        for fields in (
            {},
            {"status": True},
            {"status": 6.0},
            {"status": "6"},
            {"status": "private-port"},
            {"status": 0},
            {"status": 256},
        ):
            with self.subTest(fields=fields):
                self.check_admission_failure(
                    rejection | fields, {"diagnostic": "Rejected"}
                )
        for error, kind, expected in (
            ("TimeoutError", "Timeout", {"diagnostic": "Timeout"}),
            ("UnconfirmedError", "Unconfirmed", {"diagnostic": "Unconfirmed"}),
            ("NrfixError", "private-serial /private/path", {}),
            ("TimeoutError", "Rejected", {}),
        ):
            with self.subTest(error=error, kind=kind):
                self.check_admission_failure(
                    {"channel": "empty", "error": error, "kind": kind, "status": 6},
                    expected,
                )

    def test_held_admission_waits_for_a_real_blocking_connected_receive(self):
        self.prepare_admission()
        _write(
            self.args.image[0] / "plan",
            self.receipt | {"admission": {"channel": "connect"}},
        )
        _, result = self.verify_held()
        self.assertEqual(result["exception"], "TimeoutError")
        self.assertEqual(self.trace.with_name("calls").read_text(), "gatt\n")

    def test_held_rejects_early_handoffs_and_exit_before_authorizing_progress(self):
        for target, step, early in (
            ("read", "discovered", "read-verified"),
            ("write", "discovered", "disposed"),
            ("enable", "discovered", None),
            ("write", "armed", "expired"),
            ("disable", "held", "state-verified"),
            ("read", "held", None),
        ):
            with (
                self.subTest(step=step, early=early),
                tempfile.TemporaryDirectory() as tmp,
            ):
                self.check_early_handoff(Path(tmp), target, step, early)

    def check_early_handoff(self, root, target, step, early):
        plan = scene.pyo3_held.target({"target": target}, self.profile)
        peer = Mock(session_id=str(uuid.uuid4()), pending=b'{"event":"connected"}\n')
        peer._receive.return_value = {"event": "connected"}
        child = Mock()
        child.poll.return_value = None
        (root / "discovered").write_text(peer.session_id)

        def intervene(*_):
            if early is None:
                child.poll.return_value = 0
            else:
                (root / early).write_text(peer.session_id)

        if step == "discovered":
            intervene()
        elif step == "armed":
            peer.arm_operation.side_effect = intervene
        else:
            peer.held.side_effect = intervene
        failure = {}
        with self.assertRaisesRegex(EvidenceError, "premature|already exited"):
            scene.pyo3_held.drive(
                peer, root, child, time.monotonic() + 2, plan, failure
            )
        self.assertEqual(failure, {"stage": "held-central-" + step})
        if step == "discovered":
            peer.arm_operation.assert_not_called()
        self.assertEqual((root / "armed").exists(), step == "held")
        self.assertFalse((root / "held").exists())

    def test_held_central_never_records_an_unverified_stop_kind(self):
        self.prepare_held()
        data = _FAKE + _HELD + b"\nCancelledError.kind = 'private-serial'\n"
        self.args.wheel = self.wheel, self.package({"nrfix/__init__.py": data})
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertEqual(
            json.loads((self.args.output / "failed.json").read_bytes()),
            {"stage": "held-central-held", "errors": "EvidenceError"},
        )
        self.quiet.assert_not_called()

    def test_held_central_failure_retains_only_verified_progress(self):
        self.prepare_held(target="disable", ccc_role="indications")

        def foreign_state(root, name, session):
            self.signal_central(root, name, session)
            if name == "held":
                (root / "state-verified").write_text("private-serial")

        with (
            patch.object(apple_watchdog, "_signal", side_effect=foreign_state),
            self.assertRaisesRegex(RuntimeError, "foreign state-verified"),
        ):
            scene.run(self.args)
        self.assertEqual(
            json.loads((self.args.output / "failed.json").read_bytes()),
            {
                "stage": "held-central-expired",
                "primary": "Cancelled",
                "errors": "RuntimeError",
            },
        )
        self.assertEqual(
            {file.name for file in self.args.output.iterdir()},
            {"attempt.json", "failed.json"},
        )
        self.quiet.assert_not_called()

    def test_held_timeout_retains_disposed_if_central_exit_fails(self):
        self.prepare_held("held-timeout")

        def fail(argv, *, env):
            child = self.start_central(argv, env=env)
            child.returncode = 1
            return child

        self.central.side_effect = fail
        with self.assertRaisesRegex(EvidenceError, "Apple test failed"):
            scene.run(self.args)
        self.assertEqual(
            json.loads((self.args.output / "failed.json").read_bytes()),
            {
                "stage": "held-central-disposed",
                "primary": "Timeout",
                "errors": "EvidenceError",
            },
        )
        self.quiet.assert_not_called()

    def test_held_expiry_not_idle_is_an_error_before_inspection(self):
        self.prepare_held()
        _write(self.args.image[0] / "plan", self.receipt | {"expiry_error": "NotIdle"})
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertEqual(self.trace.read_text(), "expiry-released")
        failure = json.loads((self.args.output / "failed.json").read_bytes())
        self.assertEqual(
            failure,
            {
                "stage": "verify-hold-expiry",
                "primary": "Cancelled",
                "diagnostic": "NotIdle",
                "errors": "EvidenceError",
            },
        )
        self.quiet.assert_not_called()
        self.assertFalse((self.args.output / "passed.json").exists())

    def test_held_diagnostic_never_copies_untrusted_error_detail(self):
        self.prepare_held()
        _write(
            self.args.image[0] / "plan",
            self.receipt | {"expiry_error": "private-serial"},
        )
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        failure = json.loads((self.args.output / "failed.json").read_bytes())
        self.assertNotIn("diagnostic", failure)
        self.assertEqual(failure["stage"], "verify-hold-expiry")

    def test_held_active_rejection_with_the_same_att_code_cannot_pass(self):
        self.prepare_held()
        self.receipt["expiry"].update(winner="release", outcome="rejected", att_code=14)
        _write(self.args.image[0] / "plan", self.receipt)
        with self.assertRaisesRegex(EvidenceError, "winner"):
            scene.run(self.args)
        self.assertTrue((self.args.output / "failed.json").is_file())
        self.assertFalse((self.args.output / "passed.json").exists())

    def test_held_requires_token_support_before_acquisition(self):
        self.args.scene = "held-cancel"
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertFalse(self.trace.exists())
        self.central.assert_not_called()

    def test_held_unexpected_success_cannot_pass(self):
        self.prepare_held()
        _write(self.args.image[0] / "plan", self.receipt | {"success": True})
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertFalse((self.args.output / "passed.json").exists())

    def test_held_fails_on_a_serial_error_instead_of_not_idle(self):
        self.prepare_held()
        _write(self.args.image[0] / "plan", self.receipt | {"pending": "Io"})
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertFalse((self.args.output / "passed.json").exists())

    def test_gatt_relay_and_independent_pair(self):
        self.prepare_gatt()
        args = self.exercise()
        passed = args.directory / "passed.json"
        report = json.loads(passed.read_bytes())
        self.assertEqual(report["scene"], "gatt")
        self.assertEqual(len(report["terminals"]), 4)
        self.assertEqual(len(report["publications"]), 2)
        self.assertFalse(scene.verify(args)["binding_verified"])
        args.binding = self.reference("09" * 16)
        self.assertTrue(scene.verify(args)["binding_verified"])
        self.assertTrue((self.trace.parent / "closed").is_file())
        self.assertFalse((self.trace.parent / "cancelled").exists())
        args.binding = self.reference("09" * 16, "cancellation")
        with self.assertRaises(EvidenceError):
            scene.verify(args)
        args.binding = self.reference("09" * 16)
        for row, edit in (
            (report["terminals"][3], {"database_epoch": 7}),
            (report["publications"][0]["transmission"], {"observation": 10}),
            (report["publications"][1], {"delivery": "notify"}),
            (report["facts"]["reject-read"], {"status_sha256": "e" * 64}),
        ):
            with (
                self.subTest(edit=edit),
                patch.dict(row, edit),
                self.assertRaises(EvidenceError),
            ):
                args.pin = _write(passed, report)
                scene.verify(args)
        args.pin = _write(passed, report)
        (args.directory / "indication-applied").write_text(str(uuid.uuid4()))
        with self.assertRaisesRegex(EvidenceError, "foreign handoff"):
            scene.verify(args)

    def test_cancellation_relay_waits_for_ticket_and_rejects_foreign_reference(self):
        self.prepare_gatt("cancellation")
        args = self.exercise()
        args.binding = self.reference("09" * 16)
        self.assertTrue(scene.verify(args)["binding_verified"])
        args.binding = self.reference("08" * 16)
        with self.assertRaisesRegex(EvidenceError, "physical"):
            scene.verify(args)
        args.binding = self.reference("09" * 16)
        report = json.loads((args.directory / "passed.json").read_bytes())
        report["terminals"][0]["ticket_sha256"] = "a" * 64
        args.pin = _write(args.directory / "passed.json", report)
        with self.assertRaises(EvidenceError):
            scene.verify(args)

    def test_submitted_is_progress_without_a_command(self):
        steps = self.prepare_gatt()
        for command, _, responses in steps:
            if command["op"] == "publish":
                command["report_submitted"] = True
                sequence = responses[0]["receipt"]["sequence"]
                responses.insert(0, {"event": "submitted", "sequence": sequence})
        _write(self.args.image[0] / "plan", self.receipt)
        submitted = Mock()

        def publish(peer, role, deadline):
            return peer.publish_value(
                role, deadline, peer.profile.notification_value, submitted=submitted
            )["value"]

        with patch.object(scene.native.NativePeer, "publish", publish):
            self.exercise()
        self.assertEqual(submitted.call_count, 2)

    def test_read_only_sdk_fails_before_lease_for_gatt(self):
        self.args.scene = "gatt"
        pin = self.package({"nrfix/__init__.py": _FAKE + b"\ndel GattChannel\n"})
        self.args.wheel = (self.wheel, pin)
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertFalse(self.trace.exists())
        self.central.assert_not_called()

    def test_wrong_terminal_cancels_channel_before_pass(self):
        steps = self.prepare_gatt("cancellation")
        steps[1][2][0]["receipt"]["ticket_sha256"] = "c" * 64
        _write(self.args.image[0] / "plan", self.receipt)
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertTrue((self.trace.parent / "cancelled").is_file())
        self.assertFalse((self.args.output / "passed.json").exists())
        self.assertTrue(self.trace.read_text().endswith("-released"))

    def test_independent_post_gatt_inspection_must_match_cycle(self):
        self.prepare_gatt()
        self.receipt["after"]["snapshot_sha256"] = "f" * 64
        _write(self.args.image[0] / "plan", self.receipt)
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertFalse((self.args.output / "passed.json").exists())

    def test_isolated_lease_and_offline_physical_binding(self):
        installed = sys.modules["nrfix"]
        args = self.exercise()
        self.assertIs(sys.modules["nrfix"], installed)
        self.assertFalse(scene.verify(args)["binding_verified"])
        args.binding = self.reference("09" * 16)
        self.assertTrue(scene.verify(args)["binding_verified"])
        args.binding = self.reference("08" * 16)
        with self.assertRaisesRegex(EvidenceError, "physical"):
            scene.verify(args)
        self.device.assert_called_once()
        self.central.assert_called_once()
        output = b"".join(file.read_bytes() for file in args.directory.iterdir())
        for secret in (b"private-", b"jlink:", b"/private/", str(self.root).encode()):
            self.assertNotIn(secret, output)
        with self.assertRaises(FileExistsError):
            scene.run(self.args)

    def test_wheel_admission_never_imports_unreviewed_bytes(self):
        for change in (
            {"evil.pth": b"import evil"},
            {"nrfix/__pycache__/receipts.pyc": b""},
            {"nrfix/receipts.py": None},
            {"nrfix/_native.abi3.so": bytes(32)},
            {
                f"{self.dist}/METADATA": f"Name: foreign\nVersion: {self.version}\nRequires-Python: >=3.12\n".encode()
            },
            {
                f"{self.dist}/WHEEL": b"Root-Is-Purelib: false\nTag: cp312-abi3-macosx_11_0_x86_64\n"
            },
        ):
            with self.subTest(member=list(change)), self.assertRaises(EvidenceError):
                scene._wheel(self.wheel, self.package(change))
        self.args.wheel = (self.wheel, "a" * 64)
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.device.assert_not_called()
        self.central.assert_not_called()

    def test_stale_snapshot_never_serves_or_launches_central(self):
        self.args.snapshot = "a" * 64
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertEqual(self.trace.read_text(), "inspected-released")
        self.central.assert_not_called()
        self.assertFalse((self.args.output / "passed.json").exists())
        self.assertNotIn("private", (self.args.output / "failed.json").read_text())

    def test_parent_checks_opening_before_authorizing_serve(self):
        self.receipt["before"]["profile_sha256"] = "f" * 64
        _write(self.args.image[0] / "plan", self.receipt)
        with self.assertRaises(EvidenceError):
            scene.run(self.args)
        self.assertEqual(self.trace.read_text(), "inspected-released")
        self.central.assert_not_called()

    def test_failed_central_keeps_private_log_out_of_evidence_and_releases(self):
        def fail(argv, *, env):
            child = self.start_central(argv, env=env)
            child.returncode = 1
            return child

        self.central.side_effect = fail
        with self.assertRaisesRegex(EvidenceError, "Apple test failed"):
            scene.run(self.args)
        self.assertEqual(self.trace.read_text(), "closed-released")
        self.assertEqual(
            {path.name for path in self.args.output.iterdir()},
            {"attempt.json", "failed.json"},
        )

    def test_valid_rows_require_clean_worker_exit(self):
        with (
            patch.object(scene, "_WORKER", scene._WORKER + "\nraise SystemExit(2)\n"),
            self.assertRaisesRegex(EvidenceError, "worker exit failed"),
        ):
            scene.run(self.args)
        self.assertFalse((self.args.output / "passed.json").exists())

    def test_rehashed_close_cannot_hide_an_inconsistent_cycle(self):
        args = self.exercise()
        passed = args.directory / "passed.json"
        report = json.loads(passed.read_bytes())
        close = json.loads((args.directory / "close.json").read_bytes())
        ad = close["cycle"]["advertising"]
        for row, key, value in (
            (close, "session_id", str(uuid.uuid4())),
            (close["before"], "idle", 1),
            (close["before"], "evictions", 1),
            (close["cycle"], "snapshot_sha256", self.args.snapshot),
            (close["after"], "generation", 10),
            (close["after"], "disconnects", 2),
            (close["after"], "records", 11),
            (close["after"], "observation_enabled", True),
            (ad, "opening_snapshot_sha256", "4" * 64),
            (ad, "restarts", True),
            (ad, "requested_ms", 60000),
            (ad, "observed_ms", 30000),
            (ad["connection"], "mtu", 22),
            (ad["connection"], "mtu", 518),
            (ad["connection"], "generation", 8),
            (ad["connection"], "database_epoch", 9),
        ):
            with (
                self.subTest(key=key),
                patch.dict(row, {key: value}),
                self.assertRaises(EvidenceError),
            ):
                report["close_sha256"] = _write(args.directory / "close.json", close)
                args.pin = _write(passed, report)
                scene.verify(args)

    def test_pinned_inputs_handoffs_and_projected_log_are_rechecked(self):
        args = self.exercise()
        for path in (
            args.central,
            args.wheel,
            args.image / "image.bin",
            args.source / "profile.bin",
            *(
                args.directory / name
                for name in (
                    "expected-read",
                    "read-verified",
                    "disposed",
                    "requested-write",
                    "expected-notification",
                    "attempt.json",
                )
            ),
        ):
            original = path.read_bytes()
            path.write_bytes(b"unrelated")
            with self.subTest(name=path.name), self.assertRaises(EvidenceError):
                scene.verify(args)
            path.write_bytes(original)
        log = args.directory / "host.log"
        log.write_bytes(log.read_bytes().replace(b"52, 45", b"52, 46"))
        report = json.loads((args.directory / "passed.json").read_bytes())
        args.pin = _write(
            args.directory / "passed.json", report | {"log_sha256": sha256_file(log)}
        )
        with self.assertRaisesRegex(EvidenceError, "wrong Apple"):
            scene.verify(args)
