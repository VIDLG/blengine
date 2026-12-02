"""The Tauri API docs: one command list, mirrored in both languages.

`commands.txt` is the reviewed surface; the guest-js `COMMANDS` list and the two API pages must
agree with it. A command added to the plugin but not the docs (or only one language) fails here.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
PLUGIN = ROOT / "integrations/tauri-plugin-bleng"
GUEST = PLUGIN / "guest-js/index.ts"
DOCS = (PLUGIN / "API.md", PLUGIN / "API.zh.md")
DEFAULT_PERMISSIONS = PLUGIN / "permissions/default.toml"


def command_list() -> list[str]:
    return [
        line.strip()
        for line in (PLUGIN / "commands.txt").read_text(encoding="utf-8").splitlines()
        if line.strip() and not line.lstrip().startswith("#")
    ]


def guest_commands() -> list[str]:
    text = GUEST.read_text(encoding="utf-8")
    match = re.search(r"export const COMMANDS = \[(.*?)\] as const;", text, re.DOTALL)
    if match is None:
        raise AssertionError("guest-js no longer declares an exported COMMANDS list")
    return re.findall(r'"([a-z_]+)"', match.group(1))


def permission_list() -> list[str]:
    """The reviewed default permission set, from `permissions/default.toml`."""
    import tomllib

    document = tomllib.loads(DEFAULT_PERMISSIONS.read_text(encoding="utf-8"))
    return [str(entry) for entry in document["default"]["permissions"]]


class ApiDocsTests(unittest.TestCase):
    def test_guest_js_calls_exactly_the_reviewed_commands(self) -> None:
        self.assertEqual(guest_commands(), command_list())

    def test_the_default_permission_set_is_exactly_the_command_list(self) -> None:
        # A command in `commands.txt` without its `allow-` entry still compiles and can be invoked,
        # but the ACL refuses it at runtime; nothing else would catch that drift.
        expected = [f"allow-{command.replace('_', '-')}" for command in command_list()]
        self.assertEqual(sorted(permission_list()), sorted(expected))

    def test_both_docs_name_every_command(self) -> None:
        commands = command_list()
        self.assertTrue(commands, "commands.txt is empty")
        for doc in DOCS:
            text = doc.read_text(encoding="utf-8")
            missing = [command for command in commands if f"`{command}`" not in text]
            self.assertFalse(missing, f"{doc.name} is missing {missing}")

    def test_both_docs_keep_the_same_section_shape(self) -> None:
        sections = [
            [
                line
                for line in doc.read_text(encoding="utf-8").splitlines()
                if line.startswith("## ")
            ]
            for doc in DOCS
        ]
        self.assertEqual(len(sections[0]), len(sections[1]))
        self.assertGreater(len(sections[0]), 5)

    def test_both_docs_document_the_failure_shape(self) -> None:
        for doc in DOCS:
            text = doc.read_text(encoding="utf-8")
            self.assertIn("Failure", text)
            self.assertIn("code", text)
            self.assertIn("message", text)

    def test_both_docs_carry_the_use_case_sections(self) -> None:
        # The reference is not a signature list: the flows a real window needs (continuous
        # notifications, a link that ends by itself, reconnecting, and watching the radio) are the
        # part a caller cannot infer from the command table. Both languages, both surfaces.
        required = {
            "API.md": (
                "## Common tasks",
                "nextEvent",
                "unrequested",
                "beginSubscription",
                "watchAdapter",
            ),
            "API.zh.md": (
                "## 常见任务",
                "nextEvent",
                "unrequested",
                "beginSubscription",
                "watchAdapter",
            ),
        }
        for doc in DOCS:
            text = doc.read_text(encoding="utf-8")
            for needle in required[doc.name]:
                self.assertIn(needle, text, f"{doc.name} is missing {needle!r}")

    def test_both_docs_state_the_three_shapes(self) -> None:
        # A cursor, a call and an event are the whole model; a doc that only lists commands drops
        # the part that explains why there is no callback API.
        sections = {
            "API.md": ("## Scan", "## Notifications"),
            "API.zh.md": ("## 扫描", "## 通知"),
        }
        for doc in DOCS:
            text = doc.read_text(encoding="utf-8")
            self.assertIn(
                "cursor", text.lower(), f"{doc.name} never names the cursor shape"
            )
            for heading in sections[doc.name]:
                self.assertIn(heading, text, f"{doc.name} is missing {heading!r}")

    def test_both_docs_name_the_renamed_stream_commands(self) -> None:
        # The lane verbs are where the RN and Tauri surfaces agree; a doc that reverts to
        # `subscribe`/`scan_begin` would describe an API this plugin does not have.
        for doc in DOCS:
            text = doc.read_text(encoding="utf-8")
            for command in (
                "begin_scan",
                "scan_next",
                "begin_subscription",
                "subscription_next",
            ):
                self.assertIn(
                    f"`{command}`", text, f"{doc.name} is missing `{command}`"
                )


if __name__ == "__main__":
    unittest.main()
