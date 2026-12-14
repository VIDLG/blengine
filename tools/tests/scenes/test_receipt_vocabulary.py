"""One receipt contract, one decoder, and every writer pinned to the same keys.

`tests/scenes/spec/receipts.json` declares one document shape for every lane: a Tauri executor and a
React Native driver publish the same keys, so the host-side decoder never branches on which lane
produced a document. The writers cannot share code (Rust, Kotlin, Swift), so this test pins them:

* the Tauri tools read the spec through `tools/scenes/receipts.py`;
* the workbench embeds the spec for its file names;
* the plugin's one development literal is the owner marker;
* both React Native drivers spell the unified keys and none of the dialect this contract replaced.
"""

from __future__ import annotations

import ast
import json
import re
import unittest
from pathlib import Path

from tools.platform.android import app_ipc as android_scene
from tools.rf import receipt as scene_receipt
from tools.scenes import receipts
from tools.tauri_mobile import ios_bootstrap, ios_scene

PROJECT_ROOT = Path(__file__).resolve().parents[3]

TAURI_NAMES = frozenset(
    {
        receipts.TAURI.plan_name,
        receipts.TAURI.scene_receipt,
        receipts.TAURI.bootstrap_name,
        receipts.TAURI.marker_name,
    }
)
REACT_NATIVE_NAMES = frozenset(
    {receipts.REACT_NATIVE.scene_receipt, receipts.REACT_NATIVE.done_name}
)

RN_INPROC_RUNNER = (
    PROJECT_ROOT / "tests/consumers/react-native-bleng/src/sceneRunner.ts"
)
PLUGIN_SRC = PROJECT_ROOT / "integrations/tauri-plugin-bleng/src"
WORKBENCH = PROJECT_ROOT / "tests/consumers/tauri-bleng/src"

#: The keys a receipt must carry; the rest of the contract is optional per lane.
REQUIRED_KEYS = ("schema_version", "driver", "verdict", "steps")
#: The dialect this contract replaced. None of it may survive in a writer.
RETIRED_KEYS = ('"scope"', '"primary_error"', '"values"')

_RUST_STRING = re.compile(r'"([^"\n]*)"')


def _rust_literals(path: Path) -> set[str]:
    return set(_RUST_STRING.findall(path.read_text(encoding="utf-8")))


def _declared(literals: set[str], declared: frozenset[str]) -> set[str]:
    return literals & declared


