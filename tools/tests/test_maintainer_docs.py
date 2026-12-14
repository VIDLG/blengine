"""Keep the maintainer reading paths and runnable examples usable after refactors."""

from __future__ import annotations

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HANDBOOK = ROOT / "docs/architecture"


class MaintainerHandbookTests(unittest.TestCase):
    def test_bilingual_routes_point_to_the_same_sources_and_commands(self) -> None:
        for topic in ("README", "read-path", "maintenance"):
            pages = [HANDBOOK / f"{topic}{suffix}.md" for suffix in ("", ".zh-CN")]
            sources, commands = [], []
            for page in pages:
                text = page.read_text(encoding="utf-8")
                links = re.findall(r"\]\(([^)#]+)", text)
                local = [link for link in links if "://" not in link]
                for link in local:
                    self.assertTrue(
                        (page.parent / link).exists(), f"{page.name}: {link}"
                    )
                sources.append({link for link in local if not link.endswith(".md")})
                commands.append(re.findall(r"pixi run [^`\n]+", text))
            self.assertTrue(sources[0], topic)
            self.assertEqual(sources[0], sources[1], topic)
            self.assertEqual(commands[0], commands[1], topic)

    def test_walkthrough_filters_still_name_rust_tests(self) -> None:
        text = (HANDBOOK / "read-path.md").read_text(encoding="utf-8")
        filters = re.findall(
            r"^pixi run cargo test --locked -p bleng --lib (\w+)$", text, re.MULTILINE
        )
        self.assertTrue(filters)
        # Cargo succeeds with zero matching tests. Catch renamed examples in the docs gate.
        definitions = set()
        for source in (ROOT / "crates/bleng/src").rglob("*.rs"):
            definitions.update(
                re.findall(r"\bfn (\w+)\(", source.read_text(encoding="utf-8"))
            )
        self.assertFalse(set(filters) - definitions, set(filters) - definitions)
