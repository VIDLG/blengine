"""Scene targets are derived from the fixture profile, never declared by a scene."""

from __future__ import annotations

import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from tests.peripherals.nrftest_fixture import fixture_session
from tests.peripherals.nrftest_fixture.fixture_contract import load_contract
from tests.peripherals.nrftest_fixture.profile import PROPERTY_BITS

from tools.rf.evidence import DESCRIPTOR_IO_SCENE, IO_SCENE, LINK_FACTS_SCENE
from tools.rf.targets import (
    LARGE_MTU_PAYLOAD,
    advertising_manufacturer_data,
    advertising_service_data,
    derive_scene_targets,
    io_target,
    read_only_target,
    read_write_target,
    subscription_target,
)

ROOT = Path(__file__).resolve().parents[3]
PROFILE = (
    ROOT / "tests/peripherals/nrf52840/firmware/profiles/multifunction-rf-v2-a.json"
)
CONTRACT = (
    ROOT / "tests/peripherals/nrf52840/firmware/contracts/multifunction-rf-v2-a.json"
)


class SceneTargetTests(unittest.TestCase):
    def setUp(self) -> None:
        # The derivations are pure profile reads, so the plan is the two inputs they use:
        # a parsed contract and the exact profile bytes frozen for this session.
        self.plan = SimpleNamespace(
            contract=load_contract(CONTRACT), profile_path=PROFILE
        )

    def test_subscription_target_reports_the_profile_mode_and_value(self) -> None:
        uuid, mode, value = subscription_target(self.plan, "updates")
        self.assertRegex(uuid, r"^[0-9a-f-]{36}$")
        self.assertIn(mode, {"notification", "indication"})
        self.assertRegex(value, r"^[0-9a-f]+$")

    def test_subscription_target_refuses_an_unknown_role(self) -> None:
        with self.assertRaisesRegex(ValueError, "no 'absent' role"):
            subscription_target(self.plan, "absent")

    def test_descriptor_io_uses_the_updates_cud_on_both_fixtures(self) -> None:
        for label in ("A", "B"):
            with self.subTest(fixture=label):
                filename = f"multifunction-rf-v2-{label.lower()}.json"
                plan = SimpleNamespace(
                    contract=load_contract(CONTRACT.with_name(filename)),
                    profile_path=PROFILE.with_name(filename),
                )
                subscription, gatt, _, local_name = derive_scene_targets(
                    plan, DESCRIPTOR_IO_SCENE
                )
                self.assertEqual(local_name, f"RF-Test-{label}")
                updates, mode, value = subscription_target(plan, "updates")
                self.assertEqual(
                    subscription, {"uuid": updates, "mode": mode, "value": value}
                )
                self.assertEqual(
                    gatt,
                    {
                        "uuid": updates,
                        "cud_uuid": "00002901-0000-1000-8000-00805f9b34fb",
                        "cud_initial_hex": b"Events".hex(),
                        "cud_write": "Changed",
                    },
                )
                self.assertEqual(read_only_target(plan, "read-only")[1], b"READ_1")

    def test_io_write_changes_the_provisioned_value_and_preserves_its_length(
        self,
    ) -> None:
        uuid, provisioned = read_write_target(self.plan, "read-write")
        self.assertRegex(uuid, r"^[0-9a-f-]{36}$")
        self.assertTrue(provisioned)

        # The read-back is only proof if the bytes changed, and the length is the fixture's
        # decision: a write longer than the stored value is refused by the tester.
        payload_uuid, payload = io_target(self.plan, "read-write")
        self.assertEqual(uuid, payload_uuid)
        self.assertNotEqual(payload, provisioned)
        self.assertEqual(len(payload), len(provisioned))
        self.assertTrue(payload.decode("ascii").isprintable())

    def test_io_scene_derives_distinct_with_and_without_response_payloads(self) -> None:
        _, gatt, _, _ = derive_scene_targets(self.plan, IO_SCENE)
        self.assertIsNotNone(gatt)
        assert gatt is not None
        self.assertIn("write", gatt)
        self.assertIn("write_no_response", gatt)
        self.assertNotEqual(gatt["write"], gatt["write_no_response"])
        self.assertEqual(len(gatt["write"]), len(gatt["write_no_response"]))

    def test_read_write_target_rejects_a_role_that_is_not_writable(self) -> None:
        plan = SimpleNamespace(contract=load_contract(CONTRACT), profile_path=PROFILE)
        profile = fixture_session.load_session_profile(plan.contract, plan.profile_path)
        notify = next(
            item for item in profile.characteristics if item.role == "indications"
        )
        self.assertFalse(
            notify.properties
            & (PROPERTY_BITS["write"] | PROPERTY_BITS["write_without_response"])
        )
        with self.assertRaisesRegex(ValueError, "not writable"):
            read_write_target(plan, "indications")

    def test_advertising_manufacturer_and_service_data_match_live_profiles(
        self,
    ) -> None:
        self.assertEqual(advertising_manufacturer_data(self.plan), (89, b"\xb1\xeb"))
        self.assertEqual(advertising_service_data(self.plan), ("fe00", b"\xb1\xeb"))
        profile_b = (
            ROOT
            / "tests/peripherals/nrf52840/firmware/profiles/multifunction-rf-v2-b.json"
        )
        contract_b = (
            ROOT
            / "tests/peripherals/nrf52840/firmware/contracts/multifunction-rf-v2-b.json"
        )
        plan_b = SimpleNamespace(
            contract=load_contract(contract_b), profile_path=profile_b
        )
        self.assertEqual(advertising_manufacturer_data(plan_b), (89, b"\xb2\xeb"))

    def test_link_facts_derives_large_mtu_write_payload_above_20_bytes(self) -> None:
        _, gatt, _, _ = derive_scene_targets(self.plan, LINK_FACTS_SCENE)
        self.assertIsNotNone(gatt)
        assert gatt is not None
        self.assertEqual(gatt["write"], LARGE_MTU_PAYLOAD)
        self.assertGreater(len(gatt["write"].encode("utf-8")), 20)


class SceneTargetFailureTests(unittest.TestCase):
    """A profile that cannot serve the scene is a profile defect, not something to guess."""

    def test_provisioned_value_longer_than_the_write_input_is_refused(self) -> None:
        plan = SimpleNamespace(contract=load_contract(CONTRACT), profile_path=PROFILE)
        with (
            patch(
                "tools.rf.targets.read_write_target",
                return_value=("uuid", b"x" * 17),
            ),
            self.assertRaisesRegex(ValueError, "bounded to 16 bytes"),
        ):
            io_target(plan, "read-write")


if __name__ == "__main__":
    unittest.main()
