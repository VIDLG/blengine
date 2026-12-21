"""Manual consent, authorized fixture handoff and mobile receipt acceptance."""

from __future__ import annotations

import io
import json
import time
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import Mock, patch

from nrfix.resource_lease import DeviceLease

from tools.rf import manual_bonding as bonding
from tools.rf import run_status

FIRMWARE = Path(__file__).resolve().parents[3] / "tests/peripherals/nrf52840/firmware"
CONTRACT = FIRMWARE / "contracts/multifunction-rf-v2-a.json"
PROFILE = FIRMWARE / "profiles/multifunction-rf-v2-a.json"
IDENTITY = "jlink:123456"


def passed_receipt(plan, overrides=None):
    states = {
        "bonded": {"bond": "bonded"},
        "removed": {"bond": "removed"},
        "inventory-bonded": {"devicesPeer": "yes"},
        "inventory-cleared": {"devicesPeer": "no"},
        "create-unsupported": {"bond": "unsupported", "failure": "not_supported"},
        "remove-unsupported": {"bond": "unsupported", "failure": "not_supported"},
        "closed": {"state": "closed"},
    }
    states.update(overrides or {})
    records = []
    for step in plan["steps"]:
        if step["op"] == "read":
            state = states[step["as"]]
            text = ";".join(
                f"{key}={state.get(key, 'none')}" for key in run_status.KEYS
            )
            records.append({"op": "read", "step": step, "observed": {"text": text}})
    return {"run_id": plan["run_id"], "verdict": "passed", "steps": records}


