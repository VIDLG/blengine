"""Observation lease boundaries on temporary files; no phone, App or radio I/O."""

from __future__ import annotations

import copy
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest
from collections.abc import Callable
from pathlib import Path
from unittest.mock import Mock, patch

from tools.platform.ios import radio_lease as api

DEVICE = "00008110-001234567890ABCD"
RUN = "12345678-1234-4234-8234-123456789abc"


class IosObservationLeaseTests(unittest.TestCase):
    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.counter = 0

    def lease(self, *, scope: str | None = None) -> api.IosRadioLease:
        self.counter += 1
        directory = self.root / str(self.counter)
        directory.mkdir()
        return api.IosRadioLease(
            DEVICE,
            RUN,
            directory / "lease.json",
            lock_root=directory / "locks",
            scope=api.SCAN_OBSERVATION_SCOPE if scope is None else scope,
        )

    def journal(self, lease: api.IosRadioLease) -> dict:
        return json.loads(lease.path.read_bytes())

    def assert_terminal(self, lease: api.IosRadioLease) -> None:
        with self.assertRaises(RuntimeError):
            lease.require_owner()
        with self.assertRaises(RuntimeError):
            lease.acquire()
        before = copy.deepcopy(lease.document)
        finalizer = Mock()
        self.assertTrue(lease.finish_observation(None, finalize_owned=finalizer))
        finalizer.assert_not_called()
        self.assertEqual(lease.document, before)

    def test_successful_owned_finalization_releases_without_erasing_primary(
        self,
    ) -> None:
        self.assertEqual(api.SCAN_OBSERVATION_SCOPE, "ios-formal-scan-phone-owner")
        for primary in (None, RuntimeError("scan failed"), KeyboardInterrupt()):
            with self.subTest(primary=primary):
                lease = self.lease()
                lease.acquire()
                held = self.journal(lease)
                self.assertEqual(held["status"], "held")
                self.assertIsNone(held["primary_error"])
                self.assertEqual(held["cleanup_errors"], [])
                called = []

                def finalize(
                    *, lease: api.IosRadioLease = lease, called: list[bool] = called
                ) -> None:
                    lease.require_owner()
                    self.assertEqual(self.journal(lease)["status"], "held")
                    called.append(True)

                self.assertEqual(
                    lease.finish_observation(primary, finalize_owned=finalize), []
                )
                self.assertEqual(called, [True])
                journal = self.journal(lease)
                self.assertEqual(set(journal), set(held))
                self.assertEqual(journal["status"], "released")
                self.assertIsNotNone(journal["released_monotonic"])
                self.assertEqual(journal["cleanup_errors"], [])
                self.assertIsNone(journal["error"])
                expected = (
                    None if primary is None else f"{type(primary).__name__}: {primary}"
                )
                self.assertEqual(journal["primary_error"], expected)
                self.assertEqual(journal["restoration"], "unverified")
                self.assertIsNone(journal["control_sha256"])
                self.assertNotIn("resource_zero", journal)
                self.assertNotIn("restored", journal)
                self.assertFalse(lease.lock.exists())
                self.assert_terminal(lease)

    def test_callback_is_required_and_missing_argument_preserves_ownership(
        self,
    ) -> None:
        lease = self.lease()
        lease.acquire()
        with self.assertRaises(TypeError):
            lease.finish_observation(None)
        lease.require_owner()
        self.assertFalse(lease.finished)
        self.assertEqual(
            lease.finish_observation(None, finalize_owned=lambda: None), []
        )

    def test_finalizer_failure_quarantines_and_keeps_primary_separate(self) -> None:
        for failure in (RuntimeError("owned cleanup failed"), KeyboardInterrupt()):
            with self.subTest(failure=failure):
                lease = self.lease()
                lease.acquire()
                owner = (lease.lock / "owner.json").read_bytes()
                finalizer = Mock(side_effect=failure)
                errors = lease.finish_observation(
                    ValueError("original scan failure"), finalize_owned=finalizer
                )
                finalizer.assert_called_once_with()
                self.assertTrue(errors)
                self.assertTrue(any(type(failure).__name__ in row for row in errors))
                journal = self.journal(lease)
                self.assertEqual(journal["status"], "quarantined")
                self.assertIsNone(journal["released_monotonic"])
                self.assertEqual(
                    journal["primary_error"], "ValueError: original scan failure"
                )
                self.assertEqual(journal["cleanup_errors"], errors)
                self.assertNotIn("original scan failure", journal["error"])
                self.assertEqual((lease.lock / "owner.json").read_bytes(), owner)
                self.assert_terminal(lease)

    def test_owner_drift_before_and_after_callback_never_deletes_foreign_owner(
        self,
    ) -> None:
        for timing in ("before", "after"):
            for drift in ("raw", "nonce", "inode", "directory", "root"):
                with self.subTest(timing=timing, drift=drift):
                    lease = self.lease()
                    lease.acquire()
                    owner = lease.lock / "owner.json"
                    raw = owner.read_bytes()

                    def replace_owner(
                        *,
                        drift: str = drift,
                        raw: bytes = raw,
                        owner: Path = owner,
                        lease: api.IosRadioLease = lease,
                    ) -> None:
                        if drift in ("raw", "nonce"):
                            value = json.loads(raw)
                            value["owner_nonce" if drift == "nonce" else "run_id"] = (
                                "foreign"
                            )
                            owner.write_text(json.dumps(value))
                        elif drift == "inode":
                            owner.rename(lease.lock / "old-owner")
                            owner.write_bytes(raw)
                            (lease.lock / "old-owner").unlink()
                        else:
                            directory = (
                                lease.lock if drift == "directory" else lease.lock_root
                            )
                            directory.rename(
                                directory.with_name(directory.name + "-old")
                            )
                            lease.lock.mkdir(parents=True)
                            owner.write_bytes(raw)

                    if timing == "before":
                        replace_owner()
                    finalizer = Mock(
                        side_effect=replace_owner if timing == "after" else None
                    )
                    errors = lease.finish_observation(
                        RuntimeError("scan failure"), finalize_owned=finalizer
                    )
                    self.assertTrue(errors)
                    self.assertEqual(finalizer.call_count, int(timing == "after"))
                    self.assertTrue(owner.is_file())
                    foreign = owner.read_bytes()
                    if drift in ("raw", "nonce"):
                        self.assertEqual(
                            json.loads(foreign)[
                                "owner_nonce" if drift == "nonce" else "run_id"
                            ],
                            "foreign",
                        )
                    else:
                        self.assertEqual(foreign, raw)
                    journal = self.journal(lease)
                    self.assertEqual(journal["status"], "quarantined")
                    self.assertIsNone(journal["released_monotonic"])
                    self.assertEqual(
                        journal["primary_error"], "RuntimeError: scan failure"
                    )
                    self.assertEqual(journal["cleanup_errors"], errors)
                    self.assert_terminal(lease)
                    self.assertEqual(owner.read_bytes(), foreign)

    def test_publication_and_rmdir_failures_never_leave_released_evidence(self) -> None:
        for failure in ("publication", "rmdir", "both", "all-publications"):
            with self.subTest(failure=failure):
                lease = self.lease()
                lease.acquire()
                owner = (lease.lock / "owner.json").read_bytes()
                publish = lease._publish
                rmdir = api.os.rmdir
                finalizer = Mock()

                def failing_publish(
                    *,
                    failure: str = failure,
                    lease: api.IosRadioLease = lease,
                    publish: Callable[[], None] = publish,
                ) -> None:
                    if failure == "all-publications" or (
                        failure == "publication"
                        and lease.document["status"] == "released"
                    ):
                        raise OSError("journal unavailable")
                    if failure == "both" and lease.document["status"] == "quarantined":
                        raise OSError("quarantine unavailable")
                    publish()

                def failing_rmdir(
                    path: str,
                    *,
                    dir_fd: int | None = None,
                    failure: str = failure,
                    lease: api.IosRadioLease = lease,
                    rmdir: Callable[..., None] = rmdir,
                ) -> None:
                    if path == lease.lock.name and failure in ("rmdir", "both"):
                        raise OSError("release denied")
                    rmdir(path, dir_fd=dir_fd)

                with (
                    patch.object(lease, "_publish", side_effect=failing_publish),
                    patch.object(api.os, "rmdir", side_effect=failing_rmdir),
                ):
                    errors = lease.finish_observation(
                        RuntimeError("original failure"), finalize_owned=finalizer
                    )
                finalizer.assert_called_once_with()
                self.assertTrue(errors)
                self.assertEqual(lease.document["status"], "quarantined")
                self.assertEqual(lease.document["cleanup_errors"], errors)
                self.assertEqual(
                    lease.document["primary_error"], "RuntimeError: original failure"
                )
                self.assertIsNone(lease.document["released_monotonic"])
                self.assertEqual((lease.lock / "owner.json").read_bytes(), owner)
                if lease.path.exists():
                    self.assertNotEqual(self.journal(lease)["status"], "released")
                if failure in ("publication", "rmdir"):
                    self.assertEqual(self.journal(lease), lease.document)
                if failure == "both":
                    self.assertTrue(any("release denied" in row for row in errors))
                    self.assertTrue(
                        any("quarantine unavailable" in row for row in errors)
                    )
                    self.assertFalse(lease.path.exists())
                self.assert_terminal(lease)

    def test_unacquired_finish_does_not_invoke_callback_or_consume_attempt(
        self,
    ) -> None:
        lease = self.lease()
        finalizer = Mock()
        self.assertTrue(lease.finish_observation(None, finalize_owned=finalizer))
        finalizer.assert_not_called()
        self.assertFalse(lease.path.exists())
        self.assertFalse(lease.lock.exists())
        self.assertFalse(lease.finished)
        with self.assertRaises(RuntimeError):
            lease.require_owner()
        lease.acquire()
        self.assertEqual(lease.finish_observation(None, finalize_owned=finalizer), [])
        finalizer.assert_called_once_with()
        self.assert_terminal(lease)

    def test_case_aliases_contend_for_same_physical_lock(self) -> None:
        lease = self.lease()
        lease.acquire()
        raw = (lease.lock / "owner.json").read_bytes()
        competitor = api.IosRadioLease(
            DEVICE.lower(),
            RUN,
            lease.path.with_name("competitor.json"),
            lock_root=lease.lock_root,
            scope=api.SCAN_OBSERVATION_SCOPE,
        )
        self.assertEqual(lease.device, competitor.device)
        self.assertEqual(lease.lock, competitor.lock)
        with self.assertRaises(FileExistsError):
            competitor.acquire()
        self.assertEqual((lease.lock / "owner.json").read_bytes(), raw)
        lease.require_owner()


