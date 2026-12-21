"""Deterministic tests for the Rust desktop fixture owner seam."""

from __future__ import annotations

import hashlib
import tempfile
import unittest
from pathlib import Path

from tools.desktop.native_fixture import (
    FaultRequest,
    GattOwnerSpec,
    NativeFixtureError,
    NativeGattOwner,
)


class NativeFixtureTests(unittest.TestCase):
    def make_owner(self) -> tuple[NativeGattOwner, Path]:
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        cli = root / "nrfix"
        cli.write_text(
            """#!/bin/sh
printf '%s\\n' '{\"event\":\"connected\"}'
while IFS= read -r line; do
  case \"$line\" in
    *'\"op\":\"fault\"'*)
      printf '%s\\n' '{\"event\":\"held\",\"ticket-sha256\":\"ticket\"}'
      printf '%s\\n' '{\"event\":\"terminal\",\"outcome\":\"rejected\"}'
      ;;
    *'"op":"release"'*) ;;
    *'"op":"drop-peer"'*)
      printf '%s\n' '{"event":"peer-drop-requested","binding_sha256":"binding"}'
      ;;
    *'"op":"finish"'*)
      printf '%s\\n' '{\"event\":\"finished\"}'
      printf '%s\\n' '{\"idle\":true,\"generation\":1,\"snapshot_sha256\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}'
      exit 0
      ;;
  esac
done
""",
            encoding="utf-8",
        )
        cli.chmod(0o700)
        manifest = root / "manifest.json"
        manifest.write_text("{}\n", encoding="utf-8")
        profile = root / "profile.bin"
        profile.write_bytes(b"profile")
        spec = GattOwnerSpec(
            cli=cli,
            cli_sha256=hashlib.sha256(cli.read_bytes()).hexdigest(),
            manifest=manifest,
            manifest_sha256=hashlib.sha256(manifest.read_bytes()).hexdigest(),
            profile=profile,
            port="/dev/test",
            probe_serial="123",
            opening_snapshot="a" * 64,
        )
        return NativeGattOwner(spec), root

    def test_fault_request_is_strict_and_canonical(self) -> None:
        request = FaultRequest(
            operation="write",
            role="read-write",
            before=b"old",
            requested=b"new",
        )
        self.assertEqual(
            request.document(),
            {
                "op": "fault",
                "operation": "write",
                "role": "read-write",
                "decision": "reject",
                "before": "6f6c64",
                "requested": "6e6577",
                "arm_ms": 5000,
                "hold_ms": 30000,
                "defer": False,
            },
        )
        with self.assertRaisesRegex(NativeFixtureError, "CCC"):
            FaultRequest("ccc", "updates", b"\0", b"\1").document()

    def test_owner_runs_connected_fault_terminal_and_finish(self) -> None:
        owner, _ = self.make_owner()
        with owner:
            owner.arm_after_connected(
                FaultRequest("write", "read-write", b"old", b"new")
            )
            owner.join_fault(timeout=5)
            self.assertEqual(
                owner.terminal, {"event": "terminal", "outcome": "rejected"}
            )
            owner.finish(timeout=5)

    def test_owner_waits_for_a_handoff_before_arm(self) -> None:
        owner, root = self.make_owner()
        marker = root / "subscription-enabled"
        with owner:
            owner.arm_after_connected(
                FaultRequest("ccc", "updates", b"\0\0", b"\1\0"),
                marker=marker,
            )
            # The worker has already consumed Connected, but must not send the fault yet.
            marker.write_text("ready\n", encoding="ascii")
            owner.join_fault(timeout=5)
            self.assertEqual(owner.terminal["outcome"], "rejected")
            owner.finish(timeout=5)

    def test_owner_requests_a_bound_peer_drop(self) -> None:
        owner, _ = self.make_owner()
        with owner:
            event = owner.drop_peer("binding", timeout=5)
            self.assertEqual(event["event"], "peer-drop-requested")
            owner.finish(timeout=5)

    def test_owner_rejects_changed_inputs_before_start(self) -> None:
        owner, _ = self.make_owner()
        owner.spec.cli.write_bytes(b"changed")
        with self.assertRaisesRegex(NativeFixtureError, "CLI digest"):
            owner.start()


if __name__ == "__main__":
    unittest.main()