class ManualBondingTests(unittest.TestCase):
    def setUp(self):
        self.output = self.enterContext(redirect_stdout(io.StringIO()))
        self.owner = Mock(spec=DeviceLease, identity=IDENTITY)
        self.lease = self.enterContext(patch.object(bonding, "port_lease"))
        self.lease.return_value.__enter__.return_value = self.owner
        self.identity = self.enterContext(
            patch.object(
                bonding.fixture_session, "identity_for_port", return_value=IDENTITY
            )
        )
        self.provider = self.enterContext(
            patch("nrfix.fixture.bonding.bondable_fixture", autospec=True)
        )
        self.window = self.provider.return_value
        self.android = self.enterContext(
            patch.object(bonding.android_ipc, "run_harness_plan", side_effect=self.ipc)
        )
        self.ios = self.enterContext(
            patch.object(bonding.ios_ipc, "run_harness_plan", side_effect=self.ipc)
        )
        self.args = [
            "--device",
            "test-phone",
            "--app-id",
            "test.example",
            "--fixture-contract",
            str(CONTRACT),
            "--fixture-profile",
            str(PROFILE),
            "--fixture-port",
            "offline",
            "--fixture-resource-identity",
            IDENTITY,
            "--timeout",
            "12",
            "--authorize-manual-bonding",
        ]

    def ipc(self, *, plan, timeout, deadline, **kwargs):
        self.owner.require.assert_called_once_with("jlink", "123456")
        self.provider.assert_called_once()
        target = self.provider.call_args.args[0]
        self.provider.assert_called_once_with(
            target, lease=self.owner, deadline=deadline
        )
        self.window.__enter__.assert_called_once_with()
        self.window.__exit__.assert_not_called()
        self.lease.return_value.__exit__.assert_not_called()
        self.assertEqual(target.resource_identity, IDENTITY)
        self.assertEqual(target.port, "offline")
        self.assertNotEqual(target.profile_path, PROFILE)
        self.assertEqual(target.profile_path.read_bytes(), PROFILE.read_bytes())
        self.assertEqual(plan["run_id"], target.session_id)
        self.assertIn(target.local_name, json.dumps(plan))
        self.assertIn(target.service_uuid, json.dumps(plan))
        self.assertGreater(timeout, 0)
        self.assertLessEqual(timeout, 12)
        self.assertLessEqual(deadline, time.monotonic() + 12)
        return passed_receipt(plan)

    def bond(self, platform="android"):
        return bonding.run_manual_bonding_cli("tauri", platform, self.args)

    def assert_no_pass(self):
        self.assertNotIn("manual_bonding=passed", self.output.getvalue())

    def test_android_prompts_for_human_consent_and_waits_inside_the_window(self):
        self.assertEqual(self.bond(), 0)
        self.assertIn("ACTION REQUIRED", self.output.getvalue())
        self.assertIn("manual_bonding=passed", self.output.getvalue())
        self.android.assert_called_once()
        self.ios.assert_not_called()
        args = self.android.call_args.kwargs
        self.assertEqual(
            (args["serial"], args["app_id"]), ("test-phone", "test.example")
        )
        plan = args["plan"]
        waits = [s for s in plan["steps"] if s.get("status") == {"bond": "bonded"}]
        self.assertEqual(len(waits), 1)
        self.assertGreaterEqual(
            waits[0]["timeout"] * 1000, bonding.BOND_CONSENT_TIMEOUT_MS
        )
        self.assertGreaterEqual(
            plan["step_timeout_ms"], bonding.BOND_CONSENT_TIMEOUT_MS
        )
        self.window.__exit__.assert_called_once_with(None, None, None)
        self.lease.return_value.__exit__.assert_called_once_with(None, None, None)

    def test_ios_ipc_uses_the_original_deadline_and_checks_unsupported(self):
        with patch.object(time, "monotonic", return_value=10.0) as clock:
            self.window.__enter__.side_effect = lambda: setattr(
                clock, "return_value", 14.0
            )
            self.assertEqual(self.bond("ios"), 0)
        self.ios.assert_called_once()
        self.android.assert_not_called()
        args = self.ios.call_args.kwargs
        self.assertEqual(
            (args["device"], args["bundle_id"]), ("test-phone", "test.example")
        )
        self.assertEqual((args["deadline"], args["timeout"]), (22.0, 8.0))
        self.assertNotIn("ACTION REQUIRED", self.output.getvalue())

    def test_explicit_consent_and_finite_budget_precede_the_lease(self):
        with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            bonding.run_manual_bonding_cli("tauri", "android", self.args[:-1])
        for timeout in ("0", "nan", "inf", "-1"):
            with self.subTest(timeout=timeout), self.assertRaises(ValueError):
                self.args[-2] = timeout
                self.bond()
        self.lease.assert_not_called()
        self.provider.assert_not_called()
        self.android.assert_not_called()

    def test_canonical_authorization_must_match_the_frozen_target(self):
        index = self.args.index(IDENTITY)
        self.args[index] = "jlink:000123456"
        with self.assertRaisesRegex(ValueError, "canonical"):
            self.bond()
        self.lease.assert_not_called()
        self.args[index] = IDENTITY
        self.identity.return_value = "jlink:999"
        with self.assertRaisesRegex(RuntimeError, "identity drift"):
            self.bond()
        self.lease.return_value.__exit__.assert_called_once()
        self.provider.assert_not_called()
        self.android.assert_not_called()
        self.assert_no_pass()

    def test_provider_refusal_prevents_ipc_and_releases_the_lease(self):
        self.window.__enter__.side_effect = RuntimeError("fixture rejected")
        with self.assertRaisesRegex(RuntimeError, "fixture rejected"):
            self.bond()
        self.android.assert_not_called()
        self.lease.return_value.__exit__.assert_called_once()
        self.assert_no_pass()

    def test_late_ipc_result_exits_the_window_as_a_failure(self):
        with patch.object(time, "monotonic", return_value=10.0) as clock:

            def late(**kwargs):
                result = self.ipc(**kwargs)
                clock.return_value = kwargs["deadline"]
                return result

            self.android.side_effect = late
            with self.assertRaisesRegex(TimeoutError, "deadline exceeded"):
                self.bond()
        self.assertIs(self.window.__exit__.call_args.args[0], TimeoutError)
        self.lease.return_value.__exit__.assert_called_once()
        self.assert_no_pass()

    def test_foreign_receipt_cannot_pass(self):
        self.android.side_effect = lambda **kw: {**self.ipc(**kw), "run_id": "other"}
        with self.assertRaisesRegex(RuntimeError, "another run"):
            self.bond()
        self.assertIs(self.window.__exit__.call_args.args[0], RuntimeError)
        self.assert_no_pass()

    def test_failed_verdict_overrides_successful_observations(self):
        self.android.side_effect = lambda **kw: {**self.ipc(**kw), "verdict": "failed"}
        with self.assertRaisesRegex(RuntimeError, "receipt did not pass"):
            self.bond()
        self.assert_no_pass()

    def test_bond_results_require_a_closed_session(self):
        self.android.side_effect = lambda **kw: passed_receipt(
            kw["plan"], {"closed": {"state": "started"}}
        )
        with self.assertRaisesRegex(RuntimeError, "did not close cleanly"):
            self.bond()
        self.assert_no_pass()

    def test_android_rejects_a_peer_still_in_bonded_inventory(self):
        self.android.side_effect = lambda **kw: passed_receipt(
            kw["plan"], {"inventory-cleared": {"devicesPeer": "yes"}}
        )
        with self.assertRaisesRegex(RuntimeError, "still listed peer"):
            self.bond()
        self.assert_no_pass()

    def test_ios_requires_an_explicit_not_supported_refusal(self):
        self.ios.side_effect = lambda **kw: passed_receipt(
            kw["plan"], {"remove-unsupported": {"bond": "unsupported"}}
        )
        with self.assertRaisesRegex(RuntimeError, "not_supported"):
            self.bond("ios")
        self.assert_no_pass()

    def test_consent_interruption_reaches_provider_before_lease_release(self):
        self.android.side_effect = KeyboardInterrupt("cancelled")
        with self.assertRaises(KeyboardInterrupt):
            self.bond()
        self.assertIs(self.window.__exit__.call_args.args[0], KeyboardInterrupt)
        self.assertIs(
            self.lease.return_value.__exit__.call_args.args[0], KeyboardInterrupt
        )
        self.assert_no_pass()

    def test_passed_receipt_requires_successful_fixture_cleanup(self):
        self.window.__exit__.side_effect = OSError("cleanup failed")
        with self.assertRaisesRegex(OSError, "cleanup failed"):
            self.bond()
        self.lease.return_value.__exit__.assert_called_once()
        self.assert_no_pass()

    def test_passed_receipt_requires_successful_lease_release(self):
        self.lease.return_value.__exit__.side_effect = OSError("release failed")
        with self.assertRaisesRegex(OSError, "release failed"):
            self.bond()
        self.window.__exit__.assert_called_once_with(None, None, None)
        self.assert_no_pass()