class ObservationQuarantineArchiveTests(unittest.TestCase):
    """A quarantined App-observation lease is reversible without faking radio proof."""

    device = DEVICE
    run_id = RUN

    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.locks = self.root / "locks"
        self.output = self.root / "archive"

    def _dead_pid(self) -> int:
        proc = subprocess.Popen([sys.executable, "-c", ""])
        proc.wait()
        return proc.pid

    def quarantined(self, *, host_pid: int | None = None) -> api.IosRadioLease:
        directory = self.root / "attempt"
        directory.mkdir(exist_ok=True)
        recorded_pid = self._dead_pid() if host_pid is None else host_pid
        with patch.object(api.os, "getpid", return_value=recorded_pid):
            lease = api.IosRadioLease(
                self.device,
                self.run_id,
                directory / "phone.json",
                lock_root=self.locks,
                scope=api.SCAN_OBSERVATION_SCOPE,
            )
            lease.acquire()

            def refuse() -> None:
                raise RuntimeError("synthetic unbound App owner")

            errors = lease.finish_observation(
                RuntimeError("synthetic scan failure"), finalize_owned=refuse
            )
        self.assertTrue(errors)
        assert lease.document["status"] == "quarantined"
        return lease

    def archive(self, lease: api.IosRadioLease, **changes: object) -> Path:
        values = {
            "journal": lease.path,
            "output": self.output,
            "owner_sha256": hashlib.sha256(
                (lease.lock / "owner.json").read_bytes()
            ).hexdigest(),
            "journal_sha256": hashlib.sha256(lease.path.read_bytes()).hexdigest(),
            "authorize_archive": True,
            "lock_root": self.locks,
        }
        values.update(changes)
        return api.archive_observation_owner(self.device, **values)

    def test_archive_frees_the_device_and_preserves_every_original_byte(self) -> None:
        lease = self.quarantined()
        journal = lease.path.read_bytes()
        owner = (lease.lock / "owner.json").read_bytes()

        receipt = self.archive(lease)

        document = json.loads(receipt.read_bytes())
        self.assertEqual(document["scope"], "ios-observation-quarantine-archive")
        self.assertEqual(document["original_run_id"], self.run_id)
        self.assertTrue(document["host_pid_absent"])
        self.assertEqual(document["radio_state"], "never-owned-by-this-scope")
        self.assertFalse(document["rf_gate_passed"])
        originals = receipt.parent
        self.assertEqual(
            (originals / "original-phone-journal.json").read_bytes(), journal
        )
        self.assertEqual((originals / "original-owner.json").read_bytes(), owner)
        self.assertEqual(lease.path.read_bytes(), journal)
        self.assertFalse(lease.lock.exists())
        archived = Path(document["archive_path"])
        self.assertTrue(archived.is_dir())
        self.assertEqual((archived / "owner.json").read_bytes(), owner)
        (self.root / "next").mkdir()
        next_lease = api.IosRadioLease(
            self.device,
            self.run_id,
            self.root / "next" / "phone.json",
            lock_root=self.locks,
            scope=api.SCAN_OBSERVATION_SCOPE,
        )
        next_lease.acquire()
        next_lease.require_owner()

    def test_archive_requires_explicit_authorization(self) -> None:
        lease = self.quarantined()
        with self.assertRaisesRegex(RuntimeError, "archive authorization"):
            self.archive(lease, authorize_archive=False)
        self.assertTrue(lease.lock.exists())

    def test_archive_refuses_changed_bytes(self) -> None:
        lease = self.quarantined()
        for changes, message in (
            ({"journal_sha256": "0" * 64}, "journal changed"),
            ({"owner_sha256": "0" * 64}, "owner record changed"),
        ):
            with (
                self.subTest(changes=changes),
                self.assertRaisesRegex(RuntimeError, message),
            ):
                self.archive(lease, **changes)
            self.assertTrue(lease.lock.exists())

    def test_archive_refuses_a_live_recorded_host(self) -> None:
        for live_pid in (os.getpid(), os.getppid()):
            with self.subTest(live_pid=live_pid):
                self.root = Path(
                    self.enterContext(tempfile.TemporaryDirectory())
                ).resolve()
                self.locks = self.root / "locks"
                self.output = self.root / "archive"
                lease = self.quarantined(host_pid=live_pid)
                with self.assertRaisesRegex(RuntimeError, "still alive|still own"):
                    self.archive(lease)
                self.assertTrue(lease.lock.exists())

    def test_archive_refuses_mismatched_owner_host_pid(self) -> None:
        lease = self.quarantined()
        owner_path = lease.lock / "owner.json"
        owner = json.loads(owner_path.read_bytes())
        owner["host_pid"] = self._dead_pid()
        owner_path.write_bytes(json.dumps(owner, sort_keys=True).encode())
        with self.assertRaisesRegex(RuntimeError, "different device/run/pid/scope"):
            self.archive(lease)
        self.assertTrue(lease.lock.exists())

    def test_archive_refuses_a_journal_that_is_not_this_scopes_quarantine(self) -> None:
        lease = self.quarantined()
        document = json.loads(lease.path.read_bytes())
        for field, value in (
            ("scope", "foreign-scope"),
            ("status", "released"),
            ("device", "00008110-FFFFFFFFFFFFFFFF"),
        ):
            lease.path.write_bytes(
                json.dumps({**document, field: value}, sort_keys=True).encode()
            )
            with (
                self.subTest(field=field),
                self.assertRaisesRegex(RuntimeError, "quarantined observation lease"),
            ):
                self.archive(
                    lease,
                    journal_sha256=hashlib.sha256(lease.path.read_bytes()).hexdigest(),
                )
            self.assertTrue(lease.lock.exists())

    def test_pending_restoration_blocker_stops_the_archive(self) -> None:
        lease = self.quarantined()
        blocker = self.locks / (lease.lock.name + ".restoration-pending")
        blocker.write_text("blocked\n")
        with self.assertRaisesRegex(RuntimeError, "pending restoration"):
            self.archive(lease)
        self.assertTrue(lease.lock.exists())


if __name__ == "__main__":
    unittest.main()
