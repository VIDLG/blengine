"""Unit tests for shared Layer 2 single-protocol nrfix controller and profile loader."""

from __future__ import annotations

import hashlib
import io
import json
import sys
import tempfile
import textwrap
import threading
import time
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
from tools.rf.peer_hold import _NativePeerHold
from tools.rf.spec import CANCELLATION_SCENE
from tools.tests.rf.fault_fixtures import fault_trace, handles


def _sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


_FAKE_CLI_SCRIPT = f"handles = {handles()!r}\n" + textwrap.dedent(
    """\
    import json, sys

    def emit(obj):
        sys.stdout.write(json.dumps(obj, separators=(",", ":")) + "\\n")
        sys.stdout.flush()

    emit({"event": "advertising", "mode": 1, "generation": 23})
    emit({"event": "peer-connected", "conn_id": 7, "generation": 23, "timestamp_us": 10})

    for line in sys.stdin:
        cmd = json.loads(line)
        op = cmd["op"]
        if op == "renew-lease":
            emit({"event": "ack", "op": "renew-lease", "lease_seconds": cmd["lease_seconds"]})
        elif op == "update-advertising":
            emit({"event": "ack", "op": "update-advertising"})
            emit({"event": "advertising-updated", "local_name": cmd["local_name"], "connectable": cmd["connectable"]})
        elif op == "mutate-gatt":
            emit({"event": "gatt-mutated", "database_epoch": 2, "service_count": 1})
            emit({"event": "gatt-changed", "mutation": cmd["mutation"]})
        elif op == "publish":
            emit({"event": "ack", "op": "publish", "role": cmd["role"], "mode": cmd["mode"]})
        elif op == "arm-fault":
            emit({"event": "ack", "op": "arm-fault"})
            if cmd["decision"] == "hold":
                emit({"event": "fault-held", "conn_id": cmd["conn_id"], "seq": cmd["seq"],
                      "generation": 23, "timestamp_us": 20, "operation": cmd["operation"],
                      "handle": handles[cmd["role"].replace("-", "_")], "value_len": 0})
            else:
                emit({"event": "fault-completed", "conn_id": cmd["conn_id"], "seq": cmd["seq"], "outcome": cmd["decision"]})
        elif op == "resolve-fault":
            emit({"event": "ack", "op": "resolve-fault"})
            emit({
                "event": "fault-completed",
                "generation": 23,
                "timestamp_us": 30,
                "decision": cmd["decision"],
                "conn_id": cmd["conn_id"],
                "seq": cmd["seq"],
                "outcome": 1 if cmd["decision"] == "commit" else 2,
                "att_code": cmd["att_error_code"],
            })
        elif op == "end-link":
            emit({"event": "ack", "op": "end-link"})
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
    def _owner(
        self, script: str = _FAKE_CLI_SCRIPT, *, persistent: bool = True
    ) -> NrfixGattController:
        root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        cli = root / "stub.py"
        cli.write_text(script, encoding="utf-8")
        manifest = root / "manifest.json"
        manifest.write_text("{}", encoding="utf-8")

        class _Stub(NrfixGattController):
            def _argv(self) -> list[str]:
                return [sys.executable, "-u", *super()._argv()]

        return _Stub(
            GattOwnerSpec(
                cli,
                _sha256(cli),
                manifest,
                _sha256(manifest),
                "stub",
                "stub",
                persistent=persistent,
            )
        )

    def test_fault_hold_uses_one_link_and_real_controller_acks(self) -> None:
        target, trace = fault_trace(CANCELLATION_SCENE)
        with self._owner(persistent=False) as owner:
            argv = owner._argv()
            self.assertEqual(argv.count("--persistent"), 1)
            self.assertEqual(argv[argv.index("--persistent") + 1], "false")
            owner.handles = handles()
            owner.wait_advertising(timeout=2)
            hold = _NativePeerHold(
                controller=owner,
                role=trace["role"],
                operation=trace["operation"],
                target_uuid=target["uuid"],
                requested=b"",
                decision=trace["decision"],
                guard=lambda: None,
                deadline=time.monotonic() + 3,
            )
            hold.arm()
            hold.require_held()
            hold.resolve("commit")
            hold.require_receipt("read", "commit")
            self.assertEqual(hold.evidence(), trace)
            self.assertEqual(owner.resolve_ack, trace["resolve_ack"])
            # A later failed resolution must not borrow this successful ACK.
            owner._enqueue("stdout", json.dumps(trace["terminal"]))
            with self.assertRaisesRegex(NativeFixtureError, "already completed"):
                owner.resolve_fault(trace["seq"], decision="commit", timeout=1)
            self.assertIsNone(owner.resolve_ack)
            owner.end_link(timeout=2)
            require_clean_close(owner.finish(timeout=2))

    def test_nonpersistent_rejects_reused_slot_before_command_and_during_wait(
        self,
    ) -> None:
        _, trace = fault_trace(CANCELLATION_SCENE)
        first = trace["connected"]
        disconnected = first | {"event": "peer-disconnected", "timestamp_us": 11}
        second = first | {"timestamp_us": 12}
        for before_command in (False, True):
            with self.subTest(before_command=before_command):
                owner = self._owner(persistent=False)
                for event in (first, disconnected, second, trace["held"]):
                    owner._enqueue("stdout", json.dumps(event))
                self.assertEqual(owner.wait_connected(timeout=1), first)
                with self.assertRaisesRegex(NativeFixtureError, "unexpected reconnect"):
                    if before_command:
                        owner.arm_fault(
                            FaultRequest("read", "read-write", defer=True), timeout=1
                        )
                    else:
                        owner.wait_fault_held(trace["seq"], timeout=1)
                with self.assertRaisesRegex(NativeFixtureError, "unexpected reconnect"):
                    owner.wait_fault_held(trace["seq"], timeout=1)

        owner = self._owner()
        self.assertNotIn("--persistent", owner._argv())
        for event in (first, disconnected, second):
            owner._enqueue("stdout", json.dumps(event))
        self.assertEqual(owner.wait_connected(timeout=1), first)
        self.assertEqual(owner.wait_disconnected(timeout=1), disconnected)
        self.assertEqual(owner.wait_connected(timeout=1), second)

    def test_persistent_requires_a_real_boolean(self) -> None:
        for invalid in (0, 1, "false", None):
            with (
                self.subTest(invalid=invalid),
                self.assertRaisesRegex(NativeFixtureError, "persistent"),
            ):
                self._owner(persistent=invalid)

    def test_reader_overflow_is_sticky_even_with_pending_match_and_drains_to_eof(
        self,
    ) -> None:
        with patch.object(nrfix_controller, "MAX_QUEUED_EVENTS", 2, create=True):
            owner = self._owner()
            owner._buffer_unmatched({"event": "advertising"})
            stream = io.StringIO('{"event":"finished"}\n' * 1000)
            pump = threading.Thread(
                target=owner._pump, args=(stream, "stdout"), daemon=True
            )
            pump.start()
            pump.join(timeout=1)
            self.assertFalse(pump.is_alive())
            self.assertEqual(stream.tell(), len(stream.getvalue()))
            self.assertLessEqual(owner._events.qsize(), 2)
            with self.assertRaisesRegex(NativeFixtureError, "overflow"):
                owner.wait_advertising(timeout=1)
            with self.assertRaisesRegex(NativeFixtureError, "overflow"):
                owner._drain_unread_into_pending()
            with self.assertRaisesRegex(NativeFixtureError, "overflow"):
                owner.finish(timeout=1)

    def test_raw_capture_limits_include_stderr_and_unterminated_lines(self) -> None:
        for kind, data in (("stderr", "one\ntwo\nthree\n"), ("stdout", "x" * 1000)):
            with (
                self.subTest(kind=kind),
                patch.object(nrfix_controller, "MAX_RAW_LINES", 2, create=True),
                patch.object(nrfix_controller, "MAX_LINE_CHARS", 64, create=True),
            ):
                owner = self._owner()
                stream = io.StringIO(data)
                owner._pump(stream, kind)
                self.assertEqual(stream.tell(), len(data))
                self.assertLessEqual(len(owner.raw_lines), 2)
                self.assertTrue(all(len(line) <= 64 for _, line in owner.raw_lines))
                with self.assertRaisesRegex(NativeFixtureError, "overflow"):
                    owner.wait_event("finished", timeout=0.1)

    def test_finish_rejects_late_overflow_and_close_does_not_block_the_pipe(
        self,
    ) -> None:
        script = """
import sys
sys.stdin.readline()
print('{"event":"finished"}')
print('{"mode":0,"active_connections":0,"active_fault_rules":0,"resyncs":0}', flush=True)
for _ in range(20000):
    print('diagnostic', file=sys.stderr)
"""
        with patch.object(nrfix_controller, "MAX_RAW_LINES", 8, create=True):
            owner = self._owner(script)
            owner.start()
            started = time.monotonic()
            try:
                with self.assertRaisesRegex(NativeFixtureError, "overflow"):
                    owner.finish(timeout=3)
            finally:
                owner.close()
            self.assertLess(time.monotonic() - started, 3)
            self.assertFalse(owner._stderr_thread.is_alive())
            self.assertLessEqual(len(owner.raw_lines), 8)

    def test_fault_terminal_does_not_substitute_for_either_ack(self) -> None:
        for missing in ("arm-fault", "resolve-fault", "fault-completed"):
            with self.subTest(missing=missing):
                owner = self._owner(
                    _FAKE_CLI_SCRIPT.replace(
                        "def emit(obj):",
                        f"def emit(obj):\n    if obj.get('op', obj['event']) == {missing!r}: return",
                    )
                )
                marker = owner.spec.cli.parent / "terminal"
                with owner:
                    owner.wait_connected(timeout=2)
                    with self.assertRaises(NativeFixtureError):
                        owner.fault(
                            FaultRequest("read", "read-only", defer=True),
                            timeout=0.2,
                            terminal_ack_marker=marker,
                        )
                    self.assertFalse(marker.exists())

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
            "resyncs": 0,
        }
        self.assertEqual(require_clean_close(clean, "dk-a"), clean)
        for bad in (
            None,
            "bad",
            {"mode": 0, "active_connections": 0, "active_fault_rules": 0},
            {"mode": 0, "active_connections": 0, "active_fault_rules": 0, "resyncs": 1},
            {
                "event": "finished",
                "mode": 0,
                "active_connections": 0,
                "active_fault_rules": 0,
                "resyncs": 0,
            },
            {"mode": 1, "active_connections": 0, "active_fault_rules": 0, "resyncs": 0},
            {"mode": 0, "active_connections": 1, "active_fault_rules": 0, "resyncs": 0},
            {"mode": 0, "active_connections": 0, "active_fault_rules": 1, "resyncs": 0},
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
                self.assertIsNone(owner._connected)
                self.assertEqual(owner.conn_id, 1)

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

    def test_close_wakes_waiting_fault_thread_and_events_skips_malformed_lines(
        self,
    ) -> None:
        script = (
            "import json, sys\n"
            "print(json.dumps({'event': 'advertising', 'generation': 1, 'database_epoch': 1}), flush=True)\n"
            "print('', flush=True)\n"
            "print(json.dumps({'event': 'peer-connected', 'conn_id': 3, 'generation': 1}), flush=True)\n"
            "print('not-json-noise', flush=True)\n"
            "for line in sys.stdin:\n"
            "    if json.loads(line).get('op') == 'finish':\n"
            "        print(json.dumps({'event': 'finished'}), flush=True)\n"
            "        break\n"
        )
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cli = root / "stub.py"
            cli.write_text(script, encoding="utf-8")
            manifest = root / "manifest.json"
            manifest.write_text("{}", encoding="utf-8")
            missing_marker = root / "never-created.marker"

            spec = GattOwnerSpec(
                cli=cli,
                cli_sha256=_sha256(cli),
                manifest=manifest,
                manifest_sha256=_sha256(manifest),
                port="/dev/cu.test",
                probe_serial="001050000001",
                seconds=60,
            )

            class _PythonScriptController(NrfixGattController):
                def _argv(self) -> list[str]:
                    return [sys.executable, "-u", str(self.spec.cli)]

            owner = _PythonScriptController(spec)
            owner.start()
            try:
                owner.wait_advertising(timeout=5)
                owner.arm_after_connected(
                    FaultRequest(operation="read", role="read-only"),
                    marker=missing_marker,
                    timeout=60,
                )
                import time

                deadline = time.monotonic() + 2.0
                while owner._connected is None and time.monotonic() < deadline:
                    time.sleep(0.02)
                self.assertIsNotNone(owner._connected)
                assert owner._fault_thread is not None
                self.assertTrue(owner._fault_thread.is_alive())
            finally:
                started = time.monotonic()
                owner.close()
                elapsed = time.monotonic() - started
            self.assertLess(elapsed, 2.0)
            assert owner._fault_thread is not None
            self.assertFalse(owner._fault_thread.is_alive())
            self.assertIsNone(owner._fault_error)
            # Malformed / blank stdout lines must not crash `.events`.
            event_names = [e["event"] for e in owner.events if "event" in e]
            self.assertIn("advertising", event_names)
            self.assertIn("peer-connected", event_names)

    def test_renew_lease_preserves_buffered_async_events_and_strict_clean_close(
        self,
    ) -> None:
        script = (
            "import json, sys\n"
            "print(json.dumps({'event': 'advertising', 'generation': 1, 'database_epoch': 1}), flush=True)\n"
            "for line in sys.stdin:\n"
            "    req = json.loads(line)\n"
            "    if req.get('op') == 'renew-lease':\n"
            "        print(json.dumps({'event': 'peer-disconnected', 'conn_id': 1, 'reason': 19}), flush=True)\n"
            "        print(json.dumps({'event': 'ack', 'op': 'renew-lease'}), flush=True)\n"
            "    elif req.get('op') == 'finish':\n"
            "        print(json.dumps({'event': 'finished'}), flush=True)\n"
            "        break\n"
        )
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cli = root / "stub_renew.py"
            cli.write_text(script, encoding="utf-8")
            manifest = root / "manifest.json"
            manifest.write_text("{}", encoding="utf-8")
            spec = GattOwnerSpec(
                cli=cli,
                cli_sha256=_sha256(cli),
                manifest=manifest,
                manifest_sha256=_sha256(manifest),
                port="/dev/cu.test",
                probe_serial="001050000001",
                seconds=60,
            )

            class _PythonScriptController(NrfixGattController):
                def _argv(self) -> list[str]:
                    return [sys.executable, "-u", str(self.spec.cli)]

            with _PythonScriptController(spec) as owner:
                owner.wait_advertising(timeout=5)
                owner.renew_lease(60, timeout=5)
                disconnected = owner.wait_disconnected(timeout=5)
                self.assertEqual(disconnected["event"], "peer-disconnected")

        with self.assertRaises(NativeFixtureError):
            require_clean_close(
                {"mode": False, "active_connections": 0, "active_fault_rules": 0}
            )
        with self.assertRaises(NativeFixtureError):
            require_clean_close(
                {"mode": -0.0, "active_connections": 0, "active_fault_rules": 0}
            )

    def test_stale_unread_events_are_drained_and_resolve_fault_consumes_ack(
        self,
    ) -> None:
        script = (
            "import json, sys\n"
            "def emit(o): print(json.dumps(o), flush=True)\n"
            "emit({'event': 'advertising', 'mode': 1})\n"
            "emit({'event': 'peer-connected', 'conn_id': 9})\n"
            "emit({'event': 'peer-disconnected', 'conn_id': 9, 'reason': 8})\n"
            "for line in sys.stdin:\n"
            "    req = json.loads(line)\n"
            "    op = req.get('op')\n"
            "    if op == 'arm-fault':\n"
            "        emit({'event': 'ack', 'op': 'arm-fault', 'seq': req['seq']})\n"
            "        emit({'event': 'fault-held', 'conn_id': req['conn_id'], 'seq': req['seq']})\n"
            "    elif op == 'resolve-fault':\n"
            "        emit({'event': 'fault-completed', 'conn_id': req['conn_id'], 'seq': req['seq'], 'outcome': 1, 'att_code': 0})\n"
            "        emit({'event': 'ack', 'op': 'resolve-fault'})\n"
            "    elif op == 'end-link':\n"
            "        emit({'event': 'ack', 'op': 'end-link'})\n"
            "        emit({'event': 'peer-disconnected', 'conn_id': req['conn_id'], 'reason': req['reason']})\n"
            "    elif op == 'finish':\n"
            "        emit({'event': 'finished'})\n"
            "        emit({'mode': 0, 'active_connections': 0, 'active_fault_rules': 0, 'resyncs': 0})\n"
            "        break\n"
        )
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cli = root / "stub_stale.py"
            cli.write_text(script, encoding="utf-8")
            manifest = root / "manifest.json"
            manifest.write_text("{}", encoding="utf-8")
            spec = GattOwnerSpec(
                cli=cli,
                cli_sha256=_sha256(cli),
                manifest=manifest,
                manifest_sha256=_sha256(manifest),
                port="/dev/cu.test",
                probe_serial="001050000001",
                seconds=30,
            )

            class _PythonScriptController(NrfixGattController):
                def _argv(self) -> list[str]:
                    return [sys.executable, "-u", str(self.spec.cli)]

            with _PythonScriptController(spec) as owner:
                owner.wait_advertising(timeout=5)
                owner.wait_connected(timeout=5)
                import time

                deadline = time.monotonic() + 2.0
                while len(owner.raw_lines) < 3 and time.monotonic() < deadline:
                    time.sleep(0.01)
                seq, _ = owner.arm_fault(
                    FaultRequest("read", "read-only", decision="commit", defer=True),
                    timeout=5,
                )
                owner.wait_fault_held(seq, timeout=5)
                done = owner.resolve_fault(seq, decision="commit", timeout=5)
                self.assertEqual(done["outcome"], 1)
                self.assertEqual(
                    owner.resolve_ack, {"event": "ack", "op": "resolve-fault"}
                )
                self.assertFalse(
                    any(
                        e.get("event") == "ack" and e.get("op") == "resolve-fault"
                        for e in owner._pending_events
                    )
                )
                # Stale reason=8 peer-disconnected must NOT satisfy fresh end_link(reason=19).
                disc = owner.end_link(reason=19, timeout=5)
                self.assertEqual(disc["reason"], 19)
                self.assertIsNone(owner._connected)
                stale_disc = owner.wait_disconnected(timeout=1)
                self.assertEqual(stale_disc["reason"], 8)
                require_clean_close(owner.finish(timeout=5), "stale-test")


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

    def test_close_stops_child_process_when_interrupted_during_wait(self) -> None:
        controller = nrfix_controller.NrfixGattController.__new__(
            nrfix_controller.NrfixGattController
        )
        controller._closed_event = nrfix_controller.threading.Event()
        controller._stdin_lock = nrfix_controller.threading.Lock()
        controller._stdout_thread = None
        controller._stderr_thread = None
        controller._fault_thread = None
        controller._closed = False

        class _FakeProc:
            def __init__(self) -> None:
                self.stdin = None
                self.stdout = None
                self.stderr = None

            def poll(self) -> None:
                return None

            def wait(self, *, timeout: float) -> int:
                raise KeyboardInterrupt("interrupted during close wait")

        proc = _FakeProc()
        controller.process = proc  # type: ignore[assignment]
        stopped: list[object] = []
        with (
            patch.object(
                nrfix_controller,
                "stop",
                side_effect=lambda p, *, grace: stopped.append((p, grace)),
            ),
            self.assertRaises(KeyboardInterrupt),
        ):
            controller.close()
        self.assertEqual(stopped, [(proc, 3)])
        self.assertTrue(controller._closed)

    def test_close_stops_child_process_when_interrupted_during_stdin_write(
        self,
    ) -> None:
        controller = nrfix_controller.NrfixGattController.__new__(
            nrfix_controller.NrfixGattController
        )
        controller._closed_event = nrfix_controller.threading.Event()
        controller._stdin_lock = nrfix_controller.threading.Lock()
        controller._stdout_thread = None
        controller._stderr_thread = None
        controller._fault_thread = None
        controller._closed = False

        class _InterruptingStdin:
            def write(self, _data: str) -> int:
                raise KeyboardInterrupt("interrupted during finish write")

            def flush(self) -> None:
                pass

            def close(self) -> None:
                pass

        class _FakeProc:
            def __init__(self) -> None:
                self.stdin = _InterruptingStdin()
                self.stdout = None
                self.stderr = None

            def poll(self) -> None:
                return None

            def wait(self, *, timeout: float) -> int:
                return 0

        proc = _FakeProc()
        controller.process = proc  # type: ignore[assignment]
        stopped: list[object] = []
        with (
            patch.object(
                nrfix_controller,
                "stop",
                side_effect=lambda p, *, grace: stopped.append((p, grace)),
            ),
            self.assertRaises(KeyboardInterrupt),
        ):
            controller.close()
        self.assertEqual(stopped, [(proc, 3)])
        self.assertTrue(controller._closed)

    def test_resolve_fault_does_not_double_drain_and_finish_respects_short_deadline(
        self,
    ) -> None:
        root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        cli_path = root / "nrfix"
        manifest_path = root / "manifest.json"
        cli_path.write_bytes(b"cli")
        manifest_path.write_text("{}\n", encoding="utf-8")
        controller = nrfix_controller.NrfixGattController(
            nrfix_controller.GattOwnerSpec(
                cli=cli_path,
                cli_sha256=hashlib.sha256(cli_path.read_bytes()).hexdigest(),
                manifest=manifest_path,
                manifest_sha256=hashlib.sha256(manifest_path.read_bytes()).hexdigest(),
                port="/dev/null",
                probe_serial="0",
                seconds=10,
            )
        )

        # resolve_fault must pass drain=False to _send_and_wait_ack_and_event so no event
        # arriving between the pre-drain check and _send is dropped into _pending_events.
        calls: list[dict] = []

        def fake_send_and_wait(cmd, **kwargs):
            calls.append({"cmd": cmd, **kwargs})
            return {"event": "fault-completed", "seq": 1, "outcome": 1}

        with patch.object(
            controller, "_send_and_wait_ack_and_event", side_effect=fake_send_and_wait
        ):
            result = controller.resolve_fault(1, decision="commit", timeout=2.0)
        self.assertEqual(result["outcome"], 1)
        self.assertEqual(len(calls), 1)
        self.assertIs(calls[0]["drain"], False)

        # finish() must bound proc.wait() by remaining deadline without clamping up to 1.0s.
        wait_timeouts: list[float] = []

        class _FinishedProc:
            stdin = None
            stdout = None
            stderr = None

            def poll(self):
                return None

            def wait(self, *, timeout: float) -> int:
                wait_timeouts.append(timeout)
                return 0

        controller.process = _FinishedProc()  # type: ignore[assignment]
        controller._events.put(("line", '{"event":"finished"}\n'))
        controller._events.put(
            (
                "line",
                '{"mode":0,"active_connections":0,"active_fault_rules":0,"resyncs":0}\n',
            )
        )
        with (
            patch.object(controller, "_send"),
            patch.object(controller, "close"),
        ):
            controller.finish(timeout=0.05)
        self.assertEqual(len(wait_timeouts), 1)
        self.assertLessEqual(wait_timeouts[0], 0.05)


if __name__ == "__main__":
    unittest.main()
