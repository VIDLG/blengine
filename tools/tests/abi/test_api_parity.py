"""Check the operation inventory and shared limits across RN, Flutter and Tauri."""

from __future__ import annotations

import json
import re
import tempfile
import unittest
from pathlib import Path

from tools.abi import parity as api_parity


class InputContractTests(unittest.TestCase):
    def test_foreign_boundary_vectors_match_rust_limits(self):
        # The three consumer suites execute the same boundary cases without
        # importing Rust. Changing a limit must also update the tested boundaries.
        root = api_parity.ROOT
        contract = json.loads(
            (root / "testkits/facade-contract.json").read_text("utf-8")
        )
        source = (root / "crates/bleng-core/src/contract/types.rs").read_text("utf-8")
        limits = {
            key: int(value)
            for key, value in re.findall(r"pub const (\w+): u\d+ = ([\d_]+);", source)
        }
        for field, minimum, maximum in (
            ("timeoutMs", 1, limits["MAX_OPERATION_TIMEOUT_MS"]),
            ("mtu", limits["MIN_MTU"], limits["MAX_MTU"]),
        ):
            with self.subTest(field=field):
                cases = contract[field]
                self.assertIn(minimum, cases["valid"])
                self.assertIn(maximum, cases["valid"])
                self.assertIn(minimum - 1, cases["invalid"])
                self.assertIn(maximum + 1, cases["invalid"])
        self.assertEqual(
            contract["notifications"]["limit"], limits["DEFAULT_BATCH_LIMIT"]
        )
        guest_dir = root / "integrations/tauri-plugin-bleng/guest-js"
        guest = "\n".join(
            path.read_text("utf-8") for path in sorted(guest_dir.glob("*.ts"))
        )
        maximum = re.search(r"const MAX_BATCH_LIMIT = ([\d_]+);", guest)
        self.assertIsNotNone(maximum)
        self.assertEqual(int(maximum[1]), limits["MAX_BATCH_LIMIT"])


class ParityTableTests(unittest.TestCase):
    def test_the_two_surfaces_are_aligned(self):
        problems = api_parity.verify()
        self.assertEqual(problems, [], "\n".join(problems))

    def test_flutter_facade_matches_capability_surface(self):
        problems = api_parity.verify_flutter()
        self.assertEqual(problems, [], "\n".join(problems))

    def test_a_key_is_in_exactly_one_table(self):
        declared = api_parity.mapping()
        overlap = set(declared) & set(api_parity.NO_COMMAND)
        self.assertEqual(overlap, set())
        double = set(api_parity.ALIGNED) & set(api_parity.RENAMED)
        self.assertEqual(double, set())

    def test_every_adapter_only_command_says_why(self):
        for command, reason in api_parity.ADAPTER_ONLY.items():
            with self.subTest(command=command):
                self.assertTrue(reason.strip())

    def test_snake_case_is_the_shared_word_order(self):
        self.assertEqual(
            api_parity.snake_case("beginReadCharacteristic"),
            "begin_read_characteristic",
        )
        self.assertEqual(
            api_parity.snake_case("beginAdoptPlatform"), "begin_adopt_platform"
        )
        self.assertEqual(api_parity.snake_case("initialize"), "initialize")

    def test_subscription_cancel_and_lane_detaches_are_mapped(self):
        declared = api_parity.mapping()
        self.assertEqual(declared["BlengSubscription.cancelEnable"], "cancel_operation")
        self.assertEqual(declared["BlengScan.detach"], "detach_scan")
        self.assertEqual(declared["BlengSubscription.detach"], "detach_subscription")
        self.assertEqual(
            declared["BlengCompanionPresence.detach"], "detach_companion_presence"
        )


class DriftDetectionTests(unittest.TestCase):
    """The gate must fail when one side moves, or it is only documentation."""

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        root = Path(self.temporary.name)
        self.specs = root / "specs"
        self.specs.mkdir()
        self.commands = root / "commands.txt"
        self.commands.write_text("initialize\nbegin_scan\n", encoding="utf-8")

    def spec(self, name: str, body: str) -> None:
        (self.specs / f"{name}.ts").write_text(
            f"export interface {name} {{\n{body}}}\n",
            encoding="utf-8",
        )

    def test_a_new_rn_method_without_a_row_fails(self):
        self.spec(
            "BlengCentral",
            "  initialize(): Promise<void>\n  beginScan(): void\n  beginMystery(): void\n",
        )
        problems = api_parity.verify(self.specs, self.commands)
        self.assertTrue(
            any("BlengCentral.beginMystery" in problem for problem in problems),
            problems,
        )

    def test_a_new_command_without_a_row_fails(self):
        self.commands.write_text(
            "initialize\nbegin_scan\nbegin_mystery\n", encoding="utf-8"
        )
        self.spec(
            "BlengCentral", "  initialize(): Promise<void>\n  beginScan(): void\n"
        )
        problems = api_parity.verify(self.specs, self.commands)
        self.assertTrue(
            any("begin_mystery" in problem for problem in problems), problems
        )

    def test_a_removed_method_leaves_a_stale_row(self):
        self.spec("BlengCentral", "  initialize(): Promise<void>\n")
        problems = api_parity.verify(self.specs, self.commands)
        self.assertTrue(
            any("BlengCentral.beginScan" in problem for problem in problems), problems
        )

    def test_an_aligned_entry_whose_name_drifted_fails(self):
        self.commands.write_text("initialize\nstart_scan\n", encoding="utf-8")
        self.spec(
            "BlengCentral", "  initialize(): Promise<void>\n  beginScan(): void\n"
        )
        problems = api_parity.verify(self.specs, self.commands)
        self.assertTrue(any("start_scan" in problem for problem in problems), problems)

    def test_a_missing_flutter_facade_method_fails(self):
        facade = Path(self.temporary.name) / "facade"
        facade.mkdir()
        (facade / "central.dart").write_text(
            "class BlengCentral {\n  Future<void> initialize() async {}\n}\n",
            encoding="utf-8",
        )
        problems = api_parity.verify_flutter(facade)
        self.assertTrue(
            any("BlengCentral.beginScan" in problem for problem in problems),
            problems,
        )


if __name__ == "__main__":
    unittest.main()
