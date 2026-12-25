"""Release an Android phone lease whose owning host process is provably gone.

A managed run that is interrupted (or whose App finalization cannot be verified) leaves its
lock in place on purpose: adopting an unknown owner is how one run kills another run's phone.
That fail-closed rule is right, but it also means a dead host leaves a lock nothing can hold
again, and removing it by hand is an unrecorded mutation of the very evidence the lock exists
to protect.

This entry is the bounded, audited way out. It refuses unless

* the lock and its `owner.json` are the canonical single-owner shape;
* the recorded owner run id is the one the operator names;
* the recorded host pid is not running (a live pid is another run, never adopted here).

It then writes `stale-release.json` next to the owner before removing the lock, so the release
is evidence rather than an unrecorded `rm`.
"""

from __future__ import annotations

import argparse
import errno
import fcntl
import hashlib
import json
import os
import re
import stat
import sys
import uuid
from pathlib import Path

from tools.platform.android.state_control import ROOT

LOCK_ROOT = ROOT / ".work/android-radio-leases"
MAX_OWNER_BYTES = 64 * 1024
MAX_PID = 0x7FFFFFFF


def _lock_name(device: str) -> str:
    return hashlib.sha256(device.encode()).hexdigest()


def _lock_directory(device: str, lock_root: Path) -> Path:
    return lock_root / _lock_name(device)


