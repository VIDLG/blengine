"""The `handoff` vocabulary has one source, including mobile subsets.

The vocabulary forks by accident, not by decision: a name was once listed twice (the Tauri driver's
table and the plan validator's frozen set), so a marker the fixture already executed was rejected
before a single step ran. The fix is structural, and this test is what keeps it structural:

* `tests/scenes/spec/handoffs.json` is the declaration;
* Python consumers use `handoffs.Marker.<NAME>` and never a literal (this test parses their AST);
* the Tauri driver embeds that exact file at compile time (this test pins the path);
* RN and Flutter embed the exact mobile projection (this test re-renders it).
"""

from __future__ import annotations

import ast
import re
import unittest
from pathlib import Path

from tools.platform import handoff_bridge
from tools.scenes import handoffs, plan_schema

PROJECT_ROOT = Path(__file__).resolve().parents[3]

#: Where the vocabulary's consumers live. Derived by import, not by a per-file list: a module that
#: imports the door is held to "no literal", so a new producer cannot quietly spell a name itself.
CONSUMER_ROOTS = (
    PROJECT_ROOT / "tools/rf",
    PROJECT_ROOT / "tools/desktop",
    PROJECT_ROOT / "tools/platform",
    PROJECT_ROOT / "tools/tauri_mobile",
    PROJECT_ROOT / "tools/react_native",
    PROJECT_ROOT / "tests/peripherals/nrf52840",
)

#: The Swift functions that write or wait on a coordination file. Whatever names they are given is
#: the device app's half of the protocol, so a plan marker appearing there as a literal is the same
#: fork as in Python — the app reads those from the generated `SceneHandoffMarkers` instead.
SWIFT_MARKER_WRITES = r"(?:signalProbeHost|waitForProbeHost)\s*\("
SWIFT_MARKER_POSITIONAL = r"(?:await\s+)?(?:recoveryMarker|awaitRecoveryMarker)\s*\("

#: Where Swift consumes the vocabulary. Derived from the tree, so a new probe app is covered by
#: existing.


#: The one place the Tauri driver names the spec, relative to `tests/consumers/tauri-bleng/src`.
DRIVER_INCLUDE = "../../../scenes/spec/handoffs.json"

_NAME = re.compile(r"^[a-z][a-z0-9]*(-[a-z0-9]+)*$")

DOCSTRING_OWNERS = (ast.Module, ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)


def _docstrings(tree: ast.AST) -> set[int]:
    """The ids of every docstring constant, which may name a marker in prose."""
    found: set[int] = set()
    for node in ast.walk(tree):
        if not isinstance(node, DOCSTRING_OWNERS):
            continue
        body = getattr(node, "body", [])
        if not body:
            continue
        first = body[0]
        if (
            isinstance(first, ast.Expr)
            and isinstance(first.value, ast.Constant)
            and isinstance(first.value.value, str)
        ):
            found.add(id(first.value))
    return found


def _imports_door(tree: ast.AST) -> bool:
    for node in ast.walk(tree):
        if isinstance(node, ast.ImportFrom):
            if node.module == "tools.scenes.handoffs":
                return True
            if node.module == "tools.scenes" and any(
                alias.name == "handoffs" for alias in node.names
            ):
                return True
        if isinstance(node, ast.Import) and any(
            alias.name == "tools.scenes.handoffs" for alias in node.names
        ):
            return True
    return False


def _python_consumers() -> list[tuple[Path, ast.Module]]:
    """Every non-test module that imports the vocabulary door."""
    found: list[tuple[Path, ast.Module]] = []
    for root in CONSUMER_ROOTS:
        for path in sorted(root.rglob("*.py")):
            if path.name.startswith("test_"):
                continue
            tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
            if _imports_door(tree):
                found.append((path, tree))
    return found


def _string_literals(tree: ast.AST) -> list[tuple[int, str]]:
    """String constants outside docstrings, with their line numbers."""
    skip = _docstrings(tree)
    return [
        (node.lineno, node.value)
        for node in ast.walk(tree)
        if isinstance(node, ast.Constant)
        and isinstance(node.value, str)
        and id(node) not in skip
    ]


