"""Run a bounded command with full logs on disk and concise failure output."""

from __future__ import annotations

import argparse
import os
import re
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from types import FrameType
from typing import TextIO, cast

FAILURE_TAIL_LINES = 160
TEST_TAIL_LINES = 24
TEST_TAIL_BYTES = 4096
_ANSI = re.compile(r"\x1b\[[0-9;]*m")
# Presentation only. Child exit status is authoritative, including an empty pytest selection.
_TEST_RESULT = re.compile(
    r"^(?:Ran \d+ tests? in |OK \(|Tests\s*:?\s+\d+ |\d+ (?:passed|skipped|xfailed)\b|"
    r"\S+ \+\d+.*All tests passed!)"
)
_LIBTEST = re.compile(r"^test result: ok\. (\d+) passed; \d+ failed; (\d+) ignored;")


def _tail(log: Path, limit: int) -> list[str]:
    with log.open("rb") as stream:
        size = stream.seek(0, os.SEEK_END)
        stream.seek(max(0, size - limit))
        return stream.read().decode("utf-8", errors="replace").splitlines()


def _test_summary(log: Path) -> str:
    # Cargo emits one libtest summary per target. Earlier targets may be far outside the tail.
    passed = ignored = suites = 0
    results: list[str] = []
    with log.open(encoding="utf-8", errors="replace") as stream:
        for line in stream:
            text = _ANSI.sub("", line[:240]).strip()
            if match := _LIBTEST.match(text):
                passed += int(match[1])
                ignored += int(match[2])
                suites += 1
            elif _TEST_RESULT.match(text):
                results.append(text[:150])
                results = results[-2:]
    if suites:
        return f"{passed} passed, {ignored} ignored ({suites} suites)"
    return " · ".join(results)


def _test_failure(log: Path) -> list[str]:
    tail = _tail(log, TEST_TAIL_BYTES)[-TEST_TAIL_LINES:]
    # A long traceback or the duration table can push the failing case out of the tail.
    cases: list[str] = []
    with log.open(encoding="utf-8", errors="replace") as stream:
        for line in stream:
            head = _ANSI.sub("", line[:220]).strip()
            if (
                (
                    head.startswith(
                        ("FAIL:", "ERROR:", "FAIL ", "FAILED ", "ERROR ", "error[")
                    )
                    or (head.startswith("test ") and head.endswith(" ... FAILED"))
                )
                and head not in cases
                and head not in tail
            ):
                cases.append(head)
                if len(cases) == 4:
                    break
    return cases + tail[-(TEST_TAIL_LINES - len(cases)) :]


def _run_without_terminal(
    command: list[str], output: TextIO, *, progress_seconds: int = 0
) -> int:
    # Defer raising during handler install, child spawn, and teardown/restore so
    # Python's `signal.signal()` wrapper never aborts cleanup or leaves SIGTERM unrestored.
    defer_term = True
    pending_term: int | None = None

    def stop_on_term(signum: int, _frame: FrameType | None) -> None:
        nonlocal defer_term, pending_term
        if defer_term:
            pending_term = signum
            return
        defer_term = True
        raise SystemExit(128 + signum)

    started = time.monotonic()
    original_term = None
    process: subprocess.Popen[str] | None = None
    returncode = 0
    try:
        original_term = signal.signal(signal.SIGTERM, stop_on_term)
        if pending_term is not None:
            raise SystemExit(128 + pending_term)
        try:
            process = subprocess.Popen(
                command,
                stdin=subprocess.DEVNULL,
                stdout=output,
                stderr=subprocess.STDOUT,
                text=True,
                start_new_session=True,
            )
            while True:
                try:
                    defer_term = False
                    try:
                        if pending_term is not None:
                            raise SystemExit(128 + pending_term)
                        returncode = process.wait(timeout=progress_seconds or None)
                    finally:
                        defer_term = True
                    break
                except subprocess.TimeoutExpired:
                    print(
                        f"quiet command running: {command[0]} "
                        f"elapsed={time.monotonic() - started:.0f}s "
                        f"pid={process.pid} (full log: {output.name})",
                        flush=True,
                    )
        except BaseException:
            # Suppress a second SIGTERM while draining the child process group so we
            # always reach SIGKILL and reap instead of orphaning detached builds or grandchildren.
            defer_term = True
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
            if process is not None:

                def _group_alive() -> bool:
                    try:
                        os.killpg(process.pid, 0)
                    except ProcessLookupError:
                        return False
                    except PermissionError:
                        return True
                    return True

                if process.poll() is None or _group_alive():
                    try:
                        os.killpg(process.pid, signal.SIGTERM)
                    except OSError:
                        pass
                    deadline = time.monotonic() + 5.0
                    if process.poll() is None:
                        try:
                            process.wait(timeout=max(0.1, deadline - time.monotonic()))
                        except subprocess.TimeoutExpired:
                            pass
                    while _group_alive() and time.monotonic() < deadline:
                        time.sleep(0.05)
                    if process.poll() is None or _group_alive():
                        try:
                            os.killpg(process.pid, signal.SIGKILL)
                        except OSError:
                            pass
                        if process.poll() is None:
                            try:
                                process.wait(timeout=5)
                            except subprocess.TimeoutExpired:
                                pass
            raise
    finally:
        defer_term = True
        if original_term is not None:
            signal.signal(signal.SIGTERM, original_term)
    if pending_term is not None:
        raise SystemExit(128 + pending_term)
    return returncode


