"""One read-only, pinned UART/SWD/UART handoff between native DK A owners."""

from __future__ import annotations

import subprocess
import time
from builtins import BaseExceptionGroup
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryFile

from tools.io import host_command
from tools.io.capture import publish_new_json
from tools.io.evidence_io import (
    EvidenceError,
    check_deadline,
    no_links,
    read_bytes,
    require,
)
from tools.rf import native_apple as native
from tools.rf import native_binding, native_compare
from tools.rf.candidate_compare import _checked
from tools.rf.candidate_replay import _PROFILES, _document, _hex, _match

_WORKER_LIMIT = 64 * 1024 * 1024
_RECEIPT_LIMIT = 8192


@contextmanager
def _redacted(stage):
    # File errors, JSON keys and subprocess exceptions can all contain selectors.
    try:
        yield
    except (TimeoutError, subprocess.TimeoutExpired):
        raise TimeoutError(f"native DK {stage} deadline") from None
    except (
        OSError,
        ValueError,
        TypeError,
        KeyError,
        AttributeError,
        RuntimeError,
    ) as error:
        raise EvidenceError(
            f"native DK {stage} failed ({type(error).__name__})"
        ) from None


def _reference(inputs, binding, binding_kind=None):
    require(inputs["slot"] == "a", "DK A required")
    profile = _document(
        _checked(_PROFILES / "multifunction-rf-v2-a.json", inputs["profile_sha256"]),
        "DK A profile",
    )
    if binding_kind == native_binding.RUST_IDLE:
        device = native_binding.idle(inputs, binding)
        return device, device["inspection"]
    require(binding_kind is None, "unknown binding kind")
    previous, device = native_compare.verify_reference(inputs, profile, binding)
    require(
        device["session_id"] not in (inputs.get("session_id"), inputs.get("run_id")),
        "reused reference session",
    )
    return device, native_compare.reference_generation(binding, previous)


def _flash(inputs, image):
    manifest = _document(
        _checked(image / "manifest.json", inputs["candidate_manifest_sha256"]),
        "DK manifest",
    )
    for field in ("image_sha256", "profile_sha256", "profile_bin_sha256"):
        _match(manifest[field], _hex(inputs[field], field))
    _checked(image / "profile.bin", inputs["profile_bin_sha256"])
    _checked(image / "image.elf", _hex(manifest["elf_sha256"], "ELF"))
    flash = native_compare.verified_flash(image, manifest)
    require(0 < flash[1] <= 1024 * 1024, "invalid Flash span")
    if "flash_span" in manifest:
        _match(manifest["flash_span"], flash[1])
    return flash


def _verify(raw, inputs, reference, worker_pin, snapshot, flash):
    require(len(raw) <= _RECEIPT_LIMIT, "oversized DK receipt")
    record = _document(raw, "DK receipt")
    before = record["before"]
    # The preceding scene supplies this edge's snapshot, even on a reused peer.
    native_compare.opening(
        before, inputs | {"opening_snapshot_sha256": _hex(snapshot, "snapshot")}
    )
    device, baseline = reference
    native_compare.verify_boundary(record, before, device, worker_pin, flash)
    if type(baseline) is int:
        require(baseline <= before["generation"], "future Python reference")
    else:
        native_binding.check_opening(baseline, before)
    return record


def verify_edge(
    peer_inputs, image, binding, worker_pin, snapshot, path, pin, *, binding_kind=None
) -> dict:
    """Replay a single externally pinned receipt without a CLI or device lookup."""
    with _redacted("edge replay"):
        return _verify(
            _checked(Path(path), _hex(pin, "DK receipt")),
            peer_inputs,
            _reference(peer_inputs, binding, binding_kind),
            worker_pin,
            snapshot,
            _flash(peer_inputs, image),
        )


