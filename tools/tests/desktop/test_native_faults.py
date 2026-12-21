"""Deterministic checks for the first native desktop fixture slice."""

from __future__ import annotations

import unittest
from types import SimpleNamespace
from unittest.mock import Mock

from tools.desktop import native_faults
from tools.desktop.native_fixture import FaultRequest


class NativeFaultsTests(unittest.TestCase):
    def test_write_request_uses_the_frozen_read_write_value(self) -> None:
        characteristic = SimpleNamespace(initial_value=b"before")
        session = SimpleNamespace(
            profile_plan=SimpleNamespace(
                characteristic_for_role=Mock(return_value=characteristic)
            )
        )
        request, code = native_faults._fault_request(
            "desktop-write-reject",
            session,
            {"steps": [{"op": "type", "text": "x"}]},
        )
        self.assertEqual(request, FaultRequest("write", "read-write", b"before", b"x"))
        self.assertEqual(code, 0x0E)

    def test_ccc_cases_keep_the_declared_before_and_requested_values(self) -> None:
        session = SimpleNamespace(profile_plan=SimpleNamespace())
        for mode, before, requested in (
            ("desktop-ccc-enable-reject", b"\0\0", b"\1\0"),
            ("desktop-ccc-disable-reject", b"\1\0", b"\0\0"),
        ):
            request, code = native_faults._fault_request(mode, session, {"steps": []})
            self.assertEqual(request, FaultRequest("ccc", "updates", before, requested))
            self.assertEqual(code, 0x0E)

    def test_custom_att_code_is_carried_by_native_fault_request(self) -> None:
        request = FaultRequest(
            "write", "read-write", b"before", b"request", att_error_code=0x03
        )
        self.assertEqual(request.document()["att_error_code"], 0x03)
        with self.assertRaisesRegex(ValueError, "custom ATT"):
            native_faults._fault_request(
                "desktop-ccc-enable-reject",
                SimpleNamespace(profile_plan=SimpleNamespace()),
                {"steps": []},
                att_error_code=0x03,
            )

    def test_terminal_must_prove_the_declared_rejection(self) -> None:
        request = FaultRequest("write", "read-write", b"before", b"request")
        terminal = {
            "event": "terminal",
            "receipt": {
                "operation": "write",
                "role": "read-write",
                "outcome": "rejected",
                "att_code": 0x0E,
                "after": "6265666f7265",
            },
        }
        self.assertEqual(
            native_faults._verify_terminal(terminal, request, 0x0E), terminal["receipt"]
        )
        with self.assertRaisesRegex(RuntimeError, "does not prove"):
            native_faults._verify_terminal(
                terminal | {"receipt": terminal["receipt"] | {"att_code": 0}},
                request,
                0x0E,
            )

    def test_unported_window_modes_are_refused(self) -> None:
        with self.assertRaisesRegex(ValueError, "does not yet support"):
            native_faults.run_case(
                native_faults.PROJECT_ROOT / ".work" / "unused",
                "passive-disconnect",
                native_faults.PROJECT_ROOT / "unused",
                browser=False,
                cli=native_faults.PROJECT_ROOT / "unused",
                cli_pin="0" * 64,
                manifest=native_faults.PROJECT_ROOT / "unused",
                manifest_pin="0" * 64,
                profile=native_faults.PROJECT_ROOT / "unused",
                snapshot="0" * 64,
                config=native_faults.LOCAL_CONFIG_PATH,
            )


if __name__ == "__main__":
    unittest.main()
