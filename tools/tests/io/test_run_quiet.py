"""Regression tests for the opt-in terminal-free quiet runner."""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

RUNNER = Path(__file__).resolve().parents[3] / "tools/io/run_quiet.py"


class TestOutputTests(unittest.TestCase):
    def run_suite(
        self, directory: str, code: str, *, verbose: bool = False
    ) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [
                sys.executable,
                str(RUNNER),
                "--test",
                "--cwd",
                directory,
                str(Path(directory) / "suite.log"),
                "--",
                sys.executable,
                "-c",
                code,
            ],
            env={**os.environ, "BLENG_VERBOSE": str(verbose).lower()},
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )

    def test_cargo_sums_all_targets_even_if_the_last_suite_is_empty(self):
        with tempfile.TemporaryDirectory() as directory:
            result = self.run_suite(
                directory,
                "print('test result: ok. 11 passed; 0 failed; 2 ignored;'); print('x' * 70000); print('test result: ok. 3 passed; 0 failed; 1 ignored;'); print('test result: ok. 0 passed; 0 failed; 0 ignored;')",
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("14 passed, 3 ignored (3 suites)", result.stdout)

    def test_success_keeps_separate_complete_logs_and_one_line_per_run(self):
        with tempfile.TemporaryDirectory() as directory:
            for marker in ("first", "second"):
                result = self.run_suite(
                    directory,
                    f"print('{marker} output'); print('Ran 12 tests in 0.42s')",
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(len(result.stdout.splitlines()), 1)
                self.assertIn("Ran 12 tests", result.stdout)
                self.assertNotIn(f"{marker} output", result.stdout)
                log = Path(result.stdout.strip().split(" · ")[-1])
                self.assertIn(f"{marker} output", log.read_text())
            self.assertEqual(len(list(Path(directory).glob("*.log"))), 2)

    def test_failure_preserves_exit_code_case_and_full_log_despite_a_long_tail(self):
        with tempfile.TemporaryDirectory() as directory:
            result = self.run_suite(
                directory,
                "print('FAIL: test_expiry'); print('x' * 32000); print('end'); raise SystemExit(7)",
            )
            self.assertEqual(result.returncode, 7)
            self.assertIn("FAIL: test_expiry", result.stderr)
            self.assertIn("end", result.stderr)
            self.assertLess(len(result.stderr), 5000)
            (log,) = Path(directory).glob("*.log")
            self.assertIn("x" * 32000, log.read_text())

    def test_empty_selection_is_a_failure_even_in_verbose_mode(self):
        with tempfile.TemporaryDirectory() as directory:
            for verbose in (False, True):
                with self.subTest(verbose=verbose):
                    result = self.run_suite(
                        directory,
                        "import os; print(os.getcwd()); print('no tests ran'); raise SystemExit(5)",
                        verbose=verbose,
                    )
                    self.assertEqual(result.returncode, 5)
                    output = result.stdout if verbose else result.stderr
                    self.assertIn(str(Path(directory).resolve()), output)
                    self.assertIn("no tests ran", output)


@unittest.skipUnless(os.name == "posix", "process-group isolation requires POSIX")
class RunQuietTests(unittest.TestCase):
    def test_no_tty_closes_stdin_and_detaches_controlling_terminal(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "quiet.log"
            child_code = (
                "import os\n"
                "assert os.read(0, 1) == b''\n"
                "try:\n"
                "    os.open('/dev/tty', os.O_RDONLY)\n"
                "except OSError:\n"
                "    print('no controlling terminal')\n"
                "else:\n"
                "    raise AssertionError('child inherited a controlling terminal')\n"
            )
            result = subprocess.run(
                [
                    sys.executable,
                    str(RUNNER),
                    "--no-tty",
                    str(log),
                    "--",
                    sys.executable,
                    "-c",
                    child_code,
                ],
                capture_output=True,
                text=True,
                timeout=15,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("no controlling terminal", log.read_text(encoding="utf-8"))

    def test_no_tty_preserves_failure_and_log(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "quiet.log"
            result = subprocess.run(
                [
                    sys.executable,
                    str(RUNNER),
                    "--no-tty",
                    str(log),
                    "--",
                    sys.executable,
                    "-c",
                    "import sys; print('test failure'); sys.exit(7)",
                ],
                capture_output=True,
                text=True,
                timeout=15,
                check=False,
            )
            self.assertEqual(result.returncode, 7)
            self.assertIn("test failure", log.read_text(encoding="utf-8"))
            self.assertIn("test failure", result.stderr)

    def test_progress_preserves_quiet_logs_and_exit_status(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "quiet.log"
            result = subprocess.run(
                [
                    sys.executable,
                    str(RUNNER),
                    "--no-tty",
                    "--progress-seconds",
                    "1",
                    str(log),
                    "--",
                    sys.executable,
                    "-c",
                    "import time; print('private build detail'); time.sleep(2.2)",
                ],
                capture_output=True,
                text=True,
                timeout=10,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("quiet command running:", result.stdout)
            self.assertIn("elapsed=", result.stdout)
            self.assertNotIn("private build detail", result.stdout)
            self.assertIn("private build detail", log.read_text(encoding="utf-8"))

    def test_interrupt_terminates_detached_command(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "quiet.log"
            ready = Path(directory) / "ready"
            stopped = Path(directory) / "stopped"
            child_code = (
                "import signal, sys, time\n"
                "from pathlib import Path\n"
                f"ready = Path({str(ready)!r})\n"
                f"stopped = Path({str(stopped)!r})\n"
                "def stop(_signum, _frame):\n"
                "    stopped.write_text('terminated', encoding='utf-8')\n"
                "    sys.exit(0)\n"
                "signal.signal(signal.SIGTERM, stop)\n"
                "ready.write_text('ready', encoding='utf-8')\n"
                "time.sleep(60)\n"
            )
            runner = subprocess.Popen(
                [
                    sys.executable,
                    str(RUNNER),
                    "--no-tty",
                    str(log),
                    "--",
                    sys.executable,
                    "-c",
                    child_code,
                ],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
            )
            try:
                deadline = time.monotonic() + 10
                while not ready.exists() and time.monotonic() < deadline:
                    self.assertIsNone(
                        runner.poll(), "quiet runner exited before starting its child"
                    )
                    time.sleep(0.05)
                self.assertTrue(ready.exists(), "detached command never started")
                runner.terminate()
                _, stderr = runner.communicate(timeout=10)
                self.assertEqual(runner.returncode, 128 + 15, stderr)
                deadline = time.monotonic() + 5
                while not stopped.exists() and time.monotonic() < deadline:
                    time.sleep(0.05)
                self.assertTrue(stopped.exists(), "detached command was left running")
            finally:
                if runner.poll() is None:
                    runner.kill()
                    runner.communicate(timeout=5)

    def test_sigterm_during_install_teardown_and_restore_never_orphans_or_leaks_handler(
        self,
    ) -> None:
        import signal
        from unittest.mock import MagicMock, patch

        from tools.io import run_quiet

        orig_handler = signal.getsignal(signal.SIGTERM)
        real_signal = signal.signal

        # 1. SIGTERM arriving during handler installation (before original_term is stored)
        #    is deferred, skips spawning Popen, restores original_term, and exits 143.
        def _signal_with_term_on_install(sig: int, handler: object) -> object:
            prev = real_signal(sig, handler)
            if sig == signal.SIGTERM and callable(handler):
                signal.raise_signal(signal.SIGTERM)
            return prev

        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "install.log"
            with (
                log.open("w", encoding="utf-8") as stream,
                patch.object(
                    run_quiet.signal,
                    "signal",
                    side_effect=_signal_with_term_on_install,
                ),
                patch.object(run_quiet.subprocess, "Popen") as popen_mock,
                self.assertRaises(SystemExit) as ctx,
            ):
                run_quiet._run_without_terminal(["true"], stream)
            self.assertEqual(ctx.exception.code, 128 + int(signal.SIGTERM))
            popen_mock.assert_not_called()
            self.assertIs(signal.getsignal(signal.SIGTERM), orig_handler)

        # 2. A second SIGTERM arriving inside except's `signal.signal(SIGTERM, SIG_IGN)` wrapper
        #    must NOT abort PGID teardown or leave SIGTERM unrestored.
        def _signal_with_term_on_ign(sig: int, handler: object) -> object:
            if sig == signal.SIGTERM and handler == signal.SIG_IGN:
                signal.raise_signal(signal.SIGTERM)
            return real_signal(sig, handler)

        fake_proc = MagicMock()
        fake_proc.pid = 424242
        alive = {"running": True}

        def _poll() -> int | None:
            return None if alive["running"] else 0

        def _wait(timeout: float | None = None) -> int:
            del timeout
            if not killpg_mock.called:
                raise SystemExit(128 + int(signal.SIGTERM))
            alive["running"] = False
            return 0

        def _killpg(_pid: int, sig: int) -> None:
            if sig == signal.SIGTERM:
                alive["running"] = False
            elif sig == 0 and not alive["running"]:
                raise ProcessLookupError

        fake_proc.poll.side_effect = _poll
        fake_proc.wait.side_effect = _wait
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "ign.log"
            with (
                log.open("w", encoding="utf-8") as stream,
                patch.object(
                    run_quiet.signal, "signal", side_effect=_signal_with_term_on_ign
                ),
                patch.object(run_quiet.subprocess, "Popen", return_value=fake_proc),
                patch.object(
                    run_quiet.os, "killpg", side_effect=_killpg
                ) as killpg_mock,
                self.assertRaises(SystemExit) as ctx2,
            ):
                run_quiet._run_without_terminal(["sleep", "60"], stream)
            self.assertEqual(ctx2.exception.code, 128 + int(signal.SIGTERM))
            self.assertTrue(
                any(
                    call.args == (424242, signal.SIGTERM)
                    for call in killpg_mock.call_args_list
                ),
                f"expected PGID SIGTERM in {killpg_mock.call_args_list}",
            )
            self.assertIs(signal.getsignal(signal.SIGTERM), orig_handler)

        # 3. SIGTERM arriving during normal-exit restore restores original_term and exits 143.
        def _signal_with_term_on_restore(sig: int, handler: object) -> object:
            if sig == signal.SIGTERM and handler is orig_handler:
                signal.raise_signal(signal.SIGTERM)
            return real_signal(sig, handler)

        ok_proc = MagicMock()
        ok_proc.pid = 424243
        ok_proc.wait.return_value = 0
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "restore.log"
            with (
                log.open("w", encoding="utf-8") as stream,
                patch.object(
                    run_quiet.signal,
                    "signal",
                    side_effect=_signal_with_term_on_restore,
                ),
                patch.object(run_quiet.subprocess, "Popen", return_value=ok_proc),
                self.assertRaises(SystemExit) as ctx3,
            ):
                run_quiet._run_without_terminal(["true"], stream)
            self.assertEqual(ctx3.exception.code, 128 + int(signal.SIGTERM))
            self.assertIs(signal.getsignal(signal.SIGTERM), orig_handler)


if __name__ == "__main__":
    unittest.main()
