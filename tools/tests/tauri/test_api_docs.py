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
GUEST_DIR = PLUGIN / "guest-js"
DOCS = (PLUGIN / "API.md", PLUGIN / "API.zh.md")
DEFAULT_PERMISSIONS = PLUGIN / "permissions/default.toml"


def guest_source() -> str:
    return "\n".join(
        path.read_text(encoding="utf-8") for path in sorted(GUEST_DIR.glob("*.ts"))
    )


def command_list() -> list[str]:
    return [
        line.strip()
        for line in (PLUGIN / "commands.txt").read_text(encoding="utf-8").splitlines()
        if line.strip() and not line.lstrip().startswith("#")
    ]


def guest_commands() -> list[str]:
    text = guest_source()
    match = re.search(r"export const COMMANDS = \[(.*?)\] as const;", text, re.DOTALL)
    if match is None:
        raise AssertionError("guest-js no longer declares an exported COMMANDS list")
    return re.findall(r'"([a-z_]+)"', match.group(1))


OPT_IN_ADMIN_COMMANDS = frozenset({"shutdown"})
PERMISSION_PRESETS = ("observe-only", "read-only", "admin")


def permission_list(
    path: Path = DEFAULT_PERMISSIONS, table: str = "default"
) -> list[str]:
    """Read a reviewed permission set from `permissions/<name>.toml`."""
    import tomllib

    document = tomllib.loads(path.read_text(encoding="utf-8"))
    if table == "default":
        return [str(entry) for entry in document["default"]["permissions"]]
    sets = document.get("set", [])
    assert len(sets) == 1, f"expected one [[set]] in {path.name}"
    return [str(entry) for entry in sets[0]["permissions"]]


class ApiDocsTests(unittest.TestCase):
    def test_documented_scan_filters_use_generated_core_fields(self) -> None:
        core = (ROOT / "crates/bleng-core/ts/index.ts").read_text(encoding="utf-8")
        shape = core.split("export type ScanFilters = {", 1)[1].split("}", 1)[0]
        fields = set(re.findall(r"^\s*(\w+):", shape, re.MULTILINE))
        for path in DOCS:
            examples = re.findall(
                r"filters:\s*\{([^{}]+)\}", path.read_text(encoding="utf-8")
            )
            self.assertTrue(examples, path.name)
            for example in examples:
                keys = set(re.findall(r"(\w+)\s*:", example))
                self.assertTrue(keys and keys <= fields, f"{path.name}: {example}")

    def test_guest_js_calls_exactly_the_reviewed_commands(self) -> None:
        self.assertEqual(guest_commands(), command_list())

    def test_the_default_permission_set_is_exactly_the_non_admin_command_list(
        self,
    ) -> None:
        # `shutdown` is an opt-in admin permission (`bleng:allow-shutdown` / `bleng:admin`);
        # every other command in `commands.txt` belongs to `permissions/default.toml`.
        expected = [
            f"allow-{command.replace('_', '-')}"
            for command in command_list()
            if command not in OPT_IN_ADMIN_COMMANDS
        ]
        self.assertEqual(sorted(permission_list()), sorted(expected))

    def test_least_privilege_permission_presets_only_reference_known_commands(
        self,
    ) -> None:
        valid = {f"allow-{command.replace('_', '-')}" for command in command_list()} | {
            "default",
            *PERMISSION_PRESETS,
        }
        for preset in PERMISSION_PRESETS:
            path = PLUGIN / "permissions" / f"{preset}.toml"
            self.assertTrue(path.is_file(), f"missing preset {path.name}")
            perms = permission_list(path, table="set")
            unknown = [perm for perm in perms if perm not in valid]
            self.assertFalse(
                unknown, f"{path.name} references unknown permissions {unknown}"
            )
        admin_perms = permission_list(PLUGIN / "permissions/admin.toml", table="set")
        self.assertIn("allow-shutdown", admin_perms)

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

    def test_android_gradle_standalone_contract(self) -> None:
        # C5: Tauri Android compiles the Java seam directly with Java 8 and compileSdk 36;
        # it must never fall back to the React Native/UniFFI `dev.blengine:bleng` AAR or
        # unsafely cast Gradle `ext` properties with `as String?`.
        gradle = (PLUGIN / "android/build.gradle.kts").read_text(encoding="utf-8")
        self.assertIn('intProperty("blengCompileSdk", 36)', gradle)
        self.assertIn('intProperty("blengMinSdk", 31)', gradle)
        self.assertNotIn("as String?", gradle)
        self.assertIn(".isDirectory", gradle)
        self.assertIn("src/main/java/$seamRelativePath", gradle)
        self.assertIn("../../../backends/android/java", gradle)
        self.assertNotIn('implementation("dev.blengine:bleng:', gradle)

    def test_guest_js_guards_unstarted_scan_and_batch_limits(self) -> None:
        # M14/M15: guest-js must require a confirmed scan session before pulling/stopping/detaching
        # and validate `maxItems`/`maxValues` client-side with structured `Failure` rejections.
        text = guest_source()
        self.assertIn('code: "scan_not_started"', text)
        self.assertIn("requireSession()", text)
        self.assertIn('code: "invalid_batch_limit"', text)
        self.assertIn('"maxItems" in args', text)
        self.assertIn('"maxValues" in args', text)


if __name__ == "__main__":
    unittest.main()
