"""One canonical vocabulary for single-protocol `nrfix` CLI options across RF runners."""

from __future__ import annotations

import unittest
from pathlib import Path

RF_ROOT = Path(__file__).resolve().parents[3] / "tools" / "rf"
SHORT = "--fixture-identity"


class FixtureIdentityVocabularyTests(unittest.TestCase):
    def test_single_protocol_runners_declare_canonical_native_cli_and_manifest_flags(
        self,
    ) -> None:
        for name in ("managed_native.py", "probe.py"):
            source = (RF_ROOT / name).read_text(encoding="utf-8")
            with self.subTest(file=name):
                self.assertIn('"--native-cli"', source)
                self.assertNotIn("--fixture-resource-identity", source)
                self.assertNotIn(SHORT, source)

    def test_no_rf_module_keeps_legacy_short_fixture_identity_spelling(self) -> None:
        offenders = [
            path.name
            for path in sorted(RF_ROOT.glob("*.py"))
            if SHORT in path.read_text(encoding="utf-8")
        ]
        self.assertEqual(
            offenders, [], "legacy fixture identity spelling must not reappear"
        )


if __name__ == "__main__":
    unittest.main()