class ReceiptContractTests(unittest.TestCase):
    def test_the_spec_declares_one_document_shape(self) -> None:
        self.assertEqual(receipts.SCHEMA_VERSION, 1)
        self.assertEqual(
            set(receipts.Keys.__dataclass_fields__),
            {
                "schema_version",
                "driver",
                "scene",
                "verdict",
                "steps",
                "failure",
                "observations",
                "resources",
                "started_at_ms",
                "duration_ms",
            },
        )
        self.assertEqual(
            set(receipts.StepKeys.__dataclass_fields__),
            {"index", "op", "step", "ok", "elapsed_ms", "observed", "failure"},
        )
        for key in REQUIRED_KEYS:
            self.assertTrue(getattr(receipts.KEYS, key))
        self.assertEqual(receipts.TAURI.driver_name, "tauri")
        self.assertEqual(
            receipts.REACT_NATIVE.driver_for("android"), "android-scene-driver"
        )
        self.assertEqual(receipts.REACT_NATIVE.driver_for("ios"), "ios-scene-driver")
        self.assertGreaterEqual(receipts.VERDICTS, {"passed", "failed", "plan-error"})

    def test_the_host_tools_derive_every_name(self) -> None:
        self.assertEqual(android_scene.PLAN_NAME, receipts.TAURI.plan_name)
        self.assertEqual(android_scene.SCENE_RECEIPT, receipts.TAURI.scene_receipt)
        self.assertEqual(android_scene.BOOTSTRAP_RECEIPT, receipts.TAURI.bootstrap_name)
        self.assertEqual(android_scene.BACKEND_MARKER, receipts.TAURI.marker_name)
        self.assertEqual(ios_scene.PLAN_NAME, f"Documents/{receipts.TAURI.plan_name}")
        self.assertEqual(
            ios_scene.RECEIPT_NAME, f"Documents/{receipts.TAURI.scene_receipt}"
        )
        self.assertEqual(
            ios_scene.BOOTSTRAP_RECEIPT, f"Documents/{receipts.TAURI.bootstrap_name}"
        )
        self.assertEqual(
            ios_bootstrap.RECEIPT_NAME, f"Documents/{receipts.TAURI.bootstrap_name}"
        )

    def test_the_progress_line_is_the_declared_prefix_and_facts(self) -> None:
        for pattern in (android_scene.BOOTSTRAP_RE, android_scene.ADAPTER_RE):
            self.assertIn(re.escape(receipts.PREFIX), pattern.pattern)
        self.assertIn("bootstrap", android_scene.BOOTSTRAP_RE.pattern)
        self.assertIn("adapter", android_scene.ADAPTER_RE.pattern)
        self.assertIn(re.escape(receipts.PREFIX), ios_bootstrap.VERDICT_RE.pattern)

    def test_the_plugin_pins_only_the_owner_marker(self) -> None:
        """The plugin's one development literal is the marker; the app owns everything else."""
        found: set[str] = set()
        for path in sorted(PLUGIN_SRC.glob("*.rs")):
            found |= _declared(_rust_literals(path), TAURI_NAMES)
        self.assertEqual(found, {receipts.TAURI.marker_name})

    def test_scene_claim_name_matches_each_mobile_watcher(self) -> None:
        claim = json.loads(receipts.SPEC_PATH.read_text(encoding="utf-8"))[
            "scene_claim"
        ]
        self.assertEqual(Path(claim).name, claim)
        self.assertNotIn(claim, TAURI_NAMES | REACT_NATIVE_NAMES)
        self.assertNotIn(claim, _rust_literals(WORKBENCH / "lib.rs"))
        flutter = (
            PROJECT_ROOT / "tests/consumers/flutter-bleng/lib/scene/scene_runner.dart"
        )
        for path, variable in (
            (RN_INPROC_RUNNER, "CLAIM_NAME"),
            (flutter, "_claimName"),
        ):
            self.assertIn(f"{variable} = '{claim}'", path.read_text(encoding="utf-8"))

    def test_the_workbench_embeds_the_spec_instead_of_repeating_names(self) -> None:
        found: set[str] = set()
        for path in sorted(WORKBENCH.glob("*.rs")):
            found |= _declared(_rust_literals(path), TAURI_NAMES)
        self.assertEqual(found, set(), "the workbench embeds receipts.json")
        source = (WORKBENCH / "lib.rs").read_text(encoding="utf-8")
        include = 'include_str!("../../../scenes/spec/receipts.json")'
        self.assertIn(include, source)
        self.assertEqual(
            (WORKBENCH / "../../../scenes/spec/receipts.json").resolve(),
            receipts.SPEC_PATH.resolve(),
        )

    def test_the_tauri_writer_speaks_the_contract(self) -> None:
        source = (WORKBENCH / "scene.rs").read_text(encoding="utf-8")
        for key in (
            "schema_version",
            "driver",
            "scene",
            "verdict",
            "steps",
            "failure",
            "observations",
            "resources",
            "started_at_ms",
            "duration_ms",
        ):
            self.assertIn(f'"{key}"', source, f"the receipt must carry {key}")
        # The step record's serialized field names are the declared step keys.
        block = source.split("struct StepRecord {", 1)[1].split("}", 1)[0]
        fields = set(re.findall(r"^\s*(\w+):", block, re.MULTILINE))
        self.assertEqual(fields, set(receipts.StepKeys.__dataclass_fields__))

    def test_the_react_native_driver_speaks_the_contract(self) -> None:
        text = RN_INPROC_RUNNER.read_text(encoding="utf-8")
        for key in (
            "schema_version",
            "driver",
            "scene",
            "verdict",
            "steps",
            "failure",
            "observations",
            "started_at_ms",
            "duration_ms",
        ):
            self.assertIn(key, text)
        self.assertIn("plan-error", text, "a refused plan is a verdict")
        for retired in RETIRED_KEYS:
            self.assertNotIn(retired, text, "the old dialect must not survive")

    def test_the_one_decoder_accepts_both_lanes(self) -> None:
        document = {
            "schema_version": 1,
            "driver": scene_receipt.ANDROID_DRIVER,
            "scene": "smoke",
            "verdict": "passed",
            "steps": [{"index": 0, "op": "wait", "ok": True, "elapsed_ms": 4}],
            "observations": {"phase": "connected"},
        }
        scene_receipt.require_receipt(
            document, driver=scene_receipt.ANDROID_DRIVER, steps=1
        )
        self.assertEqual(receipts.verdict(document), "passed")
        self.assertEqual(receipts.driver(document), "android-scene-driver")
        self.assertEqual(receipts.observations(document), {"phase": "connected"})

        with self.assertRaisesRegex(RuntimeError, "not this driver's"):
            scene_receipt.require_receipt(
                document, driver=scene_receipt.IOS_DRIVER, steps=1
            )
        with self.assertRaisesRegex(RuntimeError, "no declared verdict"):
            scene_receipt.require_receipt(
                {**document, "verdict": "skipped"},
                driver=scene_receipt.ANDROID_DRIVER,
                steps=1,
            )

    def test_the_scanner_really_catches_a_planted_literal(self) -> None:
        """A gate nobody has seen fail is a gate nobody can trust."""
        planted = '"bleng-scene.json" and "scene-receipt.json" and "unrelated"'
        found = _declared(set(_RUST_STRING.findall(planted)), TAURI_NAMES)
        self.assertEqual(found, {"bleng-scene.json"})

    def test_no_python_consumer_restates_a_declared_name(self) -> None:
        """Modules that read the door must not carry the wire names as literals."""
        roots = (
            PROJECT_ROOT / "tools/rf",
            PROJECT_ROOT / "tools/platform",
            PROJECT_ROOT / "tools/tauri_mobile",
            PROJECT_ROOT / "tools/react_native",
        )
        forbidden = TAURI_NAMES | REACT_NATIVE_NAMES
        for root in roots:
            for path in sorted(root.rglob("*.py")):
                if path.name.startswith("test_"):
                    continue
                tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
                if not _imports_door(tree):
                    continue
                for node in ast.walk(tree):
                    if (
                        isinstance(node, ast.Constant)
                        and isinstance(node.value, str)
                        and node.value in forbidden
                    ):
                        self.fail(
                            f"{path.relative_to(PROJECT_ROOT)}:{node.lineno} spells "
                            f"{node.value!r}: the contract has one source"
                        )


def _imports_door(tree: ast.AST) -> bool:
    for node in ast.walk(tree):
        if isinstance(node, ast.ImportFrom):
            if node.module == "tools.scenes.receipts":
                return True
            if node.module == "tools.scenes" and any(
                alias.name == "receipts" for alias in node.names
            ):
                return True
    return False


if __name__ == "__main__":
    unittest.main()
