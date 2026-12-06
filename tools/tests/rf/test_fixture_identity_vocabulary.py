"""One vocabulary for the fixture identity on every RF runner's command line."""

from __future__ import annotations

import unittest
from pathlib import Path

from tools.rf import android_runner, ios_runner

RF_ROOT = Path(__file__).resolve().parents[3] / "tools" / "rf"

IDENTITY = "--fixture-resource-identity"
PORT = "--fixture-port"
SHORT = "--fixture-identity"


def options(parser) -> set[str]:
    """Every option string a runner accepts, read from the parser it publishes."""
    return {option for action in parser._actions for option in action.option_strings}


class FixtureIdentityVocabularyTests(unittest.TestCase):
    def test_every_rf_runner_names_the_identity_canonically(self) -> None:
        for surface in ("rn", "tauri"):
            for name, parser in (
                (f"android:{surface}", android_runner.build_android_parser(surface)),
                (f"ios:{surface}", ios_runner.build_ios_parser(surface)),
            ):
                declared = options(parser)
                self.assertIn(
                    PORT, declared, f"{name} does not declare the fixture port"
                )
                self.assertIn(
                    IDENTITY,
                    declared,
                    f"{name} does not name the fixture identity canonically",
                )

    def test_no_runner_keeps_the_short_spelling(self) -> None:
        offenders = [
            path.name
            for path in sorted(RF_ROOT.glob("*_runner.py"))
            if SHORT in path.read_text(encoding="utf-8")
        ]
        self.assertEqual(
            offenders, [], "fixture identity has one spelling; these disagree"
        )