def _marker_members_used(tree: ast.AST) -> set[str]:
    """`handoffs.Marker.<NAME>` reads, as member names."""
    used: set[str] = set()
    for node in ast.walk(tree):
        if not isinstance(node, ast.Attribute) or not isinstance(
            node.value, ast.Attribute
        ):
            continue
        inner = node.value
        if (
            isinstance(inner.value, ast.Name)
            and inner.value.id == "handoffs"
            and inner.attr == "Marker"
        ):
            used.add(node.attr)
    return used


def _marker_literals_in_swift(text: str) -> list[tuple[int, str]]:
    """Every string literal a Swift marker-writing call is given, with its line number.

    Two shapes exist because the probe harness and the bleng-ios app grew their helpers
    separately: a `marker:` label (`signalProbeHost`, `waitForProbeHost`) and a second positional
    argument (`recoveryMarker`, `awaitRecoveryMarker`). Parsing Swift is not worth it here; the
    window after the call is enough to reach its own arguments.
    """
    found: list[tuple[int, str]] = []
    for pattern in (SWIFT_MARKER_WRITES,):
        for match in re.finditer(pattern, text):
            window = text[match.end() : match.end() + 300]
            labelled = re.search(r'marker:\s*"([^"]*)"', window)
            if labelled is not None:
                found.append(
                    (text.count("\n", 0, match.start()) + 1, labelled.group(1))
                )
    for match in re.finditer(SWIFT_MARKER_POSITIONAL, text):
        window = text[match.end() : match.end() + 200]
        positional = re.match(r'\s*[^,\n]+,\s*"([^"]*)"', window)
        if positional is not None:
            found.append((text.count("\n", 0, match.start()) + 1, positional.group(1)))
    return found


