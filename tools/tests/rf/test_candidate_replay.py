"""Synthetic local archives only. No provider installation or device access."""

from __future__ import annotations

import hashlib
import io
import json
import secrets
import subprocess
import sys
import tempfile
import unittest
import zipfile
from contextlib import redirect_stderr, redirect_stdout
from copy import deepcopy
from pathlib import Path
from typing import Any
from unittest.mock import patch

from tools.fixture_runtime import ROOT, pinned_wheel
from tools.rf import candidate_replay as replay

_FROZEN = b"""
import json, os, sys
from pathlib import Path
command, directory, pin, protocol = sys.argv[1:]
assert command == 'replay' and Path(directory) == Path.cwd()
assert sys.flags.isolated and sys.flags.dont_write_bytecode and sys.flags.no_site
assert os.access('simulator', os.X_OK) and not os.access('host.py', os.X_OK)
manifest = json.loads(Path('manifest.json').read_bytes())
assert set(os.listdir()) == set(manifest['files']) | {'manifest.json'}
reply = json.loads(Path('check.py').read_bytes())[protocol]
print(json.dumps(dict(manifest, manifest_sha256=pin, protocol=protocol, **reply)))
"""


def _sha(raw: bytes) -> str:
    return hashlib.sha256(raw).hexdigest()


# SHA-256 of independent 55-byte tickets and full retired STATUS vectors for
# the nonces and handles below. Both reviewed profiles have the same initial values.
_RECEIPTS = (
    (
        "7bebe2ac4ceb180793ede2a2ca8b88e91701abce026785fea2d472aabf1145d1",
        "8b769052c5e08106844d185e8d1be77f9da8d554994b3ad16c1dc790ebec1b01",
    ),
    (
        "08f9fbe845a55f8089014ff5116974fea317bc0a6ce5d3ef2b46535fed978ba5",
        "3a4aee00da2945c964c343c905b0d7d901112b494c11e0e01f082e5bd9d882e4",
    ),
    (
        "c4817e70085bdd39a6df7d6387fd8e3dfdaac6bc207f2a0f767fba69714aeed8",
        "adbd7bd57c18f675f496dda8447af8d286d0d60fe2b888dcaafa799c802b41f7",
    ),
    (
        "e3da57f37b57c57ef0bac3db80bf8dd62cc4ce27d0d777d9ec002a25b454585f",
        "44713177aa88535eebacd39467a47e79b2b1c02e47a6e406decd3a17cbe29586",
    ),
)


def _evidence(profile: bytes) -> dict[str, Any]:
    initial = {
        item["role"]: item["initial_value_hex"]
        for item in json.loads(profile)["services"][0]["characteristics"]
    }
    handles = {
        "read_write": 1,
        "updates": 7,
        "indications": 11,
        "read_only": 0x4567,
        "write_only": 29,
        "updates_ccc": 9,
        "indications_ccc": 13,
        "description": 65535,
    }
    cases = []
    for seq, (op, target, old, request) in enumerate(
        (
            ("write", 1, initial["read-write"], "616263"),
            ("ccc", 9, "0000", "0100"),
            ("ccc", 9, "0100", "0000"),
            ("read", 0x4567, initial["read-only"], ""),
        ),
        1,
    ):
        cases.append(
            {
                "sequence": seq,
                "operation": op,
                "handle": target,
                "before_hex": old,
                "requested_hex": request,
                "after_hex": old,
                "att_error": 14,
                "winner": "reject",
                "outcome": "injected_reject",
                "callback": False,
                "committed": False,
                "tx_completed": True,
                "ready": True,
                "ticket_sha256": _RECEIPTS[seq - 1][0],
                "status_sha256": _RECEIPTS[seq - 1][1],
            }
        )
    return {
        "boot": "000102030405060708090a0b0c0d0e0f",
        "owner": "102132435465476798a9bacbdcedfe0f",
        "peer": "010102030405c0",
        "generation": 1,
        "closed_generation": 2,
        "advertising": False,
        "handles": handles,
        "cases": cases,
    }


def _parity(profile: bytes, handles: dict[str, int]) -> dict[str, Any]:
    data = json.loads(profile)
    initial = next(
        item["initial_value_hex"]
        for item in data["services"][0]["characteristics"]
        if item["role"] == "read-write"
    )
    value = data["notification_value_hex"]
    quiet = b"quiet".hex()
    return {
        "boot": secrets.token_hex(16),
        "owner": secrets.token_hex(16),
        "peer": "010102030405c0",
        "generation": 1,
        "handles": handles.copy(),
        "reads": [[1, 1, initial, "0b" + initial], [2, 10, initial, "0b" + initial]],
        "publications": [
            [0x1234, 2, 1, 1, "", value],
            [0x1234, 3, 2, 2, "1b3412" + value, value],
            [0x1234, 4, 2, 2, "1b3412" + value, value],
            [0x1234, 5, 2, 2, "1b34120003" + value, "0003" + value],
            [0x1234, 6, 1, 1, "", quiet],
            [0xABCD, 7, 3, 4, "1dcdab" + value, value],
            [0xABCD, 8, 3, 4, "1dcdab0007" + value, "0007" + value],
            [0xABCD, 9, 1, 1, "", quiet],
            [0x1234, 10, 3, 4, "1d341209" + value, "09" + value],
        ],
    }


_AD_FIELDS = {
    "a": bytes.fromhex("03 020106 04 03096a61"),
    "b": bytes.fromhex("07 020106 03030f18 03 020962"),
}


def _persistence(slot: str, handles: dict[str, int]) -> dict[str, Any]:
    return {
        "boot": secrets.token_hex(16),
        "owner": secrets.token_hex(16),
        "peer": "010102030405c0",
        "generation": 1,
        "handles": handles.copy(),
        "advertisement_hex": "01" + _AD_FIELDS[slot].hex(),
        "cycles": [
            [1, 2, 1, 0, 0, "5001", "0000", "0b5001"],
            [2, 3, 2, 0, 0, "5002", "0000", "0b5002"],
            [3, 4, 3, 0, 0, "5003", "0000", "0b5003"],
            [4, 5, 4, 0, 0, "5004", "0000", "0b5004"],
            [5, 6, 5, 0, 0, "5005", "0000", "0b5005"],
            [6, 7, 6, 0, 0, "5006", "0000", "0b5006"],
            [7, 8, 7, 0, 0, "5007", "0000", "0b5007"],
            [8, 9, 8, 0, 0, "5008", "0000", "0b5008"],
            [9, 10, 9, 0, 0, "5009", "0000", "0b5009"],
            [10, 11, 10, 0, 0, "500a", "0000", "0b500a"],
        ],
        "closed": [13, False, False, 11, 0, 0],
    }


def _service_changed(handles: dict[str, int]) -> dict[str, Any]:
    owner = secrets.token_hex(16)
    return {
        "boot": secrets.token_hex(16),
        "owner": owner,
        "peer": "010102030405c0",
        "generation": 1,
        "handles": handles.copy(),
        "sc": [8, 9, 24],
        "challenge_hex": owner,
        "changes": [
            [
                True,
                3,
                3,
                4,
                "1d08001800ffff",
                "11141800ffff9499b6a9cd1c4295b2072f7fecc0c75b",
                "0b9499b6a9cd1c4295b2072f7fecc0c75b",
                "0200",
                "0100",
                "0200",
                "0b" + owner,
            ],
            [
                False,
                4,
                3,
                4,
                "1d08001800ffff",
                "011018000a",
                "010a180001",
                "0200",
                "0100",
                "0200",
                "0b" + owner,
            ],
        ],
    }


