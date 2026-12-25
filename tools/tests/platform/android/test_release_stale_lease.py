"""Contract for the bounded stale-phone-lease release entry."""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from tools.platform.android import release_stale_lease as entry

DEVICE = "TESTPHYSICAL42"
RUN = "12345678-1234-4234-8234-123456789abc"


class StaleLeaseReleaseTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.root.mkdir(exist_ok=True)
        self.lock = self.root / entry.hashlib.sha256(DEVICE.encode()).hexdigest()

    def write_owner(self, *, pid: int, run_id: str = RUN) -> None:
        self.lock.mkdir(mode=0o700)
        (self.lock / "owner.json").write_text(
            json.dumps({"device": DEVICE, "run_id": run_id, "host_pid": pid}),
            encoding="utf-8",
        )

    @staticmethod
    def dead_pid() -> int:
        """A pid that existed and is gone (a reaped child), never a live process."""
        # The parallel test runner has threads; never fork into Python code here.
        with subprocess.Popen([sys.executable, "-I", "-S", "-c", "pass"]) as child:
            child.wait(timeout=10)
        try:
            os.kill(child.pid, 0)
        except ProcessLookupError:
            return child.pid
        raise RuntimeError("the reaped child's PID was reused")

    def test_releases_a_dead_owner_and_keeps_the_receipt(self):
        pid = self.dead_pid()
        self.write_owner(pid=pid)
        owner = (self.lock / "owner.json").read_bytes()
        receipt = entry.release_stale(
            device=DEVICE, expected_run_id=RUN, lock_root=self.root
        )
        self.assertFalse(self.lock.exists())
        self.assertEqual(receipt["host_pid"], pid)
        self.assertEqual(
            receipt["owner_sha256"], entry.hashlib.sha256(owner).hexdigest()
        )
        published = json.loads(
            (self.root / f"stale-release-{RUN}.json").read_text(encoding="utf-8")
        )
        self.assertEqual(published, receipt)

    def test_refuses_a_live_owner(self):
        self.write_owner(pid=os.getpid())
        with self.assertRaisesRegex(RuntimeError, "still running"):
            entry.release_stale(device=DEVICE, expected_run_id=RUN, lock_root=self.root)
        self.assertTrue((self.lock / "owner.json").is_file())

    def test_refuses_a_different_run_id(self):
        self.write_owner(pid=self.dead_pid())
        other = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
        with self.assertRaisesRegex(RuntimeError, "differs"):
            entry.release_stale(
                device=DEVICE, expected_run_id=other, lock_root=self.root
            )
        self.assertTrue((self.lock / "owner.json").is_file())

    def test_refuses_non_canonical_run_id_and_symlink_or_oversized_owner(self):
        self.write_owner(pid=self.dead_pid())
        for bad_run in ("other-run", "../escape", RUN.upper()):
            with self.assertRaises(ValueError):
                entry.release_stale(
                    device=DEVICE, expected_run_id=bad_run, lock_root=self.root
                )
        # Symlinked lock_root is refused.
        link_root = self.root.parent / f"{self.root.name}-link"
        link_root.symlink_to(self.root)
        try:
            with self.assertRaisesRegex(RuntimeError, "no phone lease"):
                entry.release_stale(
                    device=DEVICE, expected_run_id=RUN, lock_root=link_root
                )
        finally:
            link_root.unlink(missing_ok=True)
        # Oversized owner.json is refused.
        (self.lock / "owner.json").write_bytes(b" " * (entry.MAX_OWNER_BYTES + 1))
        with self.assertRaisesRegex(RuntimeError, "size limit"):
            entry.release_stale(device=DEVICE, expected_run_id=RUN, lock_root=self.root)
        # Symlinked owner.json is refused.
        target = self.root / "real-owner.json"
        target.write_text("{}", encoding="utf-8")
        (self.lock / "owner.json").unlink()
        (self.lock / "owner.json").symlink_to(target)
        with self.assertRaisesRegex(RuntimeError, "single regular file"):
            entry.release_stale(device=DEVICE, expected_run_id=RUN, lock_root=self.root)
        # FIFO owner.json fails fast without blocking on O_RDONLY.
        (self.lock / "owner.json").unlink()
        os.mkfifo(self.lock / "owner.json")
        with self.assertRaisesRegex(RuntimeError, "single regular file"):
            entry.release_stale(device=DEVICE, expected_run_id=RUN, lock_root=self.root)
        # Out-of-range host_pid (> pid_t max) fails cleanly instead of OverflowError.
        (self.lock / "owner.json").unlink()
        (self.lock / "owner.json").write_text(
            json.dumps({"device": DEVICE, "run_id": RUN, "host_pid": 1 << 40}),
            encoding="utf-8",
        )
        with self.assertRaisesRegex(RuntimeError, "not this device's"):
            entry.release_stale(device=DEVICE, expected_run_id=RUN, lock_root=self.root)

    def test_refuses_unexpected_entries(self):
        self.write_owner(pid=self.dead_pid())
        (self.lock / "foreign.json").write_text("{}", encoding="utf-8")
        with self.assertRaisesRegex(RuntimeError, "unexpected entries"):
            entry.release_stale(device=DEVICE, expected_run_id=RUN, lock_root=self.root)
        self.assertTrue((self.lock / "owner.json").is_file())

    def test_missing_lease_is_not_a_silent_success(self):
        with self.assertRaisesRegex(RuntimeError, "no phone lease"):
            entry.release_stale(device=DEVICE, expected_run_id=RUN, lock_root=self.root)

    def test_failed_rmdir_leaves_no_false_released_receipt_and_allows_retry(self):
        from unittest.mock import patch

        pid = self.dead_pid()
        self.write_owner(pid=pid)
        original_owner = (self.lock / "owner.json").read_bytes()
        with (
            patch.object(entry.os, "rmdir", side_effect=OSError("EBUSY")),
            self.assertRaisesRegex(OSError, "EBUSY"),
        ):
            entry.release_stale(device=DEVICE, expected_run_id=RUN, lock_root=self.root)
        # Lock and owner.json must be restored, and no final or temp release receipt may remain.
        self.assertTrue((self.lock / "owner.json").is_file())
        self.assertEqual((self.lock / "owner.json").read_bytes(), original_owner)
        self.assertFalse((self.root / f"stale-release-{RUN}.json").exists())
        self.assertEqual(list(self.root.glob(".stale-release-*.tmp")), [])

        # Retry after transient rmdir failure clears must succeed cleanly.
        receipt = entry.release_stale(
            device=DEVICE, expected_run_id=RUN, lock_root=self.root
        )
        self.assertEqual(receipt["status"], "released")
        self.assertFalse(self.lock.exists())
        self.assertTrue((self.root / f"stale-release-{RUN}.json").is_file())


if __name__ == "__main__":
    unittest.main()
