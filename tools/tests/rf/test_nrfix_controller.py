"""Unit tests for shared Layer 2 single-protocol nrfix controller and profile loader."""

from __future__ import annotations

import hashlib
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path
from unittest.mock import patch

from tests.peripherals.nrf52840 import fixture_profile, nrfix_controller
from tests.peripherals.nrf52840.nrfix_controller import (
    FaultRequest,
    GattOwnerSpec,
    NativeFixtureError,
    NrfixGattController,
    require_clean_close,
)


def _sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


_FAKE_CLI_SCRIPT = textwrap.dedent(
    """\
    import json, sys

    def emit(obj):
        sys.stdout.write(json.dumps(obj, separators=(",", ":")) + "\\n")
        sys.stdout.flush()

    emit({"event": "advertising", "mode": 1})
    emit({"event": "peer-connected", "conn_id": 7})

    for line in sys.stdin:
        cmd = json.loads(line)
        op = cmd["op"]
        if op == "renew-lease":
            emit({"event": "ack", "op": "renew-lease", "lease_seconds": cmd["lease_seconds"]})
        elif op == "update-advertising":
            emit({"event": "advertising-updated", "local_name": cmd["local_name"], "connectable": cmd["connectable"]})
        elif op == "mutate-gatt":
            emit({"event": "gatt-changed", "mutation": cmd["mutation"]})
        elif op == "publish":
            emit({"event": "ack", "op": "publish", "role": cmd["role"], "mode": cmd["mode"]})
        elif op == "arm-fault":
            emit({"event": "ack", "op": "arm-fault", "seq": cmd["seq"]})
            if cmd["decision"] == "hold":
                emit({"event": "fault-held", "conn_id": cmd["conn_id"], "seq": cmd["seq"]})
            else:
                emit({"event": "fault-completed", "conn_id": cmd["conn_id"], "seq": cmd["seq"], "outcome": cmd["decision"]})
        elif op == "resolve-fault":
            emit({
                "event": "fault-completed",
                "conn_id": cmd["conn_id"],
                "seq": cmd["seq"],
                "outcome": 1 if cmd["decision"] == "commit" else 2,
                "att_code": cmd["att_error_code"],
            })
        elif op == "end-link":
            emit({"event": "peer-disconnected", "conn_id": cmd["conn_id"], "reason": cmd["reason"]})
        elif op == "finish":
            emit({"event": "finished"})
            emit({
                "mode": 0,
                "active_connections": 0,
                "active_fault_rules": 0,
                "resyncs": 0,
            })
            break
    """
)


