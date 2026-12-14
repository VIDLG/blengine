"""Hardware-free checks of the pinned runtime against a configured nrftest checkout."""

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

from tests.peripherals.nrftest_fixture import direct_fixture, resource_lease
from tests.peripherals.nrftest_fixture.fixture_contract import load_contract
from tests.peripherals.nrftest_fixture.fixture_session import load_session_profile
from tests.peripherals.nrftest_fixture.profile import (
    PERMISSION_READ,
    PERMISSION_WRITE,
    PROPERTY_BITS,
)

from tools import local_config


class FixtureInteropTests(unittest.TestCase):
    def setUp(self) -> None:
        configured = local_config.resolve_local_value(
            "toolchains", "nrftest_root", "BLENG_NRFTEST_ROOT", None
        ).value
        if configured is None:
            self.skipTest("cross-repo tests require a configured nrftest checkout")
        self.root = Path(configured).expanduser().resolve()

    def test_exported_fixture_runtime_matches_checkout(self) -> None:
        runtime = Path(__file__).absolute().parents[2] / "nrftest-fixture.zip"
        for module in (resource_lease, direct_fixture):
            self.assertTrue(Path(module.__file__).is_relative_to(runtime))
        result = subprocess.run(
            [
                sys.executable,
                "-m",
                "tools.export_fixture_runtime",
                "--check",
                "--output",
                str(runtime),
            ],
            cwd=self.root,
            text=True,
            capture_output=True,
            timeout=15,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_frozen_profiles_agree_with_the_firmware_builders_interpretation(
        self,
    ) -> None:
        firmware = Path(__file__).parents[1] / "firmware"
        for slot in ("a", "b"):
            name = f"multifunction-rf-v2-{slot}.json"
            declaration = self.root / "host/nrftest_fixture/firmware/images" / name
            source = firmware / "profiles" / name
            with self.subTest(slot=slot):
                result = json.loads(
                    subprocess.check_output(
                        [
                            sys.executable,
                            "-m",
                            "tools.profile_check",
                            "--profile",
                            str(source),
                            "--image-declaration",
                            str(declaration),
                        ],
                        cwd=self.root,
                        text=True,
                        timeout=15,
                    )
                )

                plan = load_session_profile(
                    load_contract(firmware / "contracts" / name), source
                )
                self.assertEqual(
                    result["source_sha256"],
                    hashlib.sha256(source.read_bytes()).hexdigest(),
                )
                self.assertEqual(
                    result["image_declaration"], json.loads(declaration.read_bytes())
                )
                self.assertEqual(result["profile_id"], plan.profile_id)
                self.assertEqual(
                    result["advertising"],
                    {
                        "local_name": plan.local_name,
                        "require_local_name": plan.require_local_name,
                        "service_uuids": [plan.service_uuid],
                    },
                )
                self.assertEqual(result["root_service_uuid"], plan.service_uuid)
                self.assertEqual(
                    result["notification_value_hex"], plan.notification_value.hex()
                )
                signature = result["semantic_signature"]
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
from host.nrftest_fixture.resource_lease import canonical_identity, resource_from_usb, ResourceLeaseError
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
                cwd=self.root,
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

    def test_cli_and_exported_leases_exclude_usb_aliases_in_both_directions(
        self,
    ) -> None:
        home = self.enterContext(tempfile.TemporaryDirectory())
        # The CLI derives its namespace at import time. Relocate the already
        # imported ZIP module under the same temporary home.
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
            owner = resource_lease.DeviceLease(kind, usb_serial, purpose="ZIP owner")
            command = [
                sys.executable,
                "-m",
                "host.nrftest.resource_lease",
                "--kind",
                kind,
                "--serial",
                alias,
                "--purpose",
                "CLI owner",
            ]
            with self.subTest(kind=kind, holder="ZIP"), owner:
                conflict = subprocess.run(
                    command,
                    cwd=self.root,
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
                            cwd=self.root,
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
                            # communicate closes stdin, delivering EOF on normal exit.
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


class ResourceLeaseConfigurationTests(unittest.TestCase):
    def test_missing_configuration_skips_cross_repo_tests_without_subprocesses(
        self,
    ) -> None:
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(FixtureInteropTests)
        result = unittest.TestResult()
        with (
            patch.object(
                local_config,
                "resolve_local_value",
                return_value=local_config.ConfiguredValue(None, "unset"),
            ),
            patch.object(subprocess, "Popen") as popen,
        ):
            suite.run(result)
        self.assertTrue(result.wasSuccessful())
        self.assertGreater(result.testsRun, 0)
        self.assertEqual(len(result.skipped), result.testsRun)
        self.assertTrue(
            all("configured nrftest checkout" in reason for _, reason in result.skipped)
        )
        popen.assert_not_called()


if __name__ == "__main__":
    unittest.main()
