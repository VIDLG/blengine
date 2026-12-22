"""Deterministic tests for the single-protocol Rust desktop fixture owner seam."""

from __future__ import annotations

import hashlib
import tempfile
import unittest
from pathlib import Path

from tests.peripherals.nrf52840.nrfix_controller import (
    FaultRequest,
    GattOwnerSpec,
    NativeFixtureError,
    NativeGattOwner,
    require_clean_close,
)


class NativeFixtureTests(unittest.TestCase):
    def make_owner(self) -> tuple[NativeGattOwner, Path]:
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        cli = root / "nrfix"
        cli.write_text(
            """#!/bin/sh
printf '%s\\n' '{"event":"advertising","generation":1,"database_epoch":1}'
printf '%s\\n' '{"event":"peer-connected","timestamp_us":10,"conn_id":1,"generation":1,"peer_hex":"01020304050607","mtu":247,"conn_interval_1250us":24}'
while IFS= read -r line; do
  case "$line" in
    *'"op":"arm-fault"'*)
      printf '%s\\n' '{"event":"ack","op":"arm-fault"}'
      printf '%s\\n' '{"event":"fault-completed","timestamp_us":20,"conn_id":1,"generation":1,"seq":1,"outcome":1,"att_code":14}'
      ;;
    *'"op":"publish"'*)
      printf '%s\\n' '{"event":"ack","op":"publish"}'
      ;;
    *'"op":"end-link"'*)
      printf '%s\\n' '{"event":"ack","op":"end-link"}'
      printf '%s\\n' '{"event":"peer-disconnected","timestamp_us":30,"conn_id":1,"generation":1,"peer_hex":"01020304050607","reason":19}'
      ;;
    *'"op":"finish"'*)
      printf '%s\\n' '{"event":"finished"}'
      printf '%s\\n' '{"mode":0,"active_connections":0,"active_fault_rules":0,"generation":1,"resyncs":0}'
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
        spec = GattOwnerSpec(
            cli=cli,
            cli_sha256=hashlib.sha256(cli.read_bytes()).hexdigest(),
            manifest=manifest,
            manifest_sha256=hashlib.sha256(manifest.read_bytes()).hexdigest(),
            port="/dev/test",
            probe_serial="123",
        )
        return NativeGattOwner(spec), root

    def test_fault_request_is_strict_and_canonical(self) -> None:
        request = FaultRequest(
            operation="write",
            role="read-write",
            decision="reject",
            att_error_code=0x03,
        )
        self.assertEqual(
            request.document(conn_id=1, seq=7),
            {
                "op": "arm-fault",
                "conn_id": 1,
                "seq": 7,
                "operation": "write",
                "role": "read-write",
                "decision": "reject",
                "att_error_code": 0x03,
                "delay_ms": 0,
                "disconnect_on_capture": False,
                "hold_ms": 15_000,
            },
        )
        with self.assertRaisesRegex(NativeFixtureError, "ATT error"):
            FaultRequest("write", "read-write", att_error_code=0x00).document()

    def test_owner_runs_advertising_connected_fault_and_finish(self) -> None:
        owner, _ = self.make_owner()
        with owner:
            owner.wait_advertising(timeout=5)
            owner.arm_after_connected(FaultRequest("write", "read-write"))
            owner.join_fault(timeout=5)
            self.assertIsNotNone(owner.terminal)
            assert owner.terminal is not None
            self.assertEqual(owner.terminal["event"], "fault-completed")
            self.assertEqual(owner.terminal["att_code"], 14)
            close = require_clean_close(owner.finish(timeout=5))
            self.assertEqual(close["mode"], 0)

    def test_owner_waits_for_a_handoff_before_arm(self) -> None:
        owner, root = self.make_owner()
        marker = root / "subscription-enabled"
        with owner:
            owner.wait_advertising(timeout=5)
            owner.arm_after_connected(
                FaultRequest("ccc", "updates"),
                marker=marker,
            )
            marker.write_text("ready\n", encoding="ascii")
            owner.join_fault(timeout=5)
            assert owner.terminal is not None
            self.assertEqual(owner.terminal["att_code"], 14)
            require_clean_close(owner.finish(timeout=5))

    def test_owner_requests_end_link_and_publish(self) -> None:
        owner, _ = self.make_owner()
        with owner:
            owner.wait_advertising(timeout=5)
            owner.wait_connected(timeout=5)
            ack = owner.publish("updates", b"\x01\x02", mode="notify", timeout=5)
            self.assertEqual(ack["op"], "publish")
            disc = owner.end_link(timeout=5)
            self.assertEqual(disc["event"], "peer-disconnected")
            require_clean_close(owner.finish(timeout=5))

    def test_owner_rejects_changed_inputs_before_start(self) -> None:
        owner, _ = self.make_owner()
        owner.spec.cli.write_bytes(b"changed")
        with self.assertRaisesRegex(NativeFixtureError, "CLI digest"):
            owner.start()


if __name__ == "__main__":
    unittest.main()
