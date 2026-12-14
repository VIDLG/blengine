"""Keep offline discovery complete and responsibility filters on the same test roots."""

import re
import unittest
from pathlib import Path

from tools.tests.support.recipes import ROOT, dry_run


def _test_command(recipe: str, *args: str) -> list[str]:
    (command,) = dry_run(recipe, *args, module="test", include_dependencies=True)
    return command[command.index("--") + 1 :] if "--test" in command else command


class DiscoveryTests(unittest.TestCase):
    def test_tooling_slices_only_change_the_filter(self) -> None:
        base = _test_command("tools")
        self.assertEqual(base[:4], ["python", "-m", "pytest", "tools/tests"])
        self.assertNotIn("-k", base)
        self.assertEqual(base[base.index("--dist") + 1], "loadfile")
        for recipe, pattern in (
            ("tools", "candidate and deadline"),
            ("tools-android-safety", "android_"),
            ("tools-lifecycle", "lifecycle"),
            ("tools-observed", "regression_"),
        ):
            with self.subTest(recipe=recipe):
                args = [pattern] if recipe == "tools" else []
                self.assertEqual(_test_command(recipe, *args), [*base, "-k", pattern])

    def test_fixture_includes_both_unittest_roots(self) -> None:
        # Peripheral helpers named test_* would be collected as cases by pytest.
        command = _test_command("tools-fixture")
        self.assertIn("unittest", " ".join(command))
        self.assertNotIn("pytest", command)
        for root in ("tools/tests", "tests/peripherals/nrf52840"):
            self.assertIn(root, " ".join(command))

    def test_verify_runs_abi_tests_once_and_compares_the_real_snapshots(self) -> None:
        commands = dry_run("verify", module="", include_dependencies=True)
        for name in ("test_api_parity", "test_api_snapshots"):
            visits = [
                cmd
                for cmd in commands
                if "tools/tests/abi" in cmd or f"tools.tests.abi.{name}" in cmd
            ]
            self.assertEqual(len(visits), 1, (name, visits))
        self.assertIn(["python", "-m", "tools.abi.snapshots", "check"], commands)

    def test_every_python_test_has_a_discovery_root_or_recipe(self) -> None:
        recipes = "\n".join(
            path.read_text(encoding="utf-8")
            for path in [ROOT / "justfile", *sorted((ROOT / "just").rglob("*.just"))]
        )
        roots = [
            Path("tools/tests"),
            *map(Path, re.findall(r"discover -s ([\w./-]+)", recipes)),
        ]
        excluded = {"tools/archive", "tests/archive", "tests/consumers", "tests/ffi"}
        unreachable = []
        for tree in ("tools", "tests"):
            for directory, children, files in (ROOT / tree).walk():
                relative = directory.relative_to(ROOT)
                # Skip build trees before descending into consumer SDK caches.
                children[:] = [
                    name
                    for name in children
                    if (relative / name).as_posix() not in excluded
                ]
                for name in files:
                    path = relative / name
                    if not path.match("test_*.py") or any(
                        path.is_relative_to(root) for root in roots
                    ):
                        continue
                    module = ".".join(path.with_suffix("").parts)
                    if module not in recipes and path.as_posix() not in recipes:
                        unreachable.append(path.as_posix())
        self.assertEqual(
            sorted(unreachable),
            [],
            "move uncollected tests under a discovery root or name them in a recipe",
        )
