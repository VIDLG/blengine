"""Named iOS observation phone owner; no radio, App or unlock operations.

Acquire in the fixture's host process before installation, fixture acquisition or
App work, and require_owner before each such action. Like AndroidRadioController,
this coordinates cooperating hosts, not system-wide radio access. Never adopt a
stale owner. Observation callers use finish_observation with their host-owned
finalizer. A released lease is cleanup evidence, not an RF or bundle verdict.
"""

from __future__ import annotations

import argparse
import fcntl
import hashlib
import json
import os
import re
import stat
import time
import uuid
from collections.abc import Callable
from pathlib import Path
from traceback import format_exception_only
from typing import Any

from tools.io.evidence_io import (
    read_small as _read_small,
)
from tools.io.evidence_io import (
    recovery_json as _recovery_json,
)

ROOT = Path(__file__).resolve().parents[3]
from tools.platform.ios.device import canonical_physical_udid

SCAN_OBSERVATION_SCOPE = "ios-formal-scan-phone-owner"
OBSERVATION_SCOPES = frozenset({SCAN_OBSERVATION_SCOPE})
_DIRECTORY_FLAGS = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW


def _require(condition: bool, message: str) -> None:
    if not condition:
        raise RuntimeError(message)


def _inode(info: os.stat_result) -> tuple[int, int]:
    return info.st_dev, info.st_ino


def _directory(path: Path, *, create: bool = False) -> int:
    """Walk without following symlinks, including intermediate components."""
    descriptor = os.open(path.anchor, _DIRECTORY_FLAGS)
    try:
        for part in path.parts[1:]:
            if create:
                try:
                    os.mkdir(part, mode=0o700, dir_fd=descriptor)
                except FileExistsError:
                    pass
            child = os.open(part, _DIRECTORY_FLAGS, dir_fd=descriptor)
            os.close(descriptor)
            descriptor = child
        return descriptor
    except BaseException:
        os.close(descriptor)
        raise


def _hash(value: object) -> bool:
    return type(value) is str and re.fullmatch(r"[0-9a-f]{64}", value) is not None


class ExistingPhoneLeaseError(FileExistsError):
    """Another lease holds this device; the name cannot be acquired.

    A `FileExistsError` because that is the raw condition and the historic contract,
    and a named class so a caller can react to *this* refusal without parsing text.
    """


