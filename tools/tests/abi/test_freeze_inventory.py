"""The freeze inventory is a regenerated document, so it cannot drift from its sources.

A human-readable freeze list that quietly stops matching the reviewed snapshots is worse than no
list at all: it is a signature over stale shapes. This test regenerates it and compares.
"""

from __future__ import annotations

import unittest
from pathlib import Path

from tools.abi import freeze_inventory

ROOT = Path(__file__).resolve().parents[3]


class FreezeInventoryTests(unittest.TestCase):
    def test_the_document_on_disk_is_the_one_this_repository_renders(self) -> None:
        published = (
            ROOT / "docs" / "research" / "abi-freeze" / "abi-freeze-inventory.md"
        )
        self.assertTrue(published.is_file(), published)
        self.assertEqual(
            published.read_text(encoding="utf-8"),
            freeze_inventory.render(),
            "regenerate with `pixi run just binding freeze-inventory`",
        )

    def test_every_component_has_all_three_reviewed_snapshots(self) -> None:
        for component, _ in freeze_inventory.COMPONENTS:
            for language in freeze_inventory.LANGUAGES:
                path = freeze_inventory.snapshot_path(component, language)
                with self.subTest(component=component, language=language):
                    self.assertTrue(path.is_file(), path)
                    self.assertTrue(
                        freeze_inventory.declarations(path),
                        f"{path.name} declares nothing",
                    )

    def test_the_js_surface_is_not_empty(self) -> None:
        specs = freeze_inventory.spec_surface()
        # Named count on purpose: a new spec file is a decision, not a discovery.
        self.assertEqual(len(specs), 10, [name for name, _, _ in specs])
        declared = sum(len(interfaces) for _, interfaces, _ in specs)
        self.assertGreater(declared, 10, "the spec surface rendered almost nothing")

    def test_the_js_convenience_surface_is_derived_from_source(self) -> None:
        # The D7 async/await layer must come from `operation.ts`, not a hand-typed literal: a
        # rename or removal there would otherwise never reach the document a human signs.
        operations = freeze_inventory.operation_exports()
        self.assertIn("BlengOperationError", operations)
        self.assertIn("run", operations)
        self.assertIn("isBlengError", operations)
        self.assertIn("isBlengTimeout", operations)
        self.assertEqual(
            len(operations), len(set(operations)), "overloads must be deduped"
        )

        modules = freeze_inventory.index_convenience_exports()
        self.assertIn("operation", modules)
        # `index.ts` must re-export exactly what `operation.ts` declares, in the same set.
        self.assertEqual(
            sorted(modules["operation"]),
            sorted(operations),
            "index.ts re-exports must match operation.ts exports",
        )
        # The three hook exports the previous literal carried live in their own modules.
        self.assertIn("shareLane", modules["share"])
        self.assertIn("useBlengCentral", modules["provider"])
        self.assertIn("closeBlengCentral", modules["central"])

        # And the rendered document actually carries every derived name.
        rendered = freeze_inventory.render()
        for name in operations:
            self.assertIn(f"`{name}`", rendered)

    def test_the_check_mode_agrees_with_the_document_on_disk(self) -> None:
        # `--check` is the CI form of `test_the_document_on_disk_is_the_one_this_repository_renders`.
        self.assertEqual(freeze_inventory.main(["--check"]), 0)

    def test_multiline_js_spec_methods_are_captured(self) -> None:
        specs = {
            name: dict(interfaces)
            for name, interfaces, _ in freeze_inventory.spec_surface()
        }
        central_methods = {
            name: (args, ret)
            for name, args, ret in specs["BlengCentral"]["BlengCentral"]
        }
        self.assertIn("beginDeviceQuery", central_methods)
        self.assertEqual(
            central_methods["beginDeviceQuery"],
            (
                "kind: BlengDeviceQueryKind, serviceUuids?: string[]",
                "BlengOperation<BlengDeviceInfo[]>",
            ),
        )
        char_methods = {
            name: (args, ret)
            for name, args, ret in specs["BlengGatt"]["BlengGattCharacteristic"]
        }
        self.assertIn("beginSubscription", char_methods)
        self.assertEqual(
            char_methods["beginSubscription"],
            ("mode?: BlengNotificationModeRequest", "BlengSubscription"),
        )

    def test_the_code_space_is_grouped_by_the_four_wire_shapes(self) -> None:
        shapes = {
            shape: literals
            for shape, _, literals in freeze_inventory.failure_code_groups()
        }
        self.assertEqual(
            set(shapes),
            {"bleng.<code>", "bleng.dispatch_rejected.<code>", "<path>.<code>", "原样"},
            sorted(shapes),
        )
        # Every group must be non-empty, or a whole class of wire codes would be missing from
        # the list a human signs.
        for shape, literals in shapes.items():
            self.assertTrue(literals, shape)
        # A prefix is not a code: the paths belong to the delegated rule, not to `bleng.<code>`.
        for path in freeze_inventory.FAILURE_PATHS:
            self.assertNotIn(path, shapes["bleng.<code>"])
        self.assertIn("provider", freeze_inventory.FAILURE_PATHS)
        # Dispatch rejection codes live under `bleng.dispatch_rejected.<code>`, not `bleng.<code>`.
        for code in ("not_supported", "invalid_request", "backend_unavailable"):
            self.assertIn(code, shapes["bleng.dispatch_rejected.<code>"])
            self.assertNotIn(code, shapes["bleng.<code>"])
        # Verbatim wire codes from `bleng-ffi/src/central.rs` and `bleng/src/failure.rs` must all
        # appear in the inventory.
        verbatim = set(shapes["原样"])
        for required in (
            "central.already_started",
            "central.closed",
            "central.busy",
            "central.timeout",
            "central.resources_not_zero",
            "central.startup_cleanup_failed",
            "central.retirement_cleanup_failed",
            "central.platform_failure",
            "central.unavailable",
            "delivery.pull_busy",
            "delivery.advertisement_overflow",
            "adapter.owner_retired",
            "companion.presence_owner_retired",
            "bond_progress.overflow",
            "provider",
            "invalid_timeout",
        ):
            self.assertIn(required, verbatim)
        # Prefixed-only codes from dispatch_failure/ble_failure/gate_failure must not appear verbatim.
        for prefixed_only in (
            "invalid_request",
            "invalid_state",
            "invalid_configuration",
        ):
            self.assertNotIn(prefixed_only, verbatim)

    def test_bleng_error_codes_constant_matches_real_wire_or_js_codes(self) -> None:
        import re

        shapes = {
            shape: set(literals)
            for shape, _, literals in freeze_inventory.failure_code_groups()
        }
        valid_wire: set[str] = set(shapes["原样"])
        valid_wire.update(f"bleng.{code}" for code in shapes["bleng.<code>"])
        valid_wire.update(
            f"bleng.dispatch_rejected.{code}"
            for code in shapes["bleng.dispatch_rejected.<code>"]
        )
        for path in freeze_inventory.FAILURE_PATHS:
            valid_wire.update(f"{path}.{code}" for code in shapes["<path>.<code>"])
        # Additional JS-side input/bridge codes validated in the TS facades.
        valid_wire.update(
            {
                "owner_uninitialized",
                "invalid_timeout",
                "invalid_mtu",
                "invalid_phy",
                "invalid_scan_options",
                "invalid_notification_mode",
                "invalid_value",
                "bridge_failure",
            }
        )
        reason_ts = (
            ROOT / "integrations" / "react-native-bleng" / "src" / "reason.ts"
        ).read_text(encoding="utf-8")
        block = re.search(
            r"export const BLENG_ERROR_CODES = \{(.*?)\} as const",
            reason_ts,
            re.DOTALL,
        )
        self.assertIsNotNone(block, "BLENG_ERROR_CODES block not found in reason.ts")
        assert block is not None
        entries = re.findall(r"([A-Z0-9_]+):\s*'([^']+)'", block.group(1))
        self.assertGreater(len(entries), 40)
        invented = [(k, v) for k, v in entries if v not in valid_wire]
        self.assertEqual(
            invented,
            [],
            f"BLENG_ERROR_CODES contains invented codes never emitted by Rust/JS: {invented}",
        )


if __name__ == "__main__":
    unittest.main()
