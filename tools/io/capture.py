"""Atomic exclusive JSON publication with rollback on commit-hook failure."""

from __future__ import annotations

import hashlib
import json
import os
import uuid
from collections.abc import Callable
from pathlib import Path


def publish_new_json(
    path: Path,
    value: dict,
    *,
    on_commit: Callable[[tuple[int, int]], None] | None = None,
) -> str:
    """Publish closed bytes exclusively, optionally handing off their inode identity.

    The callback runs with the temporary link still retained; callback failure
    rolls back only this publication. Callers doing post-return authority checks
    can retain the identity for later retraction without adopting a replacement.
    """
    raw = (json.dumps(value, sort_keys=True, indent=2, allow_nan=False) + "\n").encode()
    temporary = path.with_name(f".{path.name}.{uuid.uuid4().hex}.tmp")
    primary: BaseException | None = None
    try:
        with temporary.open("xb") as stream:
            stream.write(raw)
            info = os.fstat(stream.fileno())
        os.link(temporary, path)
        try:
            if on_commit is not None:
                on_commit((info.st_dev, info.st_ino))
            temporary.unlink()
        except BaseException as error:
            try:
                # Roll back only the inode we published, never a replacement.
                current, staged = path.lstat(), temporary.lstat()
                if (current.st_dev, current.st_ino) == (staged.st_dev, staged.st_ino):
                    path.unlink()
            except OSError as rollback:
                error.add_note(f"JSON publication rollback: {rollback}")
            raise
    except BaseException as error:
        primary = error
        raise
    finally:
        try:
            temporary.unlink(missing_ok=True)
        except OSError as cleanup:
            if primary is None:
                raise
            primary.add_note(f"JSON temporary cleanup: {cleanup}")
    return hashlib.sha256(raw).hexdigest()
