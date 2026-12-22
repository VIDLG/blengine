from __future__ import annotations

import io
import json
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

from tools.fixture_runtime import has_host_wheel
from tools.rf import check_profiles as checker


class MultifunctionProfileIsolationTests(unittest.TestCase):
    def test_historical_json_at_its_unique_report_path_is_never_live_discovery(
        self,
    ) -> None:
        for name in (
            "blehub-nrf-indication-v2.json",
            "blehub-nrf-indication-v2-b.json",
            "blehub-nrf-multifunction-v1-a.json",
            "blehub-nrf-multifunction-v1-b.json",
            "blehub-nrf-att-read-hold-v1.json",
            "blehub-nrf-watchdog-v1.json",
        ):
            path = checker.SCENARIO_ROOT / name
            with self.subTest(name=name):
                with self.assertRaisesRegex(ValueError, "evidence-only"):
                    checker.load_profile(path)
                historical = checker.load_profile(path, evidence_only=True)
                self.assertTrue(historical["profile_id"])
        with redirect_stdout(io.StringIO()) as output:
            self.assertEqual(checker.main(), 0)
        lines = output.getvalue().splitlines()
        self.assertRegex(lines[0], r"^nrfix=\d+\.\d+\.\d+ sha256=[0-9a-f]{64}$")
        live = [line for line in lines if line.endswith("status=valid")]
        self.assertEqual(len(live), 2)
        self.assertTrue(all("multifunction-v2-" in line for line in live))

    def test_historical_indication_pair_keeps_its_original_roles_and_distinct_identity(
        self,
    ) -> None:
        from tests.peripherals.nrf52840.fixture_profile import load_profile_view

        a, b = (
            load_profile_view(
                checker.SCENARIO_ROOT / f"blehub-nrf-indication-v2{suffix}.json",
                allow_historical=True,
            )
            for suffix in ("", "-b")
        )
        self.assertEqual(
            {item.role for item in a.characteristics},
            {"read-write", "updates", "indications", "read-only", "write-only"},
        )
        self.assertEqual(a.characteristics, b.characteristics)
        self.assertEqual(
            (b.profile_id, b.local_name, b.service_uuid),
            (
                "blehub-nrf52840-indication-v2-b",
                "BleHubNrf52840B",
                "fd200000-0000-4000-8000-000000000000",
            ),
        )
        live = [
            load_profile_view(path)
            for path in (
                checker.NRF_MULTIFUNCTION_A_PATH,
                checker.NRF_MULTIFUNCTION_PATH,
            )
        ]
        for field in ("profile_id", "local_name", "service_uuid"):
            with self.subTest(field=field):
                self.assertEqual(
                    len({getattr(item, field) for item in (a, b, *live)}), 4
                )

    def test_a_cannot_reuse_b_profile_name_or_service_identity(self) -> None:
        profile_b = checker.load_profile(checker.NRF_MULTIFUNCTION_PATH)
        for field in ("profile_id", "local_name", "service_uuid"):
            profile_a = checker.load_profile(checker.NRF_MULTIFUNCTION_A_PATH)
            if field == "profile_id":
                profile_a["profile_id"] = profile_b["profile_id"]
            elif field == "local_name":
                profile_a["advertising"]["local_name"] = profile_b["advertising"][
                    "local_name"
                ]
            else:
                service_uuid = profile_b["services"][0]["uuid"]
                profile_a["services"][0]["uuid"] = service_uuid
                profile_a["advertising"]["service_uuids"] = [service_uuid]
            with tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / "profile-a.json"
                path.write_text(json.dumps(profile_a), encoding="utf-8")
                with (
                    self.subTest(field=field),
                    patch.object(checker, "NRF_MULTIFUNCTION_A_PATH", path),
                    redirect_stdout(io.StringIO()),
                    self.assertRaisesRegex(ValueError, "distinct"),
                ):
                    checker.main()

    @unittest.skipUnless(has_host_wheel(), "requires host-native nrfix PyO3 wheel")
    def test_identical_semantics_with_different_frozen_bytes_change_source_digest(
        self,
    ) -> None:
        import nrfix

        original = nrfix.load_profile(checker.NRF_MULTIFUNCTION_A_PATH)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "a.json"
            path.write_bytes(checker.NRF_MULTIFUNCTION_A_PATH.read_bytes() + b"\n")
            altered = nrfix.load_profile(path)
        self.assertNotEqual(original["source_sha256"], altered["source_sha256"])
        self.assertNotEqual(original["gat_sha256"], altered["gat_sha256"])

    def test_a_identity_gatt_and_authorization_drift_fail_closed(self) -> None:
        for field in (
            "profile_id",
            "local_name",
            "service_uuid",
            "gatt",
            "authorization",
        ):
            profile_a = checker.load_profile(checker.NRF_MULTIFUNCTION_A_PATH)
            if field == "profile_id":
                profile_a["profile_id"] += "-drift"
            elif field == "local_name":
                profile_a["advertising"]["local_name"] += "-drift"
            elif field == "service_uuid":
                service_uuid = "fd800000-0000-4000-8000-000000000000"
                profile_a["services"][0]["uuid"] = service_uuid
                profile_a["advertising"]["service_uuids"] = [service_uuid]
            elif field == "gatt":
                profile_a["services"][0]["characteristics"][0]["initial_value_hex"] = (
                    "01"
                )
            else:
                profile_a["services"][0]["characteristics"][0]["read_authorization"] = (
                    False
                )
            with tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / "profile-a.json"
                path.write_text(json.dumps(profile_a), encoding="utf-8")
                with (
                    self.subTest(field=field),
                    patch.object(checker, "NRF_MULTIFUNCTION_A_PATH", path),
                    redirect_stdout(io.StringIO()),
                    self.assertRaisesRegex(
                        ValueError,
                        "evidence-only"
                        if field == "profile_id"
                        else "multifunction profile",
                    ),
                ):
                    checker.main()


if __name__ == "__main__":
    unittest.main()