class IosRadioLease:
    """One physical UDID, run and in-process fixture PID; quarantine is terminal.

    Modern physical UDIDs normalize to uppercase, legacy 40-hex UDIDs to
    lowercase, so case aliases cannot acquire independent phone locks. There is
    deliberately no stale adoption, context-manager auto-release or clear API.
    """

    def __init__(
        self,
        device: str,
        run_id: str,
        evidence_path: Path,
        *,
        lock_root: Path | None = None,
        scope: str = SCAN_OBSERVATION_SCOPE,
    ) -> None:
        _require(
            scope in OBSERVATION_SCOPES,
            "unsupported iOS phone lease scope",
        )
        device = canonical_physical_udid(device)
        if type(run_id) is not str or str(uuid.UUID(run_id)) != run_id:
            raise ValueError("run_id must be a canonical UUID")
        self.device, self.run_id, self.scope = device, run_id, scope
        self.host_pid = os.getpid()
        self.path = Path(evidence_path).absolute()
        self.lock_root = Path(lock_root or ROOT / ".work/ios-radio-leases").absolute()
        self.lock = self.lock_root / hashlib.sha256(device.encode()).hexdigest()
        # Do not allow a journal to replace owner.json or become a lease child.
        if self.path == self.lock_root or self.lock_root in self.path.parents:
            raise ValueError("evidence must be outside the phone lock root")
        self.owner: bytes | None = None
        self.lock_identity: tuple[int, int] | None = None
        self._root_identity: tuple[int, int] | None = None
        self._owner_identity: tuple[int, int] | None = None
        self._journal_identity: tuple[int, int] | None = None
        self._journal_raw: bytes | None = None
        self._published_status: str | None = None
        self._started = False
        self.finished = False
        self.document: dict[str, Any] = {
            "schema_version": 1,
            "platform": "ios",
            "device": device,
            "run_id": run_id,
            "host_pid": self.host_pid,
            "status": "held",
            "scope": self.scope,
            "control_sha256": None,
            "restoration": "unverified",
            "error": None,
            "acquired_monotonic": 0.0,
            "released_monotonic": None,
            "primary_error": None,
            "cleanup_errors": [],
        }

    def _owned_directory(self) -> int:
        _require(
            self.owner is not None and os.getpid() == self.host_pid,
            "iOS phone lease is not owned by this process",
        )
        root = _directory(self.lock_root)
        try:
            info = os.fstat(root)
            _require(
                _inode(info) == self._root_identity and info.st_uid == os.getuid(),
                "iOS phone lock root ownership changed",
            )
            lock = os.open(self.lock.name, _DIRECTORY_FLAGS, dir_fd=root)
        finally:
            os.close(root)
        try:
            info = os.fstat(lock)
            _require(
                _inode(info) == self.lock_identity and info.st_uid == os.getuid(),
                "iOS phone lock directory ownership changed",
            )
            self._check_file(lock, "owner.json", self._owner_identity, self.owner)
            return lock
        except BaseException:
            os.close(lock)
            raise

    @staticmethod
    def _check_file(
        directory: int, name: str, identity: tuple[int, int] | None, raw: bytes | None
    ) -> None:
        info = os.stat(name, dir_fd=directory, follow_symlinks=False)
        _require(
            stat.S_ISREG(info.st_mode)
            and info.st_uid == os.getuid()
            and info.st_nlink == 1
            and _inode(info) == identity
            and raw is not None
            and info.st_size == len(raw),
            f"iOS lease {name} inode/type/link/owner changed",
        )
        descriptor = os.open(
            name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory
        )
        with os.fdopen(descriptor, "rb") as stream:
            opened = os.fstat(stream.fileno())
            _require(
                _inode(opened) == identity
                and stat.S_ISREG(opened.st_mode)
                and opened.st_uid == os.getuid()
                and opened.st_nlink == 1
                and opened.st_size == len(raw)
                and stream.read(len(raw) + 1) == raw,
                f"iOS lease {name} raw owner/content changed",
            )

    def require_owner(self) -> None:
        """Guard every installation, fixture and App action in this host process."""
        _require(not self.finished, "iOS phone lease is already finished")
        descriptor = self._owned_directory()
        os.close(descriptor)

    def _write_owner(self, directory: int) -> None:
        descriptor = os.open(
            "owner.json",
            os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
            0o600,
            dir_fd=directory,
        )
        with os.fdopen(descriptor, "wb") as stream:
            self._owner_identity = _inode(os.fstat(stream.fileno()))
            stream.write(self.owner)
            stream.flush()
            os.fsync(stream.fileno())

    def acquire(self) -> None:
        """Acquire before any phone/fixture work; existing owners are never touched."""
        _require(not self._started, "iOS phone lease cannot be reacquired")
        _require(os.getpid() == self.host_pid, "iOS phone lease host PID changed")
        self._started = True
        parent = _directory(self.path.parent)
        try:
            try:
                os.stat(self.path.name, dir_fd=parent, follow_symlinks=False)
            except FileNotFoundError:
                pass
            else:
                raise RuntimeError("refusing existing iOS phone lease evidence")
        finally:
            os.close(parent)
        root = _directory(self.lock_root, create=True)
        directory: int | None = None
        lock_created = False
        try:
            fcntl.flock(root, fcntl.LOCK_EX | fcntl.LOCK_NB)
            _require(
                not os.path.lexists(
                    self.lock_root / (self.lock.name + ".restoration-pending")
                ),
                "pending restoration blocks phone acquisition",
            )
            info = os.fstat(root)
            _require(info.st_uid == os.getuid(), "foreign iOS phone lock root owner")
            self._root_identity = _inode(info)
            try:
                os.mkdir(self.lock.name, mode=0o700, dir_fd=root)
            except FileExistsError:
                raise ExistingPhoneLeaseError(
                    f"device {self.device} is held by an existing iOS phone lease"
                    + _owner_hint(root, self.lock.name)
                ) from None
            lock_created = True
            directory = os.open(self.lock.name, _DIRECTORY_FLAGS, dir_fd=root)
            self.lock_identity = _inode(os.fstat(directory))
            self.owner = json.dumps(
                {
                    "device": self.device,
                    "run_id": self.run_id,
                    "host_pid": self.host_pid,
                    "scope": self.scope,
                    "owner_nonce": uuid.uuid4().hex,
                },
                sort_keys=True,
            ).encode()
            self.document["acquired_monotonic"] = time.monotonic()
            self._write_owner(directory)
        except BaseException as error:
            if lock_created:
                try:
                    if directory is not None:
                        try:
                            os.unlink("owner.json", dir_fd=directory)
                        except FileNotFoundError:
                            pass
                    os.rmdir(self.lock.name, dir_fd=root)
                except OSError as cleanup:
                    error.add_note(f"iOS phone partial-acquire cleanup: {cleanup}")
                self.owner = None
                self.lock_identity = None
            raise
        finally:
            if directory is not None:
                os.close(directory)
            os.close(root)
        try:
            self._publish()
        except BaseException as error:
            try:
                self._release()
            except Exception as cleanup:  # noqa: BLE001 - retain acquisition failure
                error.add_note(f"iOS phone acquisition cleanup: {cleanup}")
            self.finished = True
            raise

    def _publication_guard(self) -> None:
        if self.document["status"] == "quarantined":
            _require(os.getpid() == self.host_pid, "iOS phone lease host PID changed")
        else:
            self.require_owner()

    def _publish(self) -> None:
        self._publication_guard()
        raw = (json.dumps(self.document, sort_keys=True) + "\n").encode()
        parent = _directory(self.path.parent)
        temporary = f".{self.path.name}.{uuid.uuid4().hex}.tmp"
        created = False
        try:
            descriptor = os.open(
                temporary,
                os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                0o600,
                dir_fd=parent,
            )
            created = True
            with os.fdopen(descriptor, "wb") as stream:
                identity = _inode(os.fstat(stream.fileno()))
                stream.write(raw)
                stream.flush()
                os.fsync(stream.fileno())
            self._publication_guard()
            if self._journal_identity is None:
                os.link(
                    temporary,
                    self.path.name,
                    src_dir_fd=parent,
                    dst_dir_fd=parent,
                    follow_symlinks=False,
                )
                os.unlink(temporary, dir_fd=parent)
                created = False
            else:
                self._check_file(
                    parent, self.path.name, self._journal_identity, self._journal_raw
                )
                os.replace(
                    temporary, self.path.name, src_dir_fd=parent, dst_dir_fd=parent
                )
                created = False
            self._journal_identity, self._journal_raw = identity, raw
            self._published_status = self.document["status"]
        finally:
            if created:
                os.unlink(temporary, dir_fd=parent)
            os.close(parent)

    def _release(self) -> None:
        directory = self._owned_directory()
        try:
            _require(
                os.listdir(directory) == ["owner.json"], "foreign phone lock children"
            )
            root = _directory(self.lock_root)
            try:
                fcntl.flock(root, fcntl.LOCK_EX)
                _require(
                    _inode(os.fstat(root)) == self._root_identity,
                    "phone lock root drift",
                )
                self.require_owner()
                os.unlink("owner.json", dir_fd=directory)
                try:
                    info = os.stat(self.lock.name, dir_fd=root, follow_symlinks=False)
                    _require(
                        _inode(info) == self.lock_identity, "phone lock directory drift"
                    )
                    os.rmdir(self.lock.name, dir_fd=root)
                except BaseException:
                    self._write_owner(directory)
                    raise
                self.owner = None
            finally:
                try:
                    fcntl.flock(root, fcntl.LOCK_UN)
                finally:
                    os.close(root)
        finally:
            os.close(directory)

    def finish_observation(
        self,
        primary_error: BaseException | None,
        *,
        finalize_owned: Callable[[], None],
    ) -> list[str]:
        """Return cleanup errors only, retaining the primary failure in this journal.

        This trusted host boundary requires a finalizer for the host's existing
        owned-App cleanup or successful-page retention checks. The host must bound
        its deadline. Callback success is not native resource-zero, radio readback,
        restoration or an RF verdict; this method performs no radio operations.
        """
        if self.finished:
            return ["iOS phone lease was already finished"]
        if self.owner is None:
            return ["iOS phone lease was not acquired"]
        self.document["primary_error"] = (
            None
            if primary_error is None
            else f"{type(primary_error).__name__}: {primary_error}"
        )
        errors: list[str] = []
        try:
            self.require_owner()
            finalize_owned()
            self.require_owner()
            self.document.update(status="released", released_monotonic=time.monotonic())
            self._publish()
            self._release()
        except BaseException as error:  # noqa: BLE001 - interruption must keep the lock
            errors = self._quarantine(
                "iOS phone observation finalization: "
                + "".join(format_exception_only(error)).strip()
            )
        self.finished = True
        return errors

    def _quarantine(self, message: str) -> list[str]:
        errors = [message]
        self.document.update(
            status="quarantined",
            released_monotonic=None,
            error=message,
            cleanup_errors=errors,
        )
        try:
            self._publish()
        except BaseException as publication:  # noqa: BLE001 - retain the primary failure
            errors.append(f"iOS phone quarantine publication: {publication}")
            if self._published_status == "released":
                try:
                    parent = _directory(self.path.parent)
                    try:
                        self._check_file(
                            parent,
                            self.path.name,
                            self._journal_identity,
                            self._journal_raw,
                        )
                        os.unlink(self.path.name, dir_fd=parent)
                    finally:
                        os.close(parent)
                except BaseException as retraction:  # noqa: BLE001 - preserve cleanup errors
                    errors.append(
                        f"iOS phone released journal retraction: {retraction}"
                    )
        self.document["error"] = "; ".join(errors)
        return errors


