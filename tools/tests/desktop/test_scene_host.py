"""Unit tests for the thin macOS desktop scene host launcher."""

from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from tools.desktop import scene_host


class _FakeProcess:
    def __init__(self, returncode: int, log: bytes = b"ok\n") -> None:
        self.returncode = returncode
        self._log = log

    def communicate(self, timeout: float | None = None) -> tuple[bytes, None]:
        del timeout
        return self._log, None


class SceneHostTests(unittest.TestCase):
    def test_run_host_raises_on_nonzero_exit_and_writes_log(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            plan = {"scene": "radio-connect", "run_id": "run-1", "steps": []}
            with (
                mock.patch.object(
                    scene_host.host_command,
                    "start",
                    return_value=_FakeProcess(returncode=2, log=b"boom\n"),
                ),
                self.assertRaisesRegex(RuntimeError, "scene host exited 2"),
            ):
                scene_host.run_host(root, root / "bin", plan, browser=False)
            self.assertEqual((root / "host.log").read_bytes(), b"boom\n")

    def test_run_host_browser_mode_rejects_mismatched_receipt(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            plan = {"scene": "radio-connect", "run_id": "run-1", "steps": []}
            (root / "receipt.json").write_text(
                json.dumps(
                    {
                        "plan": plan,
                        "receipt": {"scene": "radio-connect", "run_id": "wrong"},
                    }
                ),
                encoding="utf-8",
            )
            with (
                mock.patch.object(
                    scene_host.host_command,
                    "start",
                    return_value=_FakeProcess(returncode=0),
                ),
                self.assertRaisesRegex(RuntimeError, "browser ran a different scene"),
            ):
                scene_host.run_host(root, root / "bin", plan, browser=True)

    def test_run_host_browser_mode_rejects_unverified_or_incomplete_verdict(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            plan = {
                "scene": "radio-connect",
                "run_id": "run-1",
                "steps": [{"op": "sleep", "ms": 1}],
            }
            (root / "receipt.json").write_text(
                json.dumps(
                    {
                        "plan": plan,
                        "receipt": {
                            "scene": "radio-connect",
                            "run_id": "run-1",
                            "verdict": "passed",
                            "steps_executed": 0,
                        },
                    }
                ),
                encoding="utf-8",
            )
            with (
                mock.patch.object(
                    scene_host.host_command,
                    "start",
                    return_value=_FakeProcess(returncode=0),
                ),
                self.assertRaisesRegex(
                    RuntimeError, "browser receipt did not prove complete pass"
                ),
            ):
                scene_host.run_host(root, root / "bin", plan, browser=True)


if __name__ == "__main__":
    unittest.main()