def main() -> int:
    parser = argparse.ArgumentParser()
    _ = parser.add_argument(
        "--no-tty",
        action="store_true",
        help="close stdin and detach the command from the terminal (macOS/POSIX)",
    )
    _ = parser.add_argument(
        "--progress-seconds",
        type=int,
        default=0,
        help="emit one running-status line per interval; 0 disables (requires --no-tty)",
    )
    _ = parser.add_argument(
        "--test",
        action="store_true",
        help="print a compact test result and retain per-run logs",
    )
    _ = parser.add_argument(
        "--cwd", type=Path, help="working directory of the test process"
    )
    _ = parser.add_argument("log", type=Path)
    _ = parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()

    log = cast(Path, args.log)
    command = cast(list[str], args.command)
    if command[:1] == ["--"]:
        command = command[1:]
    if not command:
        raise SystemExit("a command is required after --")
    if args.no_tty and os.name != "posix":
        parser.error("--no-tty requires POSIX process groups")
    if args.progress_seconds < 0 or (args.progress_seconds and not args.no_tty):
        parser.error("--progress-seconds must be nonnegative and requires --no-tty")

    if args.test and args.no_tty:
        parser.error("--test and --no-tty use different output policies")
    if args.cwd and not args.test:
        parser.error("--cwd requires --test")
    if args.test and os.environ.get("BLENG_VERBOSE") == "true":
        return subprocess.run(command, cwd=args.cwd, check=False).returncode

    log.parent.mkdir(parents=True, exist_ok=True)
    started = time.monotonic()
    # Concurrent filters must never truncate one another's evidence.
    with (
        tempfile.NamedTemporaryFile(
            mode="w",
            encoding="utf-8",
            dir=log.parent,
            prefix=log.stem + "-",
            suffix=".log",
            delete=False,
        )
        if args.test
        else log.open("w", encoding="utf-8")
    ) as output:
        if args.test:
            log = log.parent / Path(output.name).name
        if args.no_tty:
            returncode = _run_without_terminal(
                command, output, progress_seconds=args.progress_seconds
            )
        else:
            returncode = subprocess.run(
                command,
                cwd=args.cwd,
                stdout=output,
                stderr=subprocess.STDOUT,
                text=True,
                check=False,
            ).returncode

    if returncode != 0:
        if args.test:
            lines = _test_failure(log)
            print(f"FAIL (exit {returncode}) · {log}", file=sys.stderr)
        else:
            lines = log.read_text(encoding="utf-8", errors="replace").splitlines()[
                -FAILURE_TAIL_LINES:
            ]
            print(
                f"quiet command failed with exit code {returncode}; last {len(lines)} lines from {log}:",
                file=sys.stderr,
            )
        print("\n".join(lines), file=sys.stderr)
        return returncode

    if args.test:
        result = _test_summary(log) or f"{time.monotonic() - started:.1f}s"
        print(f"PASS {args.log.stem} · {result} · {log}")
    else:
        print(f"quiet command passed: {command[0]} (full log: {log})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