def _run(command, private, deadline):
    # The SWD worker is a descendant of the CLI. Own the entire process group
    # and bound the bytes read from its private streams even on failure.
    with TemporaryFile(dir=private) as stdout, TemporaryFile(dir=private) as stderr:
        check_deadline(deadline)
        child = subprocess.Popen(
            command,
            stdin=subprocess.DEVNULL,
            stdout=stdout,
            stderr=stderr,
            start_new_session=True,
        )
        try:
            with _redacted("process"):
                status = child.wait(timeout=deadline - time.monotonic())
        except BaseException as primary:
            try:
                with _redacted("cleanup"):
                    host_command.stop(child, grace=2)
            except BaseException as cleanup:  # noqa: BLE001 - retain both failures on interruption
                raise BaseExceptionGroup(
                    "DK verification and cleanup failed", [primary, cleanup]
                ) from None
            raise
        check_deadline(deadline)
        stdout.seek(0)
        stderr.seek(0)
        return status, stdout.read(_RECEIPT_LIMIT + 1), stderr.read(1)


class BoundaryVerifier:
    """Use an admitted peer only after its previous transport has exited."""

    def __init__(self, peer, image, worker, binding, private, *, binding_kind=None):
        from nrfix import resource_lease

        with _redacted("admission"):
            no_links(private)
            require(
                private.is_absolute() and not any(private.iterdir()),
                "private directory required",
            )
            self._inputs = peer.inputs.copy()
            self._reference = _reference(self._inputs, binding, binding_kind)
            device, _ = self._reference
            board = peer.board
            require(
                board.name == "dk_a"
                and resource_lease.canonical_identity("jlink", board.probe_serial)
                == device["resource_identity"],
                "different physical DK",
            )
            self._image = image.absolute()
            self._program = peer.program.absolute()
            self._manifest = peer.manifest.absolute()
            self._worker = private / "verify_dk"
            self._worker_pin = native._copy(worker, self._worker, _WORKER_LIMIT)
            self._worker.chmod(0o500)
            self._command = [
                str(self._program),
                "dk",
                "verify",
                "--port",
                board.port,
                "--probe-serial",
                str(board.probe_serial),
                "--current",
                str(self._image),
                "--current-pin",
                self._inputs["candidate_manifest_sha256"],
                "--worker",
                str(self._worker),
                "--worker-pin",
                self._worker_pin,
            ]
            self._attempted = set()
            self._check_inputs(time.monotonic() + 60)

    def require_fresh(self, session_id, run_id):
        device, _ = self._reference
        require(
            device["session_id"] not in (session_id, run_id), "reused reference session"
        )

    def _check_inputs(self, deadline):
        inputs = self._inputs
        flash = _flash(inputs, self._image)
        for path, pin, limit in (
            (self._manifest, inputs["candidate_manifest_sha256"], 1024 * 1024),
            (
                self._manifest.with_name("profile.bin"),
                inputs["profile_bin_sha256"],
                1024 * 1024,
            ),
            (self._worker, self._worker_pin, _WORKER_LIMIT),
            (self._program, inputs["native_sha256"], 128 * 1024 * 1024),
        ):
            actual, size, _ = read_bytes(path, limit=limit, deadline=deadline)
            require(size > 0 and actual == pin, "native input drift")
        return flash

    def check(self, snapshot: str, output: Path, deadline: float) -> tuple[dict, str]:
        """Run once within an absolute monotonic deadline and publish a new receipt."""
        with _redacted("verification"):
            check_deadline(deadline)
            _hex(snapshot, "snapshot")
            require(snapshot not in self._attempted, "already attempted boundary")
            no_links(output)
            require(
                output.parent.is_dir() and not output.exists(), "new output required"
            )
            self._check_inputs(deadline)
            self._attempted.add(snapshot)
            status, raw, stderr = _run(
                [*self._command, "--expect-snapshot", snapshot],
                self._worker.parent,
                deadline,
            )
            flash = self._check_inputs(deadline)
            require(status == 0 and not stderr, "native DK verify failed")
            require(
                raw.endswith(b"\n") and raw.count(b"\n") == 1, "invalid CLI framing"
            )
            record = _verify(
                raw, self._inputs, self._reference, self._worker_pin, snapshot, flash
            )
            check_deadline(deadline)
            pin = publish_new_json(
                output, record, on_commit=lambda _: check_deadline(deadline)
            )
            # Once admitted, compare each subsequent SWD check to its predecessor.
            device, _ = self._reference
            self._reference = device, record["after"].copy()
            return record, pin