def release_stale(
    *, device: str, expected_run_id: str, lock_root: Path = LOCK_ROOT
) -> dict:
    """Remove one dead owner's lease and return the release receipt."""
    if type(device) is not str or not re.fullmatch(r"[A-Za-z0-9_.:-]+", device):
        raise ValueError("an explicit physical device serial is required")
    if type(expected_run_id) is not str:
        raise ValueError("the exact canonical owner run id UUID is required")
    try:
        canonical_expected = str(uuid.UUID(expected_run_id))
    except ValueError as error:
        raise ValueError("the exact canonical owner run id UUID is required") from error
    if canonical_expected != expected_run_id:
        raise ValueError("the exact canonical owner run id UUID is required")

    try:
        root_fd = os.open(lock_root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    except OSError as error:
        if error.errno in (errno.ENOENT, errno.ENOTDIR, errno.ELOOP):
            raise RuntimeError("no phone lease to release for this device") from error
        raise

    lock_fd: int | None = None
    owner_fd: int | None = None
    try:
        fcntl.flock(root_fd, fcntl.LOCK_EX)
        lock_name = _lock_name(device)
        try:
            lock_fd = os.open(
                lock_name,
                os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW,
                dir_fd=root_fd,
            )
        except OSError as error:
            if error.errno == errno.ENOENT:
                raise RuntimeError(
                    "no phone lease to release for this device"
                ) from error
            if error.errno in (errno.ENOTDIR, errno.ELOOP):
                raise RuntimeError("phone lease is not a directory") from error
            raise
        lock_info = os.fstat(lock_fd)
        if not stat.S_ISDIR(lock_info.st_mode):
            raise RuntimeError("phone lease is not a directory")
        try:
            owner_fd = os.open(
                "owner.json",
                os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
                dir_fd=lock_fd,
            )
        except OSError as error:
            if error.errno == errno.ELOOP:
                raise RuntimeError(
                    "phone lease owner file is not a single regular file"
                ) from error
            raise
        owner_info = os.fstat(owner_fd)
        if not stat.S_ISREG(owner_info.st_mode) or owner_info.st_nlink != 1:
            raise RuntimeError("phone lease owner file is not a single regular file")
        if owner_info.st_size > MAX_OWNER_BYTES:
            raise RuntimeError("phone lease owner file exceeds size limit")
        chunks = bytearray()
        while len(chunks) <= MAX_OWNER_BYTES:
            chunk = os.read(owner_fd, MAX_OWNER_BYTES + 1 - len(chunks))
            if not chunk:
                break
            chunks.extend(chunk)
        raw = bytes(chunks)
        if len(raw) > MAX_OWNER_BYTES:
            raise RuntimeError("phone lease owner file exceeds size limit")
        owner = json.loads(raw)
        if (
            type(owner) is not dict
            or owner.get("device") != device
            or type(owner.get("host_pid")) is not int
            or not (0 < owner.get("host_pid") <= MAX_PID)
            or type(owner.get("run_id")) is not str
        ):
            raise RuntimeError("phone lease owner record is not this device's")
        if owner["run_id"] != expected_run_id:
            raise RuntimeError(
                "phone lease owner run id differs from the one declared for release"
            )
        pid = owner["host_pid"]
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            pass
        except PermissionError as error:
            raise RuntimeError(
                f"cannot prove host pid {pid} is gone; refusing to release a live owner"
            ) from error
        else:
            raise RuntimeError(
                f"host pid {pid} is still running; a live run owns this phone"
            )
        receipt = {
            "schema_version": 1,
            "scope": "android-stale-phone-lease-release",
            "device": device,
            "run_id": owner["run_id"],
            "host_pid": pid,
            "owner_sha256": hashlib.sha256(raw).hexdigest(),
            "status": "released",
        }
        # The lock may hold only the owner record; anything else is another owner's state and
        # must be inspected by a human rather than deleted here.
        unexpected = sorted(
            name for name in os.listdir(lock_fd) if name != "owner.json"
        )
        if unexpected:
            raise RuntimeError(
                "phone lease contains unexpected entries: " + ", ".join(unexpected)
            )
        current_lock = os.lstat(lock_name, dir_fd=root_fd)
        current_owner = os.lstat("owner.json", dir_fd=lock_fd)
        if (current_lock.st_dev, current_lock.st_ino) != (
            lock_info.st_dev,
            lock_info.st_ino,
        ) or (current_owner.st_dev, current_owner.st_ino) != (
            owner_info.st_dev,
            owner_info.st_ino,
        ):
            raise RuntimeError("phone lease changed during stale-release verification")
        # The receipt outlives the lock, so the release stays evidence rather than an `rm`.
        # Refuse upfront if a final receipt for this run_id already exists, stage a provisional
        # marker before mutating the lock, and publish the final `"released"` receipt only after
        # `os.rmdir()` succeeds so a failed rmdir never leaves false release evidence or blocks retry.
        log_name = f"stale-release-{owner['run_id']}.json"
        log = lock_root / log_name
        try:
            os.lstat(log_name, dir_fd=root_fd)
        except FileNotFoundError:
            pass
        else:
            raise FileExistsError(errno.EEXIST, os.strerror(errno.EEXIST), str(log))
        tmp_name = f".stale-release-{owner['run_id']}.{uuid.uuid4().hex}.tmp"
        provisional = {**receipt, "status": "releasing"}
        tmp_fd = os.open(
            tmp_name,
            os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
            0o600,
            dir_fd=root_fd,
        )
        with os.fdopen(tmp_fd, "w", encoding="utf-8") as stream:
            json.dump(provisional, stream, sort_keys=True)
            stream.write("\n")
        unlinked_owner = False
        try:
            os.unlink("owner.json", dir_fd=lock_fd)
            unlinked_owner = True
            os.rmdir(lock_name, dir_fd=root_fd)
        except BaseException as error:
            restored_ok = not unlinked_owner
            if unlinked_owner:
                try:
                    restore_fd = os.open(
                        "owner.json",
                        os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                        0o600,
                        dir_fd=lock_fd,
                    )
                    with os.fdopen(restore_fd, "wb") as restored:
                        restored.write(raw)
                    restored_ok = True
                except OSError as restore_error:
                    error.add_note(
                        f"failed to restore owner.json after rmdir failure: {restore_error}"
                    )
            if restored_ok:
                try:
                    os.unlink(tmp_name, dir_fd=root_fd)
                except OSError:
                    pass
            else:
                error.add_note(
                    f"provisional stale-lease release marker retained: {lock_root / tmp_name}"
                )
            raise
        log_fd = os.open(
            log_name,
            os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
            0o600,
            dir_fd=root_fd,
        )
        with os.fdopen(log_fd, "w", encoding="utf-8") as stream:
            json.dump(receipt, stream, sort_keys=True)
            stream.write("\n")
        try:
            os.unlink(tmp_name, dir_fd=root_fd)
        except OSError:
            pass
        return receipt
    finally:
        if owner_fd is not None:
            os.close(owner_fd)
        if lock_fd is not None:
            os.close(lock_fd)
        try:
            fcntl.flock(root_fd, fcntl.LOCK_UN)
        finally:
            os.close(root_fd)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--device", required=True)
    parser.add_argument(
        "--expect-run-id",
        required=True,
        help="the run id recorded in the dead owner's lock; a mismatch releases nothing",
    )
    args = parser.parse_args(argv)
    try:
        receipt = release_stale(device=args.device, expected_run_id=args.expect_run_id)
    except (OSError, ValueError, RuntimeError) as error:
        print(f"android_stale_lease=failed error={error}", file=sys.stderr)
        return 2
    print(
        "android_stale_lease=released "
        f"device={receipt['device']} run_id={receipt['run_id']} "
        f"host_pid={receipt['host_pid']}",
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
