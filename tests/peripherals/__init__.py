"""Load the pinned nrftest Python package only within this test namespace."""

import hashlib
from pathlib import Path

_runtime = Path(__file__).with_name("nrftest-fixture.zip")
_digest = _runtime.with_suffix(".zip.sha256")
if (
    _runtime.is_symlink()
    or _digest.is_symlink()
    or (hashlib.sha256(_runtime.read_bytes()).hexdigest() + "\n").encode("ascii")
    != _digest.read_bytes()
):
    raise ImportError("nrftest fixture package checksum mismatch")

# Python's zipimport handles relative imports and packaged profiles. Keep the
# checkout's tools/ and host/ off sys.path, including inside test subprocesses.
__path__.append(str(_runtime))
