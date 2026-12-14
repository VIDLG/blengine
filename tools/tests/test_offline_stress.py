import subprocess
import unittest
from unittest.mock import patch

from tools.offline_stress import run_group


class OfflineStressTests(unittest.TestCase):
    @patch("tools.offline_stress.subprocess.run")
    def test_only_named_ignored_tests_run_and_order_does_not_matter(self, run):
        run.return_value = subprocess.CompletedProcess(
            [], 0, "test b::two ... ok\ntest a::one ... ok\n"
        )
        run_group(["-p", "bleng"], "a::one", "b::two")
        run.assert_called_once()
        command = run.call_args.args[0]
        self.assertIn("--ignored", command)
        self.assertEqual(command[command.index("--exact") + 1 :], ["a::one", "b::two"])

    @patch("tools.offline_stress.subprocess.run")
    def test_missing_filters_cannot_pass_even_when_cargo_succeeds(self, run):
        for output in (
            "running 0 tests\n",
            "test one ... ok\nsuccesses:\ntest two ... ok\n",
            "test one ... ok\ntest other ... ok\n",
        ):
            with self.subTest(output=output), self.assertRaises(RuntimeError):
                run.return_value = subprocess.CompletedProcess([], 0, output)
                run_group([], "one", "two")

    @patch("tools.offline_stress.subprocess.run")
    def test_empty_filters_never_start_cargo(self, run):
        with self.assertRaises(ValueError):
            run_group([])
        run.assert_not_called()

    @patch("tools.offline_stress.subprocess.run")
    def test_cargo_failure_is_fatal_even_with_pass_lines(self, run):
        run.return_value = subprocess.CompletedProcess([], 101, "test one ... ok\n")
        with self.assertRaises(subprocess.CalledProcessError):
            run_group([], "one")
