"""Verify installed nrftest package interop, profile agreement, and cross-process leases."""

from __future__ import annotations

import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest.mock import patch

from nrftest import resource_lease
from nrftest.fixture import direct as direct_fixture
from nrftest.fixture.contract import load_contract
from nrftest.fixture.session import load_session_profile
from nrftest.profile import PERMISSION_READ, PERMISSION_WRITE, PROPERTY_BITS
from nrftest.profile_schema import PeripheralProfile
from nrftest.resources import contract_path, image_path, profile_path


class FixtureInteropTests(unittest.TestCase):
    def test_installed_nrftest_package_provides_fixture_runtime_and_declarations(
        self,
    ) -> None:
        for module in (resource_lease, direct_fixture):
            self.assertIsNotNone(module.__file__)
            self.assertTrue(Path(str(module.__file__)).is_file())
        for helper in (profile_path, image_path, contract_path):
            for slot in ("a", "b"):
                entry = helper(f"multifunction-rf-v2-{slot}")
                self.assertTrue(
                    entry.is_file(), f"missing bundled declaration: {entry}"
                )

    def test_frozen_profiles_agree_with_nrftest_profile_schema(self) -> None:
        firmware = Path(__file__).parents[1] / "firmware"
        for slot in ("a", "b"):
            name = f"multifunction-rf-v2-{slot}.json"
            source = firmware / "profiles" / name
            bundled_profile = profile_path(name)
            with self.subTest(slot=slot):
                self.assertEqual(
                    hashlib.sha256(source.read_bytes()).hexdigest(),
                    hashlib.sha256(bundled_profile.read_bytes()).hexdigest(),
                )
                parsed = PeripheralProfile.load(source)
                plan = load_session_profile(
                    load_contract(firmware / "contracts" / name), source
                )
                self.assertEqual(parsed.profile_id, plan.profile_id)
                self.assertEqual(parsed.local_name, plan.local_name)
                self.assertEqual(parsed.require_local_name, plan.require_local_name)
                self.assertEqual(parsed.service.uuid, plan.service_uuid)
                self.assertEqual(parsed.notification_value, plan.notification_value)
                signature = parsed.semantic_signature()
                for key, field, data in (
                    ("manufacturer_data", "company_id", plan.manufacturer_data),
                    ("service_data", "uuid", plan.service_data),
                ):
                    if data is None:
                        self.assertNotIn(key, signature)
                    else:
                        self.assertEqual(
                            signature[key],
                            {field: data[0], "payload_hex": data[1].hex()},
                        )
                for item, ch in zip(
                    signature["characteristics"], plan.characteristics, strict=True
                ):
                    self.assertEqual(item["role"], ch.role)
                    self.assertEqual(item["uuid"], ch.uuid)
                    self.assertEqual(item["initial_value_hex"], ch.initial_value.hex())
                    self.assertEqual(
                        item["properties"],
                        sorted(
                            key
                            for key, bit in PROPERTY_BITS.items()
                            if ch.properties & bit
                        ),
                    )
                    for entry, desc in zip(
                        item.get("descriptors", ()), ch.descriptors, strict=True
                    ):
                        self.assertEqual(entry["uuid"], desc.uuid)
                        self.assertEqual(
                            entry["initial_value_hex"], desc.initial_value.hex()
                        )
                        permissions = {
                            "read": PERMISSION_READ,
                            "write": PERMISSION_WRITE,
                        }
                        self.assertEqual(
                            entry["properties"],
                            sorted(
                                key
                                for key, bit in permissions.items()
                                if desc.permissions & bit
                            ),
                        )

    def test_port_identity_matches_the_broker_for_aliases_and_rejections(self) -> None:
        devices = [
            (0x1366, 0x1061, "00123"),
            (0x1366, 0x1061, "0"),
            (0x1366, 0x1061, "１２"),
            (0x1366, 0x1061, " 12"),
            (0x2FE3, 0x0004, "device-a"),
            (0x2FE3, 0x0004, "device a"),
            (0x2FE3, 0x0004, None),
            (0x1366, 0, "123"),
        ]
        script = """
import json, sys
from nrftest.resource_lease import canonical_identity, resource_from_usb, ResourceLeaseError
results = []
for row in json.load(sys.stdin):
    try:
        results.append(canonical_identity(*resource_from_usb(*row)))
    except ResourceLeaseError:
        results.append(None)
print(json.dumps(results))
"""
        expected = json.loads(
            subprocess.check_output(
                [sys.executable, "-c", script],
                input=json.dumps(devices),
                text=True,
                timeout=10,
            )
        )
        for device, identity in zip(devices, expected, strict=True):
            with self.subTest(device=device):
                if identity is None:
                    with self.assertRaises(resource_lease.ResourceLeaseError):
                        resource_lease.usb_identity(*device)
                else:
                    self.assertEqual(resource_lease.usb_identity(*device), identity)

    def test_cli_and_inprocess_leases_exclude_usb_aliases_in_both_directions(
        self,
    ) -> None:
        home = self.enterContext(tempfile.TemporaryDirectory())
        relative = resource_lease.RESOURCE_LOCK_ROOT.relative_to(Path.home())
        self.enterContext(
            patch.object(resource_lease, "RESOURCE_LOCK_ROOT", Path(home) / relative)
        )
        env = {**os.environ, "HOME": home, "USERPROFILE": home}
        for vid, pid, serial, alias, other in (
            (0x1366, 0x1061, "000123", "123", "456"),
            (0x2FE3, 0x0004, "test-dongle", "TEST-DONGLE", "other-dongle"),
        ):
            kind, usb_serial = resource_lease.resource_from_usb(vid, pid, serial)
            owner = resource_lease.DeviceLease(kind, usb_serial, purpose="SDK owner")
            command = [
                sys.executable,
                "-m",
                "nrftest.resource_lease",
                "--kind",
                kind,
                "--serial",
                alias,
                "--purpose",
                "CLI owner",
            ]
            with self.subTest(kind=kind, holder="SDK"), owner:
                conflict = subprocess.run(
                    command,
                    env=env,
                    input="",
                    capture_output=True,
                    text=True,
                    timeout=10,
                    check=False,
                )
                self.assertEqual(conflict.returncode, 2, conflict.stderr)
                self.assertIn(
                    f"physical fixture {owner.identity} is busy", conflict.stderr
                )
                owner.require(kind, alias)

            for shutdown in ("eof", "kill"):
                with self.subTest(kind=kind, holder="CLI", shutdown=shutdown):
                    with (
                        subprocess.Popen(
                            command,
                            env=env,
                            stdin=subprocess.PIPE,
                            stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE,
                            text=True,
                        ) as child,
                        ThreadPoolExecutor(max_workers=1) as reader,
                    ):
                        try:
                            assert child.stdout is not None
                            ready = reader.submit(child.stdout.readline).result(
                                timeout=10
                            )
                            self.assertEqual(
                                json.loads(ready),
                                {"resource_lease": "held", "identity": owner.identity},
                            )
                            with (
                                self.assertRaisesRegex(
                                    resource_lease.ResourceLeaseError, "busy"
                                ),
                                owner,
                            ):
                                self.fail("the CLI already owns this USB alias")
                            with resource_lease.DeviceLease(
                                kind, other, purpose="distinct"
                            ):
                                self.assertIsNone(child.poll())
                            if shutdown == "kill":
                                child.kill()
                            _, stderr = child.communicate(timeout=10)
                            if shutdown == "eof":
                                self.assertEqual(child.returncode, 0, stderr)
                            else:
                                self.assertNotEqual(child.returncode, 0)
                        finally:
                            if child.poll() is None:
                                child.kill()
                    with owner:
                        owner.require(kind, alias)


if __name__ == "__main__":
    unittest.main()