class VocabularyTests(unittest.TestCase):
    def test_the_gate_sees_every_consumer(self) -> None:
        """The scan is derived by import, so a moved or retired consumer must show up here.

        Pinned on purpose: a new producer that imports the door changes this set, and a diff that
        changes it is a review of who speaks the vocabulary.
        """
        found = {
            path.relative_to(PROJECT_ROOT).as_posix() for path, _ in _python_consumers()
        }
        self.assertEqual(
            found,
            {
                "tests/peripherals/nrf52840/desktop_ccc_fault.py",
                "tests/peripherals/nrf52840/direct_fixture.py",
                "tests/peripherals/nrf52840/multi_fixture_peer_loss.py",
                "tools/desktop/faults.py",
                "tools/desktop/native_faults.py",
                "tools/desktop/native_peer_loss.py",
                "tools/desktop/native_recovery.py",
                "tools/desktop/native_subscription.py",
                "tools/desktop/peer_loss.py",
                "tools/platform/handoff_bridge.py",
                "tools/platform/ios/app_ipc.py",
            },
        )

    def test_the_literal_check_really_catches_one(self) -> None:
        """A gate nobody has seen fail is a gate nobody can trust."""
        tree = ast.parse(
            "from tools.scenes import handoffs\n"
            "path / 'subscription-enabled'\n"
            "ack = 'peer-withdraw-applied'\n"
        )
        flagged = {
            value
            for _, value in _string_literals(tree)
            if value in handoffs.NAMES
            or value in {name + handoffs.ACK_SUFFIX for name in handoffs.NAMES}
        }
        self.assertEqual(flagged, {"subscription-enabled", "peer-withdraw-applied"})

    def test_the_spec_is_well_formed(self) -> None:
        self.assertTrue(handoffs.ENTRIES)
        for entry in handoffs.ENTRIES:
            with self.subTest(action=entry.name):
                self.assertRegex(entry.name, _NAME)
                self.assertIsInstance(entry.acked, bool)
        self.assertTrue(handoffs.ACKED)
        self.assertLess(handoffs.ACKED, handoffs.NAMES)

    def test_the_python_door_is_derived_not_restated(self) -> None:
        for entry in handoffs.ENTRIES:
            with self.subTest(action=entry.name):
                member = entry.name.replace("-", "_").upper()
                self.assertEqual(getattr(handoffs.Marker, member), entry.name)
        self.assertEqual(
            {member.value for member in handoffs.Marker}, set(handoffs.NAMES)
        )
        self.assertEqual(plan_schema.HANDOFF_ACTIONS, handoffs.NAMES)

    def test_no_consumer_writes_a_marker_literal(self) -> None:
        forbidden = handoffs.NAMES | {
            name + handoffs.ACK_SUFFIX for name in handoffs.NAMES
        }
        for path, tree in _python_consumers():
            for lineno, value in _string_literals(tree):
                if value in forbidden:
                    self.fail(
                        f"{path.relative_to(PROJECT_ROOT)}:{lineno} spells {value!r} instead of "
                        f"using `handoffs.Marker`: the vocabulary has one source"
                    )

    def test_every_marker_has_a_consumer(self) -> None:
        used: set[str] = set()
        for _, tree in _python_consumers():
            used |= _marker_members_used(tree)
        expected = {entry.name.replace("-", "_").upper() for entry in handoffs.ENTRIES}
        self.assertEqual(
            sorted(expected - used),
            [],
            "a declared marker no module handles: a plan using it would time out on a device",
        )

    def test_mobile_runners_embed_exact_spec_subset(self) -> None:
        direct_only = {
            handoffs.Marker.PEER_WITHDRAW,
            handoffs.Marker.PEER_RETURN,
            handoffs.Marker.FIXTURE_READY,
            handoffs.Marker.FAULT_TERMINAL,
        }
        self.assertEqual(handoffs.ACKED - handoff_bridge.MOBILE_COMMANDS, direct_only)
        mobile = [entry for entry in handoffs.ENTRIES if entry.name not in direct_only]
        consumers = PROJECT_ROOT / "tests/consumers"
        rn = consumers / "react-native-bleng/src/sceneRunner.ts"
        flutter = consumers / "flutter-bleng/lib/scene/scene_runner.dart"
        # Include both delimiters so a single extra entry also fails the check.
        self.assertIn(
            "const HANDOFF_ACKED = new Map<string, boolean>([\n"
            + "".join(f"  ['{e.name}', {str(e.acked).lower()}],\n" for e in mobile)
            + "])\n",
            rn.read_text(encoding="utf-8"),
        )
        self.assertIn(
            "const _handoffAcked = <String, bool>{\n"
            + "".join(f"  '{e.name}': {str(e.acked).lower()},\n" for e in mobile)
            + "};\n",
            flutter.read_text(encoding="utf-8"),
        )

    def test_only_commands_have_legacy_ack_names(self) -> None:
        for name in handoffs.GATES | {"unknown"}:
            with self.subTest(name=name), self.assertRaises(ValueError):
                handoffs.applied(name)
        for name in handoffs.ACKED:
            self.assertEqual(handoffs.applied(name), f"{name}-applied")

    def test_the_tauri_driver_embeds_this_spec(self) -> None:
        source = (PROJECT_ROOT / "tests/consumers/tauri-bleng/src/scene.rs").read_text(
            encoding="utf-8"
        )
        self.assertIn(f'include_str!("{DRIVER_INCLUDE}")', source)
        embedded = (
            PROJECT_ROOT / "tests/consumers/tauri-bleng/src" / DRIVER_INCLUDE
        ).resolve()
        self.assertEqual(embedded, handoffs.SPEC_PATH.resolve())

    def test_the_swift_scan_catches_a_planted_literal(self) -> None:
        planted = (
            'try signalProbeHost(path: path, marker: "connected")\n'
            'try waitForProbeHost(path: path, marker: "peer-withdraw", timeout: 5)\n'
            'try recoveryMarker(directory, "subscription-disabled")\n'
            'try recoveryMarker(directory, "cycle-passed")\n'
        )
        self.assertEqual(
            [value for _, value in _marker_literals_in_swift(planted)],
            ["connected", "peer-withdraw", "subscription-disabled", "cycle-passed"],
        )


if __name__ == "__main__":
    unittest.main()
