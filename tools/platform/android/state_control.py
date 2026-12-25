"""Owned, fail-closed Android phone observation lease.

This is a host test tool, not an App/backend API. Ordinary callers must explicitly
select a device and retain this lease until their App/fixture work ends. DUT radio
toggling is retired; this module owns the per-device lease directory, owner verification,
and quarantined journal publication only.
"""

from __future__ import annotations

import fcntl
import hashlib
import json
import os
import re
import stat
import uuid
from collections.abc import Callable
from pathlib import Path
from traceback import format_exception_only
from typing import Any

ROOT = Path(__file__).resolve().parents[3]


class AndroidRadioController:
    """Own one explicit Android phone's observation lease without touching DUT radio state.

    The directory lock coordinates cooperating instances of this controller;
    it is not an OS-wide Bluetooth lock. Never adopt or remove a pre-existing
    lock, even if its recorded PID appears dead. The journal is unsigned host
    evidence, not device attestation or proof of exclusive system radio use.
    """

    def __init__(
        self,
        device: str,
        run_id: str,
        evidence_path: Path,
        *,
        lock_root: Path | None = None,
    ) -> None:
        if not re.fullmatch(r"[A-Za-z0-9_.:-]+", device):
            raise ValueError("an explicit canonical Android serial is required")
        if str(uuid.UUID(run_id)) != run_id:
            raise ValueError("run_id must be a canonical UUID")
        self.device, self.run_id, self.path = device, run_id, evidence_path
        self.lock_root = lock_root or ROOT / ".work/android-radio-leases"
        self.lock = self.lock_root / hashlib.sha256(device.encode()).hexdigest()
        self.owner: bytes | None = None
        self.lock_identity: tuple[int, int] | None = None
        # Identity of the owner file this controller created; see _require_owner.
        self._owner_signature: tuple[int, ...] | None = None
        self.initial_state: str | None = None
        self.last_state: str | None = None
        self.finished = False
        self._app_observation_finishing = False
        self.document: dict[str, Any] = {
            "schema_version": 1,
            "platform": "android",
            "device": device,
            "run_id": run_id,
            "status": "running",
            "initial_state": None,
            "final_state": None,
            "actions": [],
            "primary_error": None,
            "cleanup_errors": [],
        }

    def _publish(self) -> None:
        temporary = self.path.with_name(f".{self.path.name}.{uuid.uuid4().hex}.tmp")
        try:
            with temporary.open("x", encoding="utf-8") as stream:
                json.dump(self.document, stream, ensure_ascii=False, sort_keys=True)
                stream.write("\n")
            temporary.replace(self.path)
        finally:
            temporary.unlink(missing_ok=True)

    def acquire(self) -> None:
        """Create a phone-specific lock, refusing running and stale owners alike."""
        if self.owner is not None or self.finished:
            raise RuntimeError("radio controller cannot be reacquired")
        if self.path.exists() or self.path.is_symlink():
            raise RuntimeError("refusing existing radio-control evidence")
        self.lock_root.mkdir(parents=True, exist_ok=True, mode=0o700)
        if self.lock_root.is_symlink():
            raise RuntimeError("radio lock root must not be a symlink")
        root_fd = os.open(self.lock_root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        owner_bytes = json.dumps(
            {
                "device": self.device,
                "run_id": self.run_id,
                "host_pid": os.getpid(),
            },
            sort_keys=True,
        ).encode()
        try:
            fcntl.flock(root_fd, fcntl.LOCK_EX)
            self.lock.mkdir(mode=0o700)
            try:
                info = self.lock.lstat()
                self.lock_identity = (info.st_dev, info.st_ino)
                self.owner = owner_bytes
                owner_path = self.lock / "owner.json"
                with owner_path.open("xb") as stream:
                    stream.write(self.owner)
                info = owner_path.lstat()
                self._owner_signature = (
                    info.st_dev,
                    info.st_ino,
                    info.st_mode,
                    info.st_nlink,
                    info.st_size,
                    info.st_mtime_ns,
                    info.st_ctime_ns,
                )
            except BaseException as primary:
                self._cleanup_partial_acquire(primary)
                raise
        finally:
            try:
                fcntl.flock(root_fd, fcntl.LOCK_UN)
            finally:
                os.close(root_fd)
        try:
            self._publish()
        except BaseException as primary:
            try:
                if self._owner_signature is not None:
                    self._release()
                else:
                    self._cleanup_partial_acquire(primary)
            except BaseException as rollback_error:  # noqa: BLE001 -- preserve primary
                self.finished = True
                primary.add_note(f"radio acquire rollback failed: {rollback_error}")
            raise

    def _cleanup_partial_acquire(self, primary: BaseException | None = None) -> None:
        owner_bytes = self.owner
        lock_identity = self.lock_identity
        unlinked = False
        cleaned = False
        try:
            info = self.lock.lstat()
            if stat.S_ISDIR(info.st_mode) and (
                lock_identity is None or (info.st_dev, info.st_ino) == lock_identity
            ):
                owner_path = self.lock / "owner.json"
                if owner_path.exists() and not owner_path.is_symlink():
                    owner_path.unlink()
                    unlinked = True
                self.lock.rmdir()
                cleaned = True
            else:
                self.finished = True
                if primary is not None:
                    primary.add_note(
                        "radio acquire cleanup refused: lock identity changed"
                    )
        except BaseException as cleanup_error:  # noqa: BLE001 - preserve primary and avoid ownerless lock
            if unlinked and owner_bytes is not None:
                try:
                    info = self.lock.lstat()
                    if stat.S_ISDIR(info.st_mode) and (
                        lock_identity is None
                        or (info.st_dev, info.st_ino) == lock_identity
                    ):
                        owner_path = self.lock / "owner.json"
                        if not owner_path.exists() and not owner_path.is_symlink():
                            with owner_path.open("xb") as stream:
                                stream.write(owner_bytes)
                except BaseException as restore_error:  # noqa: BLE001 - keep cleanup note
                    if primary is not None:
                        primary.add_note(
                            f"radio acquire owner restore failed: {restore_error}"
                        )
            self.finished = True
            if primary is not None:
                primary.add_note(f"radio acquire cleanup failed: {cleanup_error}")
        finally:
            if cleaned or self.finished:
                self.owner = None
                self.lock_identity = None
                self._owner_signature = None

    def _require_owner(self) -> None:
        if self.owner is None or self.finished:
            raise RuntimeError("radio controller does not own the phone lock")
        info = self.lock.lstat()
        owner_path = self.lock / "owner.json"
        owner_info = owner_path.lstat()
        if (
            not stat.S_ISDIR(info.st_mode)
            or (info.st_dev, info.st_ino) != self.lock_identity
            or not stat.S_ISREG(owner_info.st_mode)
            or owner_info.st_nlink != 1
            or owner_info.st_size != len(self.owner)
        ):
            raise RuntimeError("radio controller ownership changed; refusing mutation")
        # A lease guard runs at every mutation and polling boundary, so reading the owner
        # file each time dominates a long UI run. The file's identity answers the common
        # case without IO; identical bytes after any change still keep the lease.
        signature = (
            owner_info.st_dev,
            owner_info.st_ino,
            owner_info.st_mode,
            owner_info.st_nlink,
            owner_info.st_size,
            owner_info.st_mtime_ns,
            owner_info.st_ctime_ns,
        )
        if signature != self._owner_signature:
            # Identity is not authoritative: the owner bytes are. Re-read only here, so a
            # restore of the exact bytes keeps the lease (as before) while the common
            # guard path costs one lstat.
            if owner_path.read_bytes() != self.owner:
                raise RuntimeError(
                    "radio controller ownership changed; refusing mutation"
                )
            self._owner_signature = signature

    def require_owner(self) -> None:
        """Check the phone lease before App mutations."""
        self._require_owner()

    def _release(self) -> None:
        root_fd = os.open(self.lock_root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            fcntl.flock(root_fd, fcntl.LOCK_EX)
            self._require_owner()
            owner_bytes = self.owner
            owner_path = self.lock / "owner.json"
            unlinked = False
            try:
                owner_path.unlink()
                unlinked = True
                self.lock.rmdir()
            except BaseException as error:
                if unlinked and owner_bytes is not None:
                    try:
                        info = self.lock.lstat()
                        if (
                            not stat.S_ISDIR(info.st_mode)
                            or (info.st_dev, info.st_ino) != self.lock_identity
                        ):
                            raise RuntimeError("phone lock changed during release")
                        if not owner_path.exists() and not owner_path.is_symlink():
                            with owner_path.open("xb") as stream:
                                stream.write(owner_bytes)
                            restored = owner_path.lstat()
                            self._owner_signature = (
                                restored.st_dev,
                                restored.st_ino,
                                restored.st_mode,
                                restored.st_nlink,
                                restored.st_size,
                                restored.st_mtime_ns,
                                restored.st_ctime_ns,
                            )
                        self._require_owner()
                    except BaseException as restoration:  # noqa: BLE001 - keep release and recovery errors
                        error.add_note(
                            "App observation owner retention: "
                            + "".join(format_exception_only(restoration)).strip()
                        )
                raise
            self.owner = None
            self.lock_identity = None
            self._owner_signature = None
        finally:
            try:
                fcntl.flock(root_fd, fcntl.LOCK_UN)
            finally:
                os.close(root_fd)

    def finish_app_observation(
        self,
        primary_error: BaseException | None,
        *,
        finalize_owned: Callable[[], None],
    ) -> list[str]:
        """Finalize an App-only lease without reading or changing the radio.

        Publish before release; any cleanup uncertainty quarantines the phone.
        The journal and lock are not a crash-atomic transaction. If quarantine
        publication also fails, retract only our provisional terminal journal.
        """
        if self.finished or self._app_observation_finishing:
            return ["radio controller was already finished or is finishing"]
        if self.owner is None:
            return ["radio controller was not acquired"]
        self._app_observation_finishing = True
        errors: list[str] = []
        provisional: bytes | None = None
        try:
            self.document["cleanup_errors"] = errors
            self.document["primary_error"] = (
                None if primary_error is None else type(primary_error).__name__
            )
            if primary_error is not None:
                self.document["primary_error"] = (
                    f"{type(primary_error).__name__}: {primary_error}"
                )
            self.require_owner()
            self._require_app_observation()
            finalize_owned()
            self.require_owner()
            self._require_app_observation()
            self.document["status"] = "passed" if primary_error is None else "failed"
            provisional = (
                json.dumps(self.document, ensure_ascii=False, sort_keys=True) + "\n"
            ).encode("utf-8")
            self._publish()
            self._release_app_observation()
        except BaseException as error:  # noqa: BLE001 - interruption must keep the lock
            errors.append(
                "App observation finalization: "
                + "".join(format_exception_only(error)).strip()
            )
            self.document["status"] = "quarantined"
            try:
                self._publish()
            except BaseException as publication:  # noqa: BLE001 - preserve cleanup errors
                errors.append(
                    "App observation quarantine publication: "
                    + "".join(format_exception_only(publication)).strip()
                )
                if provisional is not None:
                    try:
                        info = self.path.lstat()
                        if (
                            stat.S_ISREG(info.st_mode)
                            and info.st_nlink == 1
                            and self.path.read_bytes() == provisional
                        ):
                            self.path.unlink()
                    except BaseException as retraction:  # noqa: BLE001 - retain all failures
                        errors.append(
                            "App observation journal retraction: "
                            + "".join(format_exception_only(retraction)).strip()
                        )
        finally:
            self.finished = True
        return errors

    def _require_app_observation(self) -> None:
        if (
            self.document["actions"]
            or self.initial_state is not None
            or self.last_state is not None
        ):
            raise RuntimeError("App observation requires no radio actions or state")

    def _release_app_observation(self) -> None:
        """Release the App-only lease using the locked `_release()` rollback path."""
        self._release()