def _notification_tx(profile: bytes, handles: dict[str, int]) -> dict[str, Any]:
    value = json.loads(profile)["notification_value_hex"]
    return {
        "boot": secrets.token_hex(16),
        "owner": secrets.token_hex(16),
        "peer": "010102030405c0",
        "generation": 1,
        "handles": handles.copy(),
        "records": [
            [5, 5, 0x1234, 1, "4e05" + value, "1b34124e05" + value, 4, 0, 99],
            [6, 6, 0x1234, 1, "4e06" + value, "1b34124e06" + value, 5, 0, 0],
            [7, 7, 0x1234, 1, "4e07" + value, "1b34124e07" + value, 6, 0, 0],
            [8, 8, 0x1234, 1, "4e08" + value, "1b34124e08" + value, 7, 0, 0],
            [9, 9, 0x1234, 1, "4e09" + value, "1b34124e09" + value, 8, 0, 0],
            [10, 10, 0x1234, 1, "4e0a" + value, "1b34124e0a" + value, 9, 0, 0],
            [11, 11, 0x1234, 1, "4e0b" + value, "1b34124e0b" + value, 10, 0, 0],
            [12, 12, 0x1234, 0, "4e0c" + value, "", 0, 0, None],
        ],
        "summary": {
            "records": 12,
            "updates": 12,
            "update_only": 2,
            "calls": 10,
            "api_ok": 10,
            "pdus": 10,
            "submit_ok": 0,
            "tx_ok": 0,
            "evictions": 4,
            "oldest_sequence": 5,
            "newest_sequence": 12,
            "count": 8,
            "state_flags": 5,
            "controller_completed": 10,
        },
    }


def _gatt_reset(handles: dict[str, int]) -> dict[str, Any]:
    return {
        "boot": secrets.token_hex(16),
        "owner": secrets.token_hex(16),
        "peer": "010102030405c0",
        "generation": 1,
        "handles": handles.copy(),
        "cycles": [
            [2, 3, 5, 6, 7, 9, 23, 1, False, True, "5201"],
            [4, 5, 11, 12, 13, 9, 23, 2, False, True, "5202"],
            [6, 7, 17, 18, 19, 9, 23, 3, False, True, "5203"],
            [8, 9, 23, 24, 25, 9, 23, 4, False, True, "5204"],
            [10, 11, 29, 30, 31, 9, 23, 5, False, True, "5205"],
            [12, 13, 35, 36, 37, 9, 23, 6, False, True, "5206"],
            [14, 15, 41, 42, 43, 9, 23, 7, False, True, "5207"],
            [16, 17, 47, 48, 49, 9, 23, 8, False, True, "5208"],
            [18, 19, 53, 54, 55, 9, 23, 9, False, True, "5209"],
            [20, 21, 59, 60, 61, 9, 23, 10, False, True, "520a"],
        ],
        "baseline": {
            "read_write": "00",
            "updates": "00",
            "indications": "00",
            "read_only": "524541445f31",
            "description": "4576656e7473",
            "updates_ccc": "0000",
            "indications_ccc": "0000",
            "service_changed_ccc": "0000",
            "write_only_pdu": "010a1d0002",
            "removed_service_pdu": "010a180001",
        },
        "closed": [23, False, False, 11, 0, 0],
    }


class CandidateReplayTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.archive = self.root / "archive"
        self.archive.mkdir()
        wheel, self.version, _ = pinned_wheel()
        self.current = wheel
        self.legacy = (
            ROOT
            / "tests/peripherals/wheels"
            / replay._LEGACY_DIGEST
            / "nrftest-0.2.0-py3-none-any.whl"
        )
        self.wheel = self.legacy.name
        with zipfile.ZipFile(wheel) as package:
            self.profiles = {
                key: package.read(
                    f"nrfix/_bundled/profiles/multifunction-rf-v2-{key}.json"
                )
                for key in ("a", "b")
            }
        self.inputs = {
            "frozen.py": _FROZEN,
            "host.py": b"raise AssertionError('do not import')",
            "simulator": b"synthetic",
            "pyserial-3.5-py2.py3-none-any.whl": b"synthetic dependency",
        }
        self._select(1)

    def _select(self, schema: int, slot: str = "a") -> None:
        self.inputs.pop(self.wheel, None)
        (self.archive / self.wheel).unlink(missing_ok=True)
        sdk = self.current if schema >= 5 else self.legacy
        self.wheel = sdk.name
        self.inputs[self.wheel] = sdk.read_bytes()
        if schema >= 6:
            self.inputs["candidate_wire.py"] = b"raise AssertionError('do not import')"
        else:
            self.inputs.pop("candidate_wire.py", None)
            (self.archive / "candidate_wire.py").unlink(missing_ok=True)
        if schema >= 8:
            self.inputs["dk_access.py"] = b"raise AssertionError('do not import')"
        else:
            self.inputs.pop("dk_access.py", None)
            (self.archive / "dk_access.py").unlink(missing_ok=True)
        self.replies = self._reports(slot, schema)
        self.inputs["check.py"] = json.dumps(self.replies).encode()
        header = hashlib.sha256(self.profiles[slot]).digest()
        if schema >= 3:
            header += b"\xde\xad\xbe\xef" + _AD_FIELDS[slot]
        self.inputs["profile.bin"] = header + b"opaque"
        self._publish()

    def _reports(self, slot: str, schema: int) -> dict[str, dict[str, Any]]:
        profile = self.profiles[slot]
        base = {
            "scope": "nrfix-offline-replay",
            "schema_version": schema,
            "versions": {"nrfix": self.version, "pyserial": "3.5"}
            if schema >= 5
            else {"nrftest": "0.2.0", "pyserial": "3.5"},
        }
        evidence = _evidence(profile)
        candidate = dict(base, checks=["exercise", "interruptions"], evidence=evidence)
        zephyr = dict(
            base,
            checks=[
                "v2 limits",
                "write rejected",
                "candidate refused v2 GET_LIMITS",
                "advertising off",
            ],
            evidence=None,
        )
        if schema >= 2:
            identity = {"image_sha256": _sha(b"image"), "profile_sha256": _sha(profile)}
            evidence.update(identity)
            evidence["handles"].update(updates=0x1234, indications=0xABCD)
            candidate["checks"].append("parity")
            candidate["parity"] = _parity(profile, evidence["handles"]) | identity
            zephyr["parity"] = None
            if schema >= 3:
                candidate["checks"].append("persistence")
                candidate["persistence"] = (
                    _persistence(slot, evidence["handles"]) | identity
                )
                zephyr["persistence"] = None
            if schema >= 4:
                candidate["checks"].append("service_changed")
                candidate["service_changed"] = (
                    _service_changed(evidence["handles"]) | identity
                )
                zephyr["service_changed"] = None
            if schema >= 6:
                candidate["checks"].append("notification_tx")
                candidate["notification_tx"] = (
                    _notification_tx(profile, evidence["handles"]) | identity
                )
                zephyr["notification_tx"] = None
            if schema >= 7:
                candidate["checks"].append("gatt_reset")
                candidate["gatt_reset"] = _gatt_reset(evidence["handles"]) | identity
                zephyr["gatt_reset"] = None
            if schema >= 8:
                candidate["idle_probe"] = [1, 0, 127, 7, 31, 1]
                zephyr["idle_probe"] = None
        return {"candidate": candidate, "zephyr-v2": zephyr}

    def _publish(self) -> None:
        # Build the test pin from the producer's bytes before creating the archive.
        self.manifest: dict[str, Any] = {
            "artifact_sha256": _sha(b"artifact"),
            "image_sha256": _sha(b"image"),
            "files": {name: _sha(data) for name, data in self.inputs.items()},
        }
        schema = self.replies["candidate"]["schema_version"]
        if schema >= 2:
            self.manifest["schema_version"] = schema
        self.raw = json.dumps(self.manifest, indent=2).encode()
        self.pin = _sha(self.raw)
        for name, data in {**self.inputs, "manifest.json": self.raw}.items():
            (self.archive / name).write_bytes(data)

    def _args(self, slot: str = "a", protocol: str = "candidate") -> list[str]:
        return [
            str(self.archive),
            "--pin",
            self.pin,
            "--slot",
            slot,
            "--protocol",
            protocol,
        ]

    def _reply(
        self, protocol: str = "candidate", *, schema: int | None = None
    ) -> dict[str, Any]:
        reports = self.replies if schema is None else self._reports("a", schema)
        return deepcopy(
            dict(
                self.manifest,
                **reports[protocol],
                protocol=protocol,
                manifest_sha256=self.pin,
            )
        )

    def test_module_runs_only_the_private_copy_for_each_protocol(self) -> None:
        for schema, slot, protocol in (
            (1, "a", "candidate"),
            (1, "b", "candidate"),
            (1, "b", "zephyr-v2"),
            (2, "a", "candidate"),
            (2, "b", "candidate"),
            (2, "a", "zephyr-v2"),
            (3, "a", "candidate"),
            (3, "b", "candidate"),
            (3, "a", "zephyr-v2"),
            (3, "b", "zephyr-v2"),
            (4, "a", "candidate"),
            (4, "b", "candidate"),
            (4, "a", "zephyr-v2"),
            (4, "b", "zephyr-v2"),
            (5, "a", "candidate"),
            (5, "b", "candidate"),
            (5, "a", "zephyr-v2"),
            (5, "b", "zephyr-v2"),
            (6, "a", "candidate"),
            (6, "b", "candidate"),
            (6, "a", "zephyr-v2"),
            (6, "b", "zephyr-v2"),
            (7, "a", "candidate"),
            (7, "b", "candidate"),
            (7, "a", "zephyr-v2"),
            (7, "b", "zephyr-v2"),
            (8, "a", "candidate"),
            (8, "b", "zephyr-v2"),
        ):
            with self.subTest(schema=schema, slot=slot, protocol=protocol):
                self._select(schema, slot)
                run = subprocess.run(
                    [
                        sys.executable,
                        "-B",
                        "-m",
                        "tools.rf.candidate_replay",
                        *self._args(slot, protocol),
                    ],
                    cwd=ROOT,
                    check=False,
                    capture_output=True,
                    timeout=15,
                )
                self.assertEqual(run.returncode, 0, run.stderr)
                self.assertEqual(json.loads(run.stdout), self._reply(protocol))
                self.assertEqual(
                    {p.name: p.read_bytes() for p in self.archive.iterdir()},
                    {**self.inputs, "manifest.json": self.raw},
                )
                self.assertFalse((self.archive / "simulator").stat().st_mode & 0o111)

    def test_no_implicit_selection(self) -> None:
        args = self._args()
        with patch.object(subprocess, "run") as run, redirect_stderr(io.StringIO()):
            for index in (1, 3, 5):
                with self.subTest(flag=args[index]), self.assertRaises(SystemExit):
                    replay.main(args[:index] + args[index + 2 :])
            with self.assertRaises(SystemExit):
                replay.main([*args, "--protocol", "zephyr-v2"])
            run.assert_not_called()

    def _refuse_before_execution(self, pin: str) -> None:
        with (
            patch.object(subprocess, "run") as run,
            self.assertRaises((ValueError, OSError)),
        ):
            replay.replay(self.archive, pin=pin, slot="a", protocol="candidate")
        run.assert_not_called()

    def test_every_input_is_checked_before_execution(self) -> None:
        self._refuse_before_execution("auto")
        self._refuse_before_execution(_sha(b"different manifest"))
        for name, original in {**self.inputs, "manifest.json": self.raw}.items():
            with self.subTest(name=name):
                path = self.archive / name
                path.write_bytes(original + b" ")
                self._refuse_before_execution(self.pin)
                path.write_bytes(original)

    def test_even_pinned_manifests_must_match_the_exact_schema(self) -> None:
        files = self.manifest["files"]
        for raw in (
            b'{"files":{},' + self.raw[1:],
            json.dumps(dict(self.manifest, passed=True)).encode(),
            json.dumps(dict(self.manifest, image_sha256="A" * 64)).encode(),
            json.dumps(dict(self.manifest, artifact_sha256=True)).encode(),
            json.dumps(
                dict(self.manifest, files={**files, "../more.py": _sha(b"more")})
            ).encode(),
            json.dumps(
                dict(
                    self.manifest,
                    files={k: v for k, v in files.items() if k != "check.py"},
                )
            ).encode(),
        ):
            pin = _sha(raw)
            (self.archive / "manifest.json").write_bytes(raw)
            self._refuse_before_execution(pin)

    def test_only_supported_integer_versions_can_be_declared_in_manifests(self) -> None:
        for schema in range(1, 9):
            self._select(schema)
            for invalid in (None, False, True, 1, float(schema), str(schema), 9):
                with self.subTest(schema=schema, version=invalid):
                    raw = json.dumps(
                        dict(self.manifest, schema_version=invalid)
                    ).encode()
                    (self.archive / "manifest.json").write_bytes(raw)
                    self._refuse_before_execution(_sha(raw))
            raw = json.dumps(self.manifest | {"slot": "a"}).encode()
            (self.archive / "manifest.json").write_bytes(raw)
            self._refuse_before_execution(_sha(raw))

    def test_unlisted_code_and_linked_inputs_never_run(self) -> None:
        extra = self.archive / "sitecustomize.py"
        extra.write_bytes(b"raise AssertionError")
        self._refuse_before_execution(self.pin)
        extra.unlink()
        script = self.archive / "frozen.py"
        outside = script.rename(self.root / script.name)
        script.symlink_to(outside)
        self._refuse_before_execution(self.pin)
        script.unlink()
        script.hardlink_to(outside)
        self._refuse_before_execution(self.pin)

    def test_external_pin_cannot_replace_the_reviewed_sdk_or_slot(self) -> None:
        for name in (self.wheel, "profile.bin"):
            original = self.inputs[name]
            self.inputs[name] = b"unreviewed" + original
            self._publish()
            self._refuse_before_execution(self.pin)
            self.inputs[name] = original
        self.inputs["profile.bin"] = (
            hashlib.sha256(self.profiles["b"]).digest() + b"opaque"
        )
        self._publish()
        self._refuse_before_execution(self.pin)

    def test_report_schema_binds_sdk_name_and_bytes_before_launch(self) -> None:
        for schema, other in (
            (4, self.current),
            (5, self.legacy),
            (6, self.legacy),
            (7, self.legacy),
        ):
            with self.subTest(schema=schema):
                self._select(schema)
                self.inputs[self.wheel] = other.read_bytes()
                self._publish()
                self._refuse_before_execution(self.pin)
                self.inputs[other.name] = self.inputs.pop(self.wheel)
                (self.archive / self.wheel).unlink()
                self._publish()
                self._refuse_before_execution(self.pin)
                self.inputs.pop(other.name)
                (self.archive / other.name).unlink()

    def test_host_09_wheel_exception_is_exclusive_to_schema_5(self) -> None:
        historical = "489810bdc8cd5ac76ebd3482559f5334ba96e4a899afa47059c60f6e3214b0c0"
        current = _sha(self.current.read_bytes())
        for pin in (
            "b4fa876e3be14c9fbd115c2d6f31bc84c1d99b68fe96cb874efbe8fcada1b85e",
            "3c237471ff9d47181716f8fa412f6b493ed70388f4263ed3cf536366a89bd4fc",
        ):
            with self.subTest(pin=pin):
                self.assertEqual(
                    replay._reviewed_sdk(5, pin), ("nrfix", "0.2.0", historical)
                )
                for schema in (6, 7, 8):
                    self.assertEqual(
                        replay._reviewed_sdk(schema, pin), ("nrfix", "0.2.0", current)
                    )

    def test_schema_6_requires_the_current_nrfix_0_2_0_wheel(self) -> None:
        for schema in (6, 7, 8):
            self._select(schema)
            for versions in (
                {"nrftest": "0.2.0", "pyserial": "3.5"},
                {"nrfix": "0.2.1", "pyserial": "3.5"},
            ):
                self._reject(
                    self._reply() | {"versions": versions}, path="$.versions.nrfix"
                )
            with patch.object(
                replay,
                "pinned_wheel",
                return_value=(self.current, "0.2.1", _sha(self.inputs[self.wheel])),
            ):
                self._refuse_before_execution(self.pin)

    def test_schema_8_checks_the_dk_adapter_and_idle_probe(self) -> None:
        self._select(8)
        for code in (True, 2, 0):
            reply = self._reply()
            reply["idle_probe"][0] = code
            self._reject(reply, path="$.idle_probe[0]")
        for gap in (True, 7.0, 8, 15.0, 23, 31.0, 32, "15"):
            reply = self._reply()
            reply["idle_probe"][3] = gap
            self._reject(reply, path="$.idle_probe[3]")
        for probe in ([], [1, 0, 127, 15, 31, 1]):
            self._reject(self._reply("zephyr-v2") | {"idle_probe": probe}, "zephyr-v2")
        del self.inputs["dk_access.py"]
        (self.archive / "dk_access.py").unlink()
        self._publish()
        self._refuse_before_execution(self.pin)

    def test_schema_8_generation_bound_owners_cover_each_simulated_open(self) -> None:
        self._select(8)
        candidate = self.replies["candidate"]
        candidate["idle_probe"] = [1, 0, 127, 15, 31, 1]
        self._reject(self._reply(), path="$.evidence.owner")

        for name in (
            "evidence",
            "parity",
            "persistence",
            "service_changed",
            "notification_tx",
            "gatt_reset",
        ):
            run = candidate[name]
            run["owner"] = "01000000" + run["owner"][8:]
        # Rebind the four previously checked ticket/status pairs to this synthetic owner.
        exercise = candidate["evidence"]
        first, _, _, last = exercise["cases"]
        exercise["cases"] = replay._candidate(
            exercise,
            {"read-write": first["before_hex"], "read-only": last["before_hex"]},
        )["cases"]
        changed = candidate["service_changed"]
        changed["challenge_hex"] = changed["owner"]
        for row in changed["changes"]:
            row[10] = "0b" + changed["owner"]
        self.inputs["check.py"] = json.dumps(self.replies).encode()
        self._publish()
        self.assertEqual(
            replay.replay(self.archive, pin=self.pin, slot="a", protocol="candidate"),
            self._reply(),
        )
        candidate["idle_probe"] = [1, 0, 127, 31, 31, 1]
        self.inputs["check.py"] = json.dumps(self.replies).encode()
        self._publish()
        self.assertEqual(
            replay.replay(self.archive, pin=self.pin, slot="a", protocol="candidate"),
            self._reply(),
        )
        reply = self._reply()
        reply["parity"]["owner"] = "01000000" + "00" * 12
        self._reject(reply, path="$.parity.owner")
        for name in (
            "parity",
            "persistence",
            "service_changed",
            "notification_tx",
            "gatt_reset",
        ):
            reply = self._reply()
            run = reply[name]
            run["owner"] = "00000001" + run["owner"][8:]
            if name == "service_changed":
                run["challenge_hex"] = run["owner"]
                for row in run["changes"]:
                    row[10] = "0b" + run["owner"]
            self._reject(reply, path=f"$.{name}.owner")

    def test_modern_schemas_require_the_frozen_wire_script(self) -> None:
        for schema in (6, 7, 8):
            self._select(schema)
            del self.inputs["candidate_wire.py"]
            (self.archive / "candidate_wire.py").unlink()
            self._publish()
            self._refuse_before_execution(self.pin)

    def test_truncated_advertisement_fields_fail_before_candidate_execution(
        self,
    ) -> None:
        for schema in (3, 4):
            self._select(schema)
            profile = self.inputs["profile.bin"]
            for size in range(32, 36 + len(_AD_FIELDS["a"])):
                with self.subTest(schema=schema, size=size):
                    self.inputs["profile.bin"] = profile[:size]
                    self._publish()
                    self._refuse_before_execution(self.pin)

    def test_unselected_profile_also_has_to_match_the_wheel_byte_for_byte(self) -> None:
        for slot, data in self.profiles.items():
            (self.root / f"multifunction-rf-v2-{slot}.json").write_bytes(
                data + (b" " if slot == "b" else b"")
            )
        with patch.object(replay, "_PROFILES", self.root):
            self._refuse_before_execution(self.pin)

    def _reject(
        self,
        reply: dict[str, Any] | bytes,
        protocol: str = "candidate",
        *,
        path: str | None = None,
    ) -> None:
        with patch.object(subprocess, "run") as run:
            run.return_value.stdout = (
                reply if isinstance(reply, bytes) else json.dumps(reply).encode()
            )
            with self.assertRaises((TypeError, ValueError)) as refused:
                replay.replay(self.archive, pin=self.pin, slot="a", protocol=protocol)
            run.assert_called_once()
            if path is not None:
                self.assertIn(path, str(refused.exception))

    def test_invalid_output_exit_or_timeout_has_no_success_or_retry(self) -> None:
        raw = json.dumps(self._reply()).encode()
        for data in (raw + raw, b"noise\n" + raw, b'{"schema_version":1,' + raw[1:]):
            self._reject(data)
        for error in (
            subprocess.CalledProcessError(
                1, self._args(), output=raw, stderr=b"private"
            ),
            subprocess.TimeoutExpired(self._args(), 1, stderr=b"private"),
        ):
            with (
                patch.object(subprocess, "run", side_effect=error) as run,
                redirect_stdout(io.StringIO()) as output,
                redirect_stderr(io.StringIO()) as errors,
            ):
                self.assertNotEqual(replay.main(self._args()), 0)
                self.assertEqual(output.getvalue(), "")
                self.assertNotIn("private", errors.getvalue())
                self.assertNotIn(self.pin, errors.getvalue())
                run.assert_called_once()
                self.assertFalse(run.call_args.kwargs["cwd"].exists())

    def test_cli_reports_only_known_field_paths(self) -> None:
        self._select(3)
        invalid = self._reply()
        publications = invalid["parity"]["publications"]
        original = publications[8][4]
        publications[8][4] = "private-value"
        extra = self._reply()
        extra["parity"]["private-field"] = "private-value"
        cycle = self._reply()
        cycle["persistence"]["cycles"][9][7] = "private-value"
        for raw, message in (
            (json.dumps(invalid).encode(), "$.parity.publications[8][4]"),
            (json.dumps(cycle).encode(), "$.persistence.cycles[9][7]"),
            (json.dumps(extra).encode(), "$.parity"),
            (b'{"private-field":1,"private-field":2}', "invalid offline replay JSON"),
        ):
            with (
                self.subTest(message=message),
                patch.object(subprocess, "run") as run,
                redirect_stdout(io.StringIO()) as output,
                redirect_stderr(io.StringIO()) as errors,
            ):
                run.return_value.stdout = raw
                self.assertEqual(replay.main(self._args()), 2)
                self.assertEqual(output.getvalue(), "")
                self.assertIn(message, errors.getvalue())
                self.assertNotIn("private", errors.getvalue())
                self.assertNotIn(original, errors.getvalue())
                self.assertNotIn(self.pin, errors.getvalue())

    def test_protocol_and_identity_cannot_be_substituted(self) -> None:
        self._reject(self._reply("zephyr-v2"))
        for change in (
            {"scope": "rf"},
            {"schema_version": True},
            {"protocol": "zephyr-v2"},
            {"manifest_sha256": _sha(b"other")},
            {"artifact_sha256": _sha(b"another")},
            {"image_sha256": _sha(b"other")},
            {"files": {}},
            {"versions": {"nrftest": "0.2.0"}},
            {"checks": ["interruptions", "exercise"]},
            {"evidence": None},
            {"passed": True},
        ):
            with self.subTest(fields=change.keys()):
                self._reject(self._reply() | change)
        v2 = self._reply("zephyr-v2")
        self._reject(v2 | {"evidence": self._reply()["evidence"]}, "zephyr-v2")
        self._reject(v2 | {"checks": v2["checks"][:-1]}, "zephyr-v2")
        del v2["evidence"]
        self._reject(v2, "zephyr-v2")

    def test_schemas_cannot_be_relabelled_upgraded_or_downgraded(self) -> None:
        schemas = set(range(1, 9))
        for schema in schemas:
            self._select(schema)
            for protocol in ("candidate", "zephyr-v2"):
                with self.subTest(schema=schema, protocol=protocol):
                    current = self._reply(protocol)
                    # Keep the pin, files and protocol but replace the *whole* report shape.
                    for other in schemas - {schema}:
                        self._reject(
                            current | {"schema_version": other},
                            protocol,
                            path="$.schema_version",
                        )
                        changed = self._reply(protocol, schema=other)
                        self._reject(changed, protocol, path="$.schema_version")
                        self._reject(changed | {"schema_version": schema}, protocol)
                    for bad in (True, float(schema), str(schema), 9):
                        self._reject(
                            current | {"schema_version": bad},
                            protocol,
                            path="$.schema_version",
                        )
                    del current["schema_version"]
                    self._reject(current, protocol, path="$.schema_version")

    def test_parity_shape_is_protocol_and_version_specific(self) -> None:
        for protocol in ("candidate", "zephyr-v2"):
            self._reject(self._reply(protocol) | {"parity": None}, protocol)
        self._select(2)
        candidate = self._reply()
        self._reject(candidate | {"checks": ["exercise", "interruptions"]})
        self._reject(candidate | {"parity": None})
        self._reject(candidate | {"checks": ["exercise", "parity", "interruptions"]})
        zephyr = self._reply("zephyr-v2")
        self._reject(zephyr | {"parity": candidate["parity"]}, "zephyr-v2")
        self._reject(zephyr | {"evidence": candidate["evidence"]}, "zephyr-v2")
        self._reject(zephyr | {"checks": [*zephyr["checks"], "parity"]}, "zephyr-v2")
        del candidate["parity"], zephyr["parity"]
        self._reject(candidate)
        self._reject(zephyr, "zephyr-v2")

    def test_persistence_shape_is_protocol_and_version_specific(self) -> None:
        for schema in (1, 2):
            self._select(schema)
            for protocol in ("candidate", "zephyr-v2"):
                self._reject(self._reply(protocol) | {"persistence": None}, protocol)
        self._select(3)
        candidate = self._reply()
        checks = candidate["checks"]
        self._reject(candidate | {"checks": checks[:-1]})
        self._reject(candidate | {"checks": [*checks[:2], "persistence", "parity"]})
        self._reject(candidate | {"persistence": None})
        self._reject(candidate | {"parity": None})
        zephyr = self._reply("zephyr-v2")
        self._reject(zephyr | {"persistence": candidate["persistence"]}, "zephyr-v2")
        self._reject(
            zephyr | {"checks": [*zephyr["checks"], "persistence"]}, "zephyr-v2"
        )
        del candidate["persistence"], zephyr["persistence"]
        self._reject(candidate)
        self._reject(zephyr, "zephyr-v2")

    def test_service_changed_shape_is_protocol_and_version_specific(self) -> None:
        for schema in (1, 2, 3):
            self._select(schema)
            for protocol in ("candidate", "zephyr-v2"):
                self._reject(
                    self._reply(protocol) | {"service_changed": None}, protocol
                )
        self._select(4)
        candidate = self._reply()
        checks = candidate["checks"]
        self._reject(candidate | {"checks": checks[:-1]})
        self._reject(
            candidate | {"checks": [*checks[:-2], "service_changed", "persistence"]}
        )
        self._reject(candidate | {"service_changed": None})
        self._reject(candidate | {"persistence": None})
        zephyr = self._reply("zephyr-v2")
        self._reject(
            zephyr | {"service_changed": candidate["service_changed"]}, "zephyr-v2"
        )
        self._reject(
            zephyr | {"checks": [*zephyr["checks"], "service_changed"]}, "zephyr-v2"
        )
        del candidate["service_changed"], zephyr["service_changed"]
        self._reject(candidate)
        self._reject(zephyr, "zephyr-v2")

    def test_notification_tx_shape_is_protocol_and_version_specific(self) -> None:
        for schema in (1, 2, 3, 4, 5):
            self._select(schema)
            for protocol in ("candidate", "zephyr-v2"):
                self._reject(
                    self._reply(protocol) | {"notification_tx": None}, protocol
                )
        self._select(6)
        candidate = self._reply()
        checks = candidate["checks"]
        self._reject(candidate | {"checks": checks[:-1]}, path="$.checks")
        self._reject(
            candidate
            | {"checks": [*checks[:-2], "notification_tx", "service_changed"]},
            path="$.checks",
        )
        self._reject(candidate | {"notification_tx": None}, path="notification_tx")
        self._reject(candidate | {"service_changed": None}, path="service_changed")
        zephyr = self._reply("zephyr-v2")
        self._reject(
            zephyr | {"notification_tx": candidate["notification_tx"]},
            "zephyr-v2",
            path="$.notification_tx",
        )
        self._reject(
            zephyr | {"checks": [*zephyr["checks"], "notification_tx"]},
            "zephyr-v2",
            path="$.checks",
        )
        del candidate["notification_tx"], zephyr["notification_tx"]
        self._reject(candidate, path="notification_tx")
        self._reject(zephyr, "zephyr-v2", path="$.notification_tx")

    def test_gatt_reset_shape_is_protocol_and_version_specific(self) -> None:
        for schema in range(1, 7):
            self._select(schema)
            for protocol in ("candidate", "zephyr-v2"):
                self._reject(self._reply(protocol) | {"gatt_reset": None}, protocol)
        self._select(7)
        candidate = self._reply()
        checks = candidate["checks"]
        self._reject(candidate | {"checks": checks[:-1]}, path="$.checks")
        self._reject(
            candidate | {"checks": [*checks[:-2], "gatt_reset", "notification_tx"]},
            path="$.checks",
        )
        self._reject(candidate | {"gatt_reset": None}, path="gatt_reset")
        self._reject(candidate | {"notification_tx": None}, path="notification_tx")
        zephyr = self._reply("zephyr-v2")
        self._reject(
            zephyr | {"gatt_reset": candidate["gatt_reset"]},
            "zephyr-v2",
            path="$.gatt_reset",
        )
        self._reject(
            zephyr | {"checks": [*zephyr["checks"], "gatt_reset"]},
            "zephyr-v2",
            path="$.checks",
        )
        del candidate["gatt_reset"], zephyr["gatt_reset"]
        self._reject(candidate, path="gatt_reset")
        self._reject(zephyr, "zephyr-v2", path="$.gatt_reset")

    def test_hello_identity_is_bound_per_run_to_the_image_and_raw_profile(self) -> None:
        for key in ("image_sha256", "profile_sha256"):
            legacy = self._reply()
            legacy["evidence"][key] = self._reply(schema=2)["evidence"][key]
            self._reject(legacy, path="$.evidence")
        for schema in range(2, 9):
            self._select(schema)
            other = self._reports("b", schema)["candidate"]
            all_runs = self._reply()
            for block in (
                "evidence",
                "parity",
                "persistence",
                "service_changed",
                "notification_tx",
                "gatt_reset",
            ):
                if block not in other:
                    continue
                with self.subTest(schema=schema, block=block):
                    self._reject(
                        self._reply() | {block: other[block]},
                        path=f"$.{block}.profile_sha256",
                    )
                    for key, wrong in (
                        ("image_sha256", self.manifest["artifact_sha256"]),
                        ("profile_sha256", self.manifest["files"]["profile.bin"]),
                        ("peer", "010102030405c1"),
                    ):
                        changed = self._reply()
                        changed[block][key] = wrong
                        self._reject(changed, path=f"$.{block}.{key}")
                        del changed[block][key]
                        self._reject(changed, path=f"$.{block}.{key}")
                    all_runs[block]["peer"] = "010102030405c1"
            self._reject(all_runs, path="$.evidence.peer")
        self._reject(self._reply() | {"profile_sha256": _sha(self.profiles["a"])})

    def test_parity_requires_an_independent_run_with_the_same_handles(self) -> None:
        self._select(2)
        reply = self._reply()
        for key in ("boot", "owner"):
            for value in (reply["evidence"][key], "0" * 32, "F" * 32, "ab", 1):
                changed = deepcopy(reply)
                changed["parity"][key] = value
                self._reject(changed)
        for change in (
            {"generation": True},
            {"generation": 2},
            {"extra": False},
            {"handles": reply["evidence"]["handles"] | {"read_write": True}},
            {"handles": reply["evidence"]["handles"] | {"description": 42}},
            {"reads": reply["parity"]["reads"][:1]},
            {"publications": reply["parity"]["publications"][:-1]},
        ):
            changed = deepcopy(reply)
            changed["parity"].update(change)
            self._reject(changed)

    def test_parity_requires_exact_reads_and_ordered_publications(self) -> None:
        self._select(2)
        notification = json.loads(self.profiles["a"])["notification_value_hex"]
        for field, row, column, value in (
            ("reads", 0, 0, True),
            ("reads", 1, 1, 9),
            ("reads", 0, 2, "ff"),
            ("reads", 1, 3, "0bff"),
            ("publications", 0, 2, True),
            ("publications", 0, 4, "1b3412"),
            ("publications", 1, 4, "1b1234" + notification),
            ("publications", 2, 1, 4.0),
            ("publications", 3, 1, 4),
            ("publications", 3, 4, "1b3412" + notification),
            ("publications", 6, 5, notification),
            ("publications", 4, 5, notification),
            ("publications", 5, 3, 3),
            ("publications", 6, 0, 0x1234),
            ("publications", 7, 5, notification),
            ("publications", 8, 0, 0xABCD),
            ("publications", 8, 4, "1b3412" + notification),
        ):
            with self.subTest(field=field, row=row, column=column):
                reply = self._reply()
                reply["parity"][field][row][column] = value
                self._reject(reply, path=f"$.parity.{field}[{row}][{column}]")

    def test_persistence_requires_a_third_run_with_the_same_handles(self) -> None:
        self._select(3)
        reply = self._reply()
        for key in ("boot", "owner"):
            for value in (
                reply["evidence"][key],
                reply["parity"][key],
                "0" * 32,
                "F" * 32,
                "ab",
                1,
            ):
                changed = deepcopy(reply)
                changed["persistence"][key] = value
                self._reject(changed, path=f"persistence.{key}")
        handles = reply["evidence"]["handles"]
        for change in (
            {"generation": True},
            {"generation": 2},
            {"handles": handles | {"read_write": True}},
            {"handles": handles | {"updates_ccc": 42}},
            {"passed": True},
        ):
            changed = deepcopy(reply)
            changed["persistence"].update(change)
            self._reject(changed, path="$.persistence")

    def test_persistence_requires_the_full_pinned_advertisement(self) -> None:
        self._select(3)
        expected = self._reply()["persistence"]["advertisement_hex"]
        for wrong in (
            "01" + _AD_FIELDS["b"].hex(),
            "00" + expected[2:],
            expected[2:],
            expected[:10],
            expected[:-2] + "ff",
            expected + "00",
            expected.upper(),
        ):
            changed = self._reply()
            changed["persistence"]["advertisement_hex"] = wrong
            self._reject(changed, path="$.persistence.advertisement_hex")

    def test_persistence_requires_ten_ordered_write_reconnect_read_cycles(self) -> None:
        self._select(3)
        cycles = self._reply()["persistence"]["cycles"]
        for wrong in (
            cycles[:-1],
            [*cycles, cycles[-1]],
            [cycles[1], cycles[0], *cycles[2:]],
            [*cycles[:-1], cycles[-1][:-1]],
        ):
            changed = self._reply()
            changed["persistence"]["cycles"] = wrong
            self._reject(changed, path="$.persistence.cycles")
        for row, column, value in (
            (0, 0, True),
            (4, 0, 4),
            (9, 1, 12),
            (8, 2, 8),
            (0, 2, 1.0),
            (1, 3, 1),
            (2, 4, -1),
            (3, 4, False),
            (4, 5, "5004"),
            (9, 5, "500A"),
            (5, 6, "0100"),
            (6, 7, "0b5006"),
            (7, 7, "5008"),
        ):
            with self.subTest(row=row, column=column):
                changed = self._reply()
                changed["persistence"]["cycles"][row][column] = value
                self._reject(changed, path=f"$.persistence.cycles[{row}][{column}]")
        changed = self._reply()
        changed["persistence"]["cycles"][9][5:] = ["5010", "0000", "0b5010"]
        self._reject(changed, path="$.persistence.cycles[9][5]")

    def test_persistence_closes_only_after_the_eleventh_successful_resume(self) -> None:
        self._select(3)
        for index, value in (
            (0, 12),
            (1, True),
            (2, True),
            (2, 0),
            (3, 10),
            (4, 1),
            (5, -1),
        ):
            with self.subTest(index=index, value=value):
                changed = self._reply()
                changed["persistence"]["closed"][index] = value
                self._reject(changed, path=f"$.persistence.closed[{index}]")

    def test_service_changed_requires_a_fourth_independent_run(self) -> None:
        self._select(4)
        reply = self._reply()
        for key in ("boot", "owner"):
            for prior in ("evidence", "parity", "persistence"):
                with self.subTest(key=key, prior=prior):
                    changed = self._reply()
                    changed["service_changed"][key] = reply[prior][key]
                    self._reject(
                        changed, path=f"service_changed.{key} reused {prior}.{key}"
                    )
            for value in ("0" * 32, "F" * 32, "ab", 1):
                changed = self._reply()
                changed["service_changed"][key] = value
                self._reject(changed, path=f"service_changed.{key}")
        handles = reply["evidence"]["handles"]
        for change in (
            {"generation": True},
            {"generation": 2},
            {"handles": handles | {"description": 42}},
            {"passed": True},
        ):
            changed = self._reply()
            changed["service_changed"].update(change)
            self._reject(changed, path="$.service_changed")

    def test_service_changed_pins_both_tables_and_the_original_challenge(self) -> None:
        self._select(4)
        for wrong in ([7, 9, 24], [8, 10, 24], [8, 9, 25], [8.0, 9, 24], [8, 9]):
            changed = self._reply()
            changed["service_changed"]["sc"] = wrong
            self._reject(changed, path="$.service_changed.sc")
        changed = self._reply()
        other = changed["persistence"]["owner"]
        changed["service_changed"]["challenge_hex"] = other
        for row in changed["service_changed"]["changes"]:
            row[10] = "0b" + other
        self._reject(changed, path="$.service_changed.challenge_hex")

    def test_service_changed_requires_exact_add_then_remove_observations(self) -> None:
        self._select(4)
        add, remove = self._reply()["service_changed"]["changes"]
        for wrong in ([add], [add, remove, add], [remove, add], [add, remove[:-1]]):
            changed = self._reply()
            changed["service_changed"]["changes"] = wrong
            self._reject(changed, path="$.service_changed.changes")
        for row, column, value in (
            (0, 0, 1),
            (1, 0, 0),
            (0, 1, 3.0),
            (1, 1, 3),
            (0, 2, 4),
            (1, 3, 3),
            (0, 4, "1d09001800ffff"),
            (1, 4, "1d08001800"),
            (0, 5, add[5][:-2] + "00"),
            (1, 5, "0110180001"),
            (0, 6, add[6][2:]),
            (1, 6, "010a18000a"),
            (0, 7, "0000"),
            (1, 8, "0200"),
            (0, 9, "0100"),
            (0, 10, add[10][2:]),
            (1, 10, "0b" + self._reply()["evidence"]["owner"]),
        ):
            with self.subTest(row=row, column=column):
                changed = self._reply()
                changed["service_changed"]["changes"][row][column] = value
                self._reject(
                    changed, path=f"$.service_changed.changes[{row}][{column}]"
                )

    def test_notification_tx_requires_a_fifth_independent_run(self) -> None:
        self._select(6)
        for key in ("boot", "owner"):
            for prior in ("evidence", "parity", "persistence", "service_changed"):
                with self.subTest(key=key, prior=prior):
                    changed = self._reply()
                    changed["notification_tx"][key] = changed[prior][key]
                    self._reject(
                        changed, path=f"notification_tx.{key} reused {prior}.{key}"
                    )
            for value in ("0" * 32, "F" * 32, "ab", 1):
                changed = self._reply()
                changed["notification_tx"][key] = value
                self._reject(changed, path=f"notification_tx.{key}")
        handles = self._reply()["evidence"]["handles"]
        for change in (
            {"generation": True},
            {"generation": 2},
            {"handles": handles | {"updates": 42}},
            {"handles": handles | {"read_write": True}},
            {"passed": True},
        ):
            changed = self._reply()
            changed["notification_tx"].update(change)
            self._reject(changed, path="$.notification_tx")
        for key in ("records", "summary"):
            changed = self._reply()
            del changed["notification_tx"][key]
            self._reject(changed, path=f"$.notification_tx.{key}")

    def test_notification_tx_requires_the_ordered_ring_tail(self) -> None:
        self._select(6)
        rows = self._reply()["notification_tx"]["records"]
        for wrong in (
            rows[1:],
            [rows[0], *rows],
            [rows[1], rows[0], *rows[2:]],
            [rows[0], rows[0], *rows[2:]],
            [*rows[:-1], rows[-1][:-1]],
        ):
            changed = self._reply()
            changed["notification_tx"]["records"] = wrong
            self._reject(changed, path="$.notification_tx.records")
        for row, column, wrong in (
            (0, 0, 1),
            (0, 0, 5.0),
            (1, 1, 7),
            (2, 2, 0xABCD),
            (3, 3, True),
            (3, 3, 0),
            (4, 4, "4e09"),
            (5, 4, rows[5][4].upper()),
            (5, 5, "1b1234" + rows[5][4]),
            (6, 5, rows[5][5]),
            (0, 6, 1),
            (6, 6, 11),
            (0, 7, 1),
            (6, 7, 1),
            (6, 7, False),
            (6, 7, True),
            (0, 8, 0),
            (0, 8, 99.0),
            (0, 8, None),
            (1, 8, 99),
            (1, 8, False),
            (6, 8, None),
            (7, 3, False),
            (7, 3, 1),
            (7, 4, rows[6][4]),
            (7, 5, None),
            (7, 6, 11),
            (7, 7, 1),
            (7, 8, 0),
        ):
            with self.subTest(row=row, column=column, wrong=wrong):
                changed = self._reply()
                changed["notification_tx"]["records"][row][column] = wrong
                self._reject(
                    changed, path=f"$.notification_tx.records[{row}][{column}]"
                )

    def test_notification_tx_refuses_a_send_after_ccc_disable(self) -> None:
        self._select(6)
        changed = self._reply()
        last = changed["notification_tx"]["records"][-1]
        last[5:] = ["1b3412" + last[4], 11, 0, 0]
        self._reject(changed, path="$.notification_tx.records[7][5]")

    def test_notification_tx_separates_api_callbacks_and_hci_completions(self) -> None:
        self._select(6)
        for key, wrong in (
            ("api_ok", 0),
            ("submit_ok", 10),
            ("tx_ok", 10),
            ("controller_completed", 0),
            ("controller_completed", 1),  # Only the delayed completion.
            ("controller_completed", 7),  # Only completions in the retained tail.
        ):
            with self.subTest(key=key, wrong=wrong):
                changed = self._reply()
                changed["notification_tx"]["summary"][key] = wrong
                self._reject(changed, path=f"$.notification_tx.summary.{key}")

    def test_notification_tx_requires_exact_integer_totals_and_ring_state(self) -> None:
        self._select(6)
        summary = self._reply()["notification_tx"]["summary"]
        for key, total in summary.items():
            for wrong in (total + 1, float(total)):
                with self.subTest(key=key, wrong=wrong):
                    changed = self._reply()
                    changed["notification_tx"]["summary"][key] = wrong
                    self._reject(changed, path=f"$.notification_tx.summary.{key}")
        changed = self._reply()
        changed["notification_tx"]["summary"]["passed"] = True
        self._reject(changed, path="$.notification_tx.summary")
        for key in ("evictions", "controller_completed"):
            changed = self._reply()
            del changed["notification_tx"]["summary"][key]
            self._reject(changed, path=f"$.notification_tx.summary.{key}")

    def test_gatt_reset_requires_a_sixth_independent_run(self) -> None:
        self._select(7)
        reply = self._reply()
        for key in ("boot", "owner"):
            for prior in ("evidence", *reply["checks"][2:-1]):
                with self.subTest(key=key, prior=prior):
                    changed = self._reply()
                    changed["gatt_reset"][key] = changed[prior][key]
                    self._reject(changed, path=f"gatt_reset.{key} reused {prior}.{key}")
            for value in ("0" * 32, "F" * 32, "ab", 1):
                changed = self._reply()
                changed["gatt_reset"][key] = value
                self._reject(changed, path=f"gatt_reset.{key}")
        for key in reply["gatt_reset"]:
            changed = self._reply()
            del changed["gatt_reset"][key]
            self._reject(changed, path=f"gatt_reset.{key}")
        handles = reply["evidence"]["handles"]
        for change in (
            {"generation": True},
            {"generation": 2},
            {"handles": handles | {"read_write": True}},
            {"handles": handles | {"write_only": 42}},
            {"passed": True},
        ):
            changed = self._reply()
            changed["gatt_reset"].update(change)
            self._reject(changed, path="$.gatt_reset")

    def test_gatt_reset_requires_ten_ordered_clear_and_restore_cycles(self) -> None:
        self._select(7)
        cycles = self._reply()["gatt_reset"]["cycles"]
        for wrong in (
            cycles[:-1],
            [*cycles, cycles[-1]],
            [cycles[1], cycles[0], *cycles[2:]],
            [*cycles[:-1], cycles[-1][:-1]],
        ):
            changed = self._reply()
            changed["gatt_reset"]["cycles"] = wrong
            self._reject(changed, path="$.gatt_reset.cycles")
        for row, column, value in (
            (0, 0, 2.0),
            (1, 0, 3),
            (2, 1, 6),
            (3, 2, 22),
            (4, 3, 29),
            (5, 4, 36),
            (6, 5, 0),
            (6, 5, 23),
            (7, 6, 9),
            (8, 7, 8),
            (0, 7, True),
            (1, 8, True),
            (2, 8, 0),
            (3, 9, False),
            (4, 9, 1),
            (0, 10, "5001"),
            (9, 10, "5209"),
            (9, 10, "520A"),
        ):
            with self.subTest(row=row, column=column, value=value):
                changed = self._reply()
                changed["gatt_reset"]["cycles"][row][column] = value
                self._reject(changed, path=f"$.gatt_reset.cycles[{row}][{column}]")

    def test_gatt_reset_requires_one_exact_restored_baseline(self) -> None:
        self._select(7)
        for key, wrong in (
            ("read_write", "520a"),
            ("updates", "ef"),
            ("indications", "01"),
            ("read_only", "00"),
            ("description", "00"),
            ("updates_ccc", "0100"),
            ("indications_ccc", "0200"),
            ("service_changed_ccc", "0200"),
            ("write_only_pdu", "010a001d02"),
            ("removed_service_pdu", "010a18000a"),
        ):
            with self.subTest(key=key):
                changed = self._reply()
                baseline = changed["gatt_reset"]["baseline"]
                baseline[key] = wrong
                self._reject(changed, path=f"$.gatt_reset.baseline.{key}")
                del baseline[key]
                self._reject(changed, path=f"$.gatt_reset.baseline.{key}")
        baseline = self._reply()["gatt_reset"]["baseline"]
        for wrong in (baseline | {"extra": True}, [baseline] * 10):
            changed = self._reply()
            changed["gatt_reset"]["baseline"] = wrong
            self._reject(changed, path="$.gatt_reset.baseline")
        changed = self._reply()
        for block in ("evidence", *changed["checks"][2:]):
            changed[block]["handles"]["write_only"] = 0xBEEF
        self._reject(changed, path="$.gatt_reset.baseline.write_only_pdu")

    def test_gatt_reset_closes_after_the_eleventh_resume(self) -> None:
        self._select(7)
        for index, wrong in enumerate([22, True, 0, 10, False, 1]):
            changed = self._reply()
            changed["gatt_reset"]["closed"][index] = wrong
            self._reject(changed, path=f"$.gatt_reset.closed[{index}]")

    def test_receipts_bind_session_handle_and_operation_in_all_schemas(self) -> None:
        for schema in range(1, 9):
            self._select(schema)
            for key in ("boot", "owner"):
                reply = self._reply()
                reply["evidence"][key] = "ab" * 16
                self._reject(reply, path="$.evidence.cases[0].ticket_sha256")
            reply = self._reply()
            reply["evidence"]["peer"] = "010102030405c1"
            self._reject(reply, path="$.evidence.peer")
            reply = self._reply()
            reply["evidence"]["handles"]["read_only"] = 42
            reply["evidence"]["cases"][3]["handle"] = 42
            for block in (
                "parity",
                "persistence",
                "service_changed",
                "notification_tx",
                "gatt_reset",
            ):
                if block in reply:
                    reply[block]["handles"]["read_only"] = 42
            self._reject(reply, path="$.evidence.cases[3].ticket_sha256")
            for key in ("ticket_sha256", "status_sha256"):
                with self.subTest(schema=schema, key=key):
                    reply = self._reply()
                    cases = reply["evidence"]["cases"]
                    cases[-1][key] = cases[0][key]
                    self._reject(reply, path=f"$.evidence.cases[3].{key}")
                    reply = self._reply()
                    first, second = reply["evidence"]["cases"][1:3]
                    first[key], second[key] = second[key], first[key]
                    self._reject(reply, path=f"$.evidence.cases[1].{key}")
                    reply = self._reply()
                    reply["evidence"]["cases"][2][key] = _sha(b"different receipt")
                    self._reject(reply, path=f"$.evidence.cases[2].{key}")

    def test_candidate_session_and_handles_are_strict(self) -> None:
        for change in (
            {"boot": "X" * 32},
            {"boot": "0" * 32},
            {"owner": "0" * 32},
            {"peer": "ff" + "11" * 6},
            {"owner": ""},
            {"peer": "00"},
            {"generation": True},
            {"closed_generation": 2.0},
            {"advertising": 0},
            {"cases": []},
            {"extra": False},
        ):
            reply = self._reply()
            reply["evidence"].update(change)
            self._reject(reply)
        for value in (0, 65536, True, 1.0, 7):
            reply = self._reply()
            reply["evidence"]["handles"]["read_write"] = value
            self._reject(reply)

    def test_no_false_rejection_without_the_exact_application_observations(
        self,
    ) -> None:
        for index, change in (
            (0, {"before_hex": "ff", "after_hex": "ff"}),
            (1, {"requested_hex": "0000"}),
            (2, {"before_hex": "0000", "after_hex": "0000"}),
            (3, {"before_hex": "", "after_hex": ""}),
            (0, {"sequence": True}),
            (0, {"handle": True}),
            (1, {"handle": 13}),
            (2, {"operation": "write"}),
            (3, {"att_error": 14.0}),
            (0, {"after_hex": "616263"}),
            (1, {"winner": "timeout"}),
            (2, {"outcome": "expired"}),
            (3, {"callback": 0}),
            (0, {"committed": True}),
            (1, {"tx_completed": False}),
            (2, {"ready": 1}),
            (3, {"ticket_sha256": "F" * 64}),
            (0, {"status_sha256": None}),
            (2, {"passed": True}),
        ):
            with self.subTest(index=index, fields=change.keys()):
                reply = self._reply()
                reply["evidence"]["cases"][index].update(change)
                self._reject(reply)