def _owner_hint(root: int, name: str) -> str:
    """Describe the lease that already owns this device name, best-effort."""
    try:
        descriptor = os.open(name, _DIRECTORY_FLAGS, dir_fd=root)
    except OSError:
        return ""
    try:
        owner = os.open("owner.json", os.O_RDONLY | os.O_NOFOLLOW, dir_fd=descriptor)
        try:
            document = json.loads(os.read(owner, 65536).decode("utf-8"))
        finally:
            os.close(owner)
    except (OSError, ValueError):
        return f"; its lock directory is {name!r} under the phone lock root"
    finally:
        os.close(descriptor)
    if type(document) is not dict:
        return f"; its lock directory is {name!r} under the phone lock root"
    return (
        f" by run {document.get('run_id')!r} (scope {document.get('scope')!r}, "
        f"host pid {document.get('host_pid')!r}); its journal records the status. "
        "Never adopted or cleared automatically"
    )


def archive_observation_owner(
    device: str,
    *,
    journal: Path,
    output: Path,
    owner_sha256: str,
    journal_sha256: str,
    authorize_archive: bool = False,
    lock_root: Path | None = None,
) -> Path:
    """Archive one quarantined App-observation lease so the device can be used again.

    Proves: the journal is this device's quarantined observation lease with unchanged
    bytes; the lock belongs to that same run with unchanged owner bytes; the recorded
    host process is gone; no pending restoration blocker exists; no cooperating owner
    holds the mutex. Records a receipt outside the lock and commits one same-root
    rename to `restored-<name>-<nonce>`, verifying the archived inode afterwards.
    """
    _require(
        authorize_archive is True,
        "explicit archive authorization required for a quarantined observation lease",
    )
    _require(_hash(owner_sha256) and _hash(journal_sha256), "recorded hashes required")
    canonical = canonical_physical_udid(device)
    root_path = Path(lock_root or ROOT / ".work/ios-radio-leases").absolute()
    name = hashlib.sha256(canonical.encode()).hexdigest()

    journal_raw = _read_small(journal, 65536)
    _require(
        hashlib.sha256(journal_raw).hexdigest() == journal_sha256,
        "observation journal changed since it was quarantined",
    )
    document = _recovery_json(journal_raw.decode("utf-8"))
    _require(
        document.get("scope") in OBSERVATION_SCOPES
        and document.get("status") in {"quarantined", "held"}
        and document.get("device") == canonical
        and document.get("platform") == "ios",
        "journal is not this device's quarantined observation lease",
    )
    if document.get("status") == "held":
        _require(
            document.get("control_sha256") is None
            and document.get("restoration") == "unverified",
            "held observation lease records unexpected radio evidence",
        )
    run_id = document.get("run_id")
    _require(
        type(run_id) is str and str(uuid.UUID(run_id)) == run_id,
        "journal has no canonical run identity",
    )
    host_pid = document.get("host_pid")
    _require(type(host_pid) is int and host_pid > 0, "journal has no host process")
    try:
        os.kill(host_pid, 0)
    except ProcessLookupError:
        pass
    except PermissionError:
        raise RuntimeError(
            "the recorded observation host is still alive; it would still own this device"
        ) from None
    else:
        raise RuntimeError(
            f"the recorded observation host pid {host_pid} is still alive; refusing to "
            "archive a lease whose owner could still act"
        )

    root = _directory(root_path)
    try:
        fcntl.flock(root, fcntl.LOCK_EX | fcntl.LOCK_NB)
        pending = name + ".restoration-pending"
        _require(
            not os.path.lexists(root_path / pending),
            "pending restoration blocks archival of this device",
        )
        directory = os.open(name, _DIRECTORY_FLAGS, dir_fd=root)
        try:
            lock_identity = _inode(os.fstat(directory))
            owner = os.open(
                "owner.json",
                os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
                dir_fd=directory,
            )
            try:
                owner_stat = os.fstat(owner)
                _require(
                    stat.S_ISREG(owner_stat.st_mode)
                    and owner_stat.st_nlink == 1
                    and owner_stat.st_size <= 65536,
                    "observation owner record is not a bounded single regular file",
                )
                chunks: list[bytes] = []
                total = 0
                while True:
                    chunk = os.read(owner, 65536 - total + 1)
                    if not chunk:
                        break
                    total += len(chunk)
                    _require(
                        total <= 65536, "observation owner record exceeds 65536 bytes"
                    )
                    chunks.append(chunk)
                owner_raw = b"".join(chunks)
            finally:
                os.close(owner)
        finally:
            os.close(directory)
        _require(
            hashlib.sha256(owner_raw).hexdigest() == owner_sha256,
            "observation owner record changed since it was recorded",
        )
        owner = _recovery_json(owner_raw.decode("utf-8"))
        _require(
            owner.get("device") == canonical
            and owner.get("run_id") == run_id
            and owner.get("host_pid") == host_pid
            and owner.get("scope") in OBSERVATION_SCOPES,
            "lock belongs to a different device/run/pid/scope than the journal",
        )
        archive = root_path / ("restored-" + name + "-" + uuid.uuid4().hex)
        _require(not os.path.lexists(archive), "archival target already exists")
        receipt = {
            "schema_version": 1,
            "scope": "ios-observation-quarantine-archive",
            "status": "verified-awaiting-archive-commit",
            "device": canonical,
            "original_run_id": run_id,
            "original_journal": str(journal),
            "original_journal_sha256": journal_sha256,
            "original_owner_sha256": owner_sha256,
            "host_pid_absent": True,
            "radio_state": "never-owned-by-this-scope",
            "rf_gate_passed": False,
            "archive_path": str(archive),
        }
        output = output.absolute()
        _require(not output.is_symlink(), "archive output must not be a symlink")
        output.mkdir(parents=True, mode=0o700)
        _require(
            not (output / "archive.json").exists(), "archive receipt already exists"
        )
        (output / "archive.json").write_text(
            json.dumps(receipt, sort_keys=True, indent=2) + "\n", encoding="utf-8"
        )
        (output / "original-owner.json").write_bytes(owner_raw)
        (output / "original-phone-journal.json").write_bytes(journal_raw)
        os.rename(name, archive.name, src_dir_fd=root, dst_dir_fd=root)
        info = os.stat(archive.name, dir_fd=root, follow_symlinks=False)
        _require(
            _inode(info) == lock_identity and not os.path.lexists(root_path / name),
            "archival did not move this exact lock",
        )
        os.fsync(root)
        receipt["status"] = "archived"
        tmp_receipt = output / f".archive.{uuid.uuid4().hex}.tmp"
        tmp_receipt.write_text(
            json.dumps(receipt, sort_keys=True, indent=2) + "\n", encoding="utf-8"
        )
        tmp_receipt.replace(output / "archive.json")
        return output / "archive.json"
    finally:
        os.close(root)


def main() -> int:
    parser = argparse.ArgumentParser(
        description=(
            "Explicit archival of one quarantined iOS observation phone lease; "
            "no radio or RF commands."
        )
    )
    parser.add_argument(
        "command",
        nargs="?",
        choices=("archive-observation",),
        default="archive-observation",
    )
    parser.add_argument("device")
    parser.add_argument("--journal", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--owner-sha256", required=True)
    parser.add_argument("--journal-sha256", required=True)
    parser.add_argument(
        "--authorize-archive",
        action="store_true",
        help="authorize archiving a quarantined App-observation lease",
    )
    args = parser.parse_args()
    receipt = archive_observation_owner(
        args.device,
        journal=args.journal,
        output=args.output,
        owner_sha256=args.owner_sha256,
        journal_sha256=args.journal_sha256,
        authorize_archive=args.authorize_archive,
    )
    print(f"ios-observation-archive:archived receipt={receipt} scope=observation-only")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