class NrfixControllerTests(unittest.TestCase):
    def test_fault_request_document_validation(self) -> None:
        immediate = FaultRequest(
            operation="write", role="read-write", decision="reject", att_error_code=0x03
        ).document(conn_id=2, seq=4)
        self.assertEqual(immediate["op"], "arm-fault")
        self.assertEqual(immediate["conn_id"], 2)
        self.assertEqual(immediate["seq"], 4)
        self.assertEqual(immediate["decision"], "reject")
        self.assertEqual(immediate["att_error_code"], 0x03)

        deferred = FaultRequest(
            operation="read",
            role="read-only",
            decision="reject",
            att_error_code=0x0E,
            defer=True,
            hold_ms=5000,
        ).document()
        self.assertEqual(deferred["decision"], "hold")
        self.assertEqual(deferred["hold_ms"], 5000)

        with self.assertRaises(NativeFixtureError):
            FaultRequest(operation="bad", role="read-only").document()
        with self.assertRaises(NativeFixtureError):
            FaultRequest(operation="read", role="unknown").document()
        with self.assertRaises(NativeFixtureError):
            FaultRequest(
                operation="read",
                role="read-only",
                decision="commit",
                att_error_code=0x03,
            ).document()
        with self.assertRaises(NativeFixtureError):
            FaultRequest(operation="read", role="read-only", hold_ms=0).document()

    def test_require_clean_close_rejects_dirty_or_non_idle_state(self) -> None:
        clean = {
            "mode": 0,
            "active_connections": 0,
            "active_fault_rules": 0,
        }
        self.assertEqual(require_clean_close(clean, "dk-a"), clean)
        for bad in (
            None,
            "bad",
            {"mode": 1, "active_connections": 0, "active_fault_rules": 0},
            {"mode": 0, "active_connections": 1, "active_fault_rules": 0},
            {"mode": 0, "active_connections": 0, "active_fault_rules": 1},
        ):
            with self.subTest(bad=bad), self.assertRaises(NativeFixtureError):
                require_clean_close(bad, "dk-a")

    def test_full_duplex_ndjson_roundtrip_and_deferred_fault_resolution(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cli = root / "fake-nrfix.py"
            cli.write_text(_FAKE_CLI_SCRIPT, encoding="utf-8")
            manifest = root / "manifest.json"
            manifest.write_text('{"schema": 1}', encoding="utf-8")
            ack_marker = root / "armed.marker"
            term_marker = root / "done.marker"

            spec = GattOwnerSpec(
                cli=cli,
                cli_sha256=_sha256(cli),
                manifest=manifest,
                manifest_sha256=_sha256(manifest),
                port="/dev/cu.usbmodem-test",
                probe_serial="001050000001",
                seconds=30,
            )

            class _PythonScriptController(NrfixGattController):
                def _argv(self) -> list[str]:
                    return [sys.executable, "-u", str(self.spec.cli)]

            with _PythonScriptController(spec) as owner:
                adv = owner.wait_advertising(timeout=5)
                self.assertEqual(adv["event"], "advertising")

                conn = owner.wait_connected(timeout=5)
                self.assertEqual(conn["conn_id"], 7)
                self.assertEqual(owner.conn_id, 7)

                lease_ack = owner.renew_lease(90, timeout=5)
                self.assertEqual(lease_ack["lease_seconds"], 90)

                adv_upd = owner.update_advertising(
                    "RF-Dyn", connectable=False, timeout=5
                )
                self.assertEqual(adv_upd["local_name"], "RF-Dyn")
                self.assertFalse(adv_upd["connectable"])

                gatt_upd = owner.mutate_gatt("add-service", "fd77", timeout=5)
                self.assertEqual(gatt_upd["mutation"], "add-service")

                pub_ack = owner.publish(
                    "updates", b"\xde\xad", mode="notify", timeout=5
                )
                self.assertEqual(pub_ack["role"], "updates")

                terminal = owner.fault(
                    FaultRequest(
                        operation="read",
                        role="read-only",
                        decision="reject",
                        att_error_code=0x0E,
                        defer=True,
                    ),
                    timeout=5,
                    ack_marker=ack_marker,
                    terminal_ack_marker=term_marker,
                )
                self.assertEqual(terminal["conn_id"], 7)
                self.assertEqual(terminal["outcome"], 2)
                self.assertEqual(terminal["att_code"], 0x0E)
                self.assertEqual(ack_marker.read_text(encoding="ascii"), "ready\n")
                self.assertEqual(term_marker.read_text(encoding="ascii"), "ready\n")

                disc = owner.end_link(reason=0x13, timeout=5)
                self.assertEqual(disc["conn_id"], 7)
                self.assertEqual(disc["reason"], 0x13)

                final = owner.finish(timeout=5)
                require_clean_close(final, "test-dk")

    def test_spec_validation_rejects_digest_mismatch(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cli = root / "cli"
            cli.write_bytes(b"cli")
            manifest = root / "manifest.json"
            manifest.write_bytes(b"{}")
            spec = GattOwnerSpec(
                cli=cli,
                cli_sha256="0" * 64,
                manifest=manifest,
                manifest_sha256=_sha256(manifest),
                port="/dev/cu.test",
                probe_serial="1234",
            )
            with self.assertRaisesRegex(NativeFixtureError, "CLI digest mismatch"):
                spec.validate()


class FixtureProfileTests(unittest.TestCase):
    def test_load_slot_profiles_a_and_b_are_distinct_and_complete(self) -> None:
        a = fixture_profile.load_slot_profile("a")
        b = fixture_profile.load_slot_profile("b")
        self.assertNotEqual(a.profile_id, b.profile_id)
        self.assertNotEqual(a.local_name, b.local_name)
        self.assertNotEqual(a.service_uuid, b.service_uuid)
        self.assertEqual(a.service_uuid, a.primary_service_uuid)

        for prof in (a, b):
            roles = {ch.role for ch in prof.characteristics}
            self.assertEqual(
                roles,
                {"read-write", "updates", "indications", "read-only", "write-only"},
            )
            ro = prof.characteristic_for_role("read-only")
            self.assertEqual(ro.properties, fixture_profile.PROPERTY_BITS["read"])
            self.assertTrue(ro.initial_value)
            updates = prof.characteristic_for_role("updates")
            self.assertTrue(
                updates.properties & fixture_profile.PROPERTY_BITS["notify"]
            )

        with self.assertRaises(ValueError):
            fixture_profile.load_slot_profile("c")

    def test_load_profile_view_delegates_to_pyo3_when_present(self) -> None:
        path = (
            nrfix_controller.Path(fixture_profile.PROFILES_DIR)
            / "multifunction-rf-v2-a.json"
        )
        baseline = fixture_profile.load_profile_view(path)

        payload = {
            "profile_id": baseline.profile_id,
            "local_name": baseline.local_name,
            "primary_service_uuid": baseline.primary_service_uuid,
            "notification_value_hex": baseline.notification_value.hex(),
            "characteristics": [
                {
                    "role": c.role,
                    "uuid": c.uuid,
                    "properties": c.properties,
                    "initial_value_hex": c.initial_value.hex(),
                    "descriptors": [
                        {
                            "uuid": d.uuid,
                            "properties": d.properties,
                            "initial_value_hex": d.initial_value.hex(),
                        }
                        for d in c.descriptors
                    ],
                }
                for c in baseline.characteristics
            ],
        }

        class _FakeNrfix:
            @staticmethod
            def load_profile(requested: Path) -> dict[str, object]:
                assert requested == path
                return payload

        with patch.dict(sys.modules, {"nrfix": _FakeNrfix}):
            via_pyo3 = fixture_profile.load_profile_view(path)
        self.assertEqual(via_pyo3, baseline)


if __name__ == "__main__":
    unittest.main()
