"""The native CLI catalog is a projection; the RF verifier alone judges a bundle."""

import json
import unittest

from tools.rf import desktop_catalog, evidence, spec


class DesktopCatalogTests(unittest.TestCase):
    def test_embedded_catalog_is_current(self) -> None:
        data = desktop_catalog.OUTPUT.read_text(encoding="utf-8")
        self.assertEqual(data, desktop_catalog.snapshot())
        catalog = json.loads(data)
        for tier in spec.TIERS:
            selected = tuple(s["name"] for s in catalog["scenes"] if tier in s["tiers"])
            self.assertEqual(selected, spec.select_tier(spec.ORDER, tier))
        for profile in catalog["profiles"]:
            self.assertEqual(set(profile), {"profile", "roles"})

    def test_only_verified_vocabulary_enters_the_summary(self) -> None:
        data = {
            "scope": evidence.SCOPE,
            "surface": "rn",
            "platform": "ios",
            "scene": "scan",
            "verdict": "passed",
            "run_id": "private",
            "payload": "private",
        }
        summary = evidence.verified_summary(data)
        self.assertNotIn("private", json.dumps(summary))
        self.assertEqual(summary["hostGate"], "not_assessed")
        self.assertEqual(summary["scenes"], ["scan"])
        for invalid in (
            {"scene": "private"},
            {"verdict": "failed"},
            {"scope": evidence.SESSION_SCOPE, "order": []},
        ):
            with self.assertRaises(evidence.ScanEvidenceError):
                evidence.verified_summary(data | invalid)
