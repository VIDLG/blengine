"""Local SDK-child ownership tests; no device process is signalled here."""

from __future__ import annotations

import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tools.io import capture as api


class CapturePublicationTests(unittest.TestCase):
    def test_complete_bytes_are_exclusive_and_original_result_is_never_replaced(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "result.json"
            digest = api.publish_new_json(path, {"status": "pending"})
            raw = path.read_bytes()
            self.assertEqual(digest, hashlib.sha256(raw).hexdigest())
            with self.assertRaises(FileExistsError):
                api.publish_new_json(path, {"status": "passed"})
            self.assertEqual(path.read_bytes(), raw)
            self.assertEqual(list(Path(directory).iterdir()), [path])

    def test_on_commit_observes_published_inode_and_rolls_back_only_its_own(self):
        def exercise(error: BaseException | None, replace: bool) -> None:
            with tempfile.TemporaryDirectory() as directory:
                parent = Path(directory)
                path = parent / "result.json"
                observed = []
                replacement_identities = []
                foreign_bytes = b'{"status":"foreign","evidence":"preserve"}\n'

                def on_commit(identity: tuple[int, int]) -> None:
                    info = path.lstat()
                    self.assertIsInstance(identity, tuple)
                    self.assertEqual(identity, (info.st_dev, info.st_ino))
                    self.assertEqual(
                        json.loads(path.read_bytes()), {"status": "pending"}
                    )
                    temporary = list(parent.glob(".result.json.*.tmp"))
                    self.assertEqual(len(temporary), 1)
                    staged = temporary[0].lstat()
                    self.assertEqual(identity, (staged.st_dev, staged.st_ino))
                    self.assertEqual(temporary[0].read_bytes(), path.read_bytes())
                    observed.append(identity)
                    if replace:
                        replacement = parent / "foreign.json"
                        with replacement.open("xb") as stream:
                            stream.write(foreign_bytes)
                        info = replacement.lstat()
                        replacement_identities.append((info.st_dev, info.st_ino))
                        self.assertNotEqual(identity, replacement_identities[0])
                        replacement.replace(path)
                    if error is not None:
                        raise error

                if error is None:
                    digest = api.publish_new_json(
                        path, {"status": "pending"}, on_commit=on_commit
                    )
                    self.assertEqual(
                        digest, hashlib.sha256(path.read_bytes()).hexdigest()
                    )
                else:
                    with self.assertRaises(type(error)) as caught:
                        api.publish_new_json(
                            path, {"status": "pending"}, on_commit=on_commit
                        )
                    self.assertIs(caught.exception, error)
                self.assertEqual(len(observed), 1)
                if error is not None and not replace:
                    self.assertFalse(path.exists())
                    self.assertFalse(path.is_symlink())
                    self.assertEqual(list(parent.iterdir()), [])
                else:
                    info = path.lstat()
                    identity = (info.st_dev, info.st_ino)
                    if replace:
                        self.assertEqual(path.read_bytes(), foreign_bytes)
                        self.assertEqual(replacement_identities, [identity])
                    else:
                        self.assertEqual(observed, [identity])
                    self.assertEqual(list(parent.iterdir()), [path])

        for error_type, replace in (
            (None, False),
            (RuntimeError, False),
            (KeyboardInterrupt, False),
            (RuntimeError, True),
            (KeyboardInterrupt, True),
        ):
            with self.subTest(error_type=error_type, replace=replace):
                exercise(
                    error_type("on_commit interrupted") if error_type else None, replace
                )

    def test_commit_error_is_not_replaced_by_temporary_cleanup_error(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "result.json"
            with (
                patch.object(
                    api.os, "link", side_effect=RuntimeError("primary commit error")
                ),
                patch.object(
                    Path, "unlink", side_effect=OSError("temporary cleanup failed")
                ),
                self.assertRaisesRegex(RuntimeError, "primary commit error") as caught,
            ):
                api.publish_new_json(path, {"status": "pending"})
            self.assertIn(
                "temporary cleanup failed", " ".join(caught.exception.__notes__)
            )
            self.assertFalse(path.exists())

    def test_interruption_after_link_rolls_back_the_just_published_result(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "result.json"
            original = Path.unlink
            interrupted = False

            def unlink(current, *args, **kwargs):
                nonlocal interrupted
                if current.name.endswith(".tmp") and not interrupted:
                    interrupted = True
                    raise KeyboardInterrupt("publication interrupted")
                return original(current, *args, **kwargs)

            with (
                patch.object(Path, "unlink", unlink),
                self.assertRaises(KeyboardInterrupt),
            ):
                api.publish_new_json(path, {"status": "passed"})
            self.assertFalse(path.exists())
            self.assertEqual(list(Path(directory).iterdir()), [])

    def test_commit_failure_and_nonfinite_json_never_publish_a_result(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "result.json"
            with (
                patch.object(api.os, "link", side_effect=OSError("commit failed")),
                self.assertRaisesRegex(OSError, "commit failed"),
            ):
                api.publish_new_json(path, {"status": "passed"})
            self.assertFalse(path.exists())
            self.assertEqual(list(Path(directory).iterdir()), [])
            with self.assertRaises(ValueError):
                api.publish_new_json(path, {"value": float("nan")})
            self.assertFalse(path.exists())


class ZipDirectoryBoundTests(unittest.TestCase):
    @staticmethod
    def _require(condition: bool, message: str) -> None:
        if not condition:
            raise ValueError(message)

    def test_rejects_zip64_eocd_locator_and_out_of_bounds_directory_offset(
        self,
    ) -> None:
        import io
        import struct
        import zipfile

        from tools.io import evidence_files

        valid = io.BytesIO()
        with zipfile.ZipFile(valid, "w") as archive:
            archive.writestr("a.txt", b"hello")
        valid.seek(0)
        self.assertEqual(
            evidence_files.zip_directory_bound(
                valid, max_entries=10, require=self._require
            ),
            1,
        )

        # Crafted ZIP64 EOCD Locator immediately preceding a small bogus EOCD must fail closed.
        eocd_ok = struct.pack("<4s4H2IH", b"PK\x05\x06", 0, 0, 1, 1, 16, 0, 0)
        zip64_locator = b"PK\x06\x07" + b"\x00" * 16
        with self.assertRaisesRegex(ValueError, "ZIP64"):
            evidence_files.zip_directory_bound(
                io.BytesIO(b"\x00" * 64 + zip64_locator + eocd_ok),
                max_entries=10,
                require=self._require,
            )

        # Out-of-bounds central directory offset + size exceeding EOCD position must fail closed.
        eocd_oob = struct.pack("<4s4H2IH", b"PK\x05\x06", 0, 0, 1, 1, 32, 100, 0)
        with self.assertRaisesRegex(ValueError, "ZIP64"):
            evidence_files.zip_directory_bound(
                io.BytesIO(b"\x00" * 10 + eocd_oob),
                max_entries=10,
                require=self._require,
            )

        # ZIP64 sentinel directory_offset = 0xFFFFFFFF must fail closed.
        eocd_sentinel = struct.pack(
            "<4s4H2IH", b"PK\x05\x06", 0, 0, 1, 1, 0, 0xFFFFFFFF, 0
        )
        with self.assertRaisesRegex(ValueError, "ZIP64"):
            evidence_files.zip_directory_bound(
                io.BytesIO(b"\x00" * 64 + eocd_sentinel),
                max_entries=10,
                require=self._require,
            )


class DocumentIoTests(unittest.TestCase):
    def test_read_document_rejects_fifo_relative_symlink_cwd_and_mid_read_replace(
        self,
    ) -> None:
        import os
        import tempfile
        from pathlib import Path
        from unittest.mock import patch

        from tools.io import document

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            real_dir = root / "real"
            real_dir.mkdir()
            target = real_dir / "doc.json"
            document.write_document(target, {"ok": True})
            self.assertEqual(document.read_document(target), {"ok": True})

            # 1. FIFO must fail immediately via O_NONBLOCK without hanging.
            fifo = real_dir / "pipe.json"
            os.mkfifo(fifo)
            with self.assertRaisesRegex(ValueError, "regular file"):
                document.read_document(fifo)

            # 2. Relative path traversing a symlinked directory must fail closed.
            link_dir = root / "link"
            link_dir.symlink_to(real_dir)
            prev_cwd = Path.cwd()
            try:
                os.chdir(root)
                with self.assertRaisesRegex(ValueError, "symlink ancestor"):
                    document.read_document(Path("link/doc.json"))
            finally:
                os.chdir(prev_cwd)

            # 3. Atomic replacement mid-read must fail the lstat/fstat snapshot check.
            real_read = os.read
            replaced = False

            def replace_mid_read(fd: int, size: int) -> bytes:
                nonlocal replaced
                chunk = real_read(fd, size)
                if not replaced:
                    replaced = True
                    replacement = real_dir / "replacement.json"
                    replacement.write_text('{"ok": false}\n', encoding="utf-8")
                    replacement.replace(target)
                return chunk

            with (
                patch.object(document.os, "read", side_effect=replace_mid_read),
                self.assertRaisesRegex(ValueError, "changed identity or size"),
            ):
                document.read_document(target)
