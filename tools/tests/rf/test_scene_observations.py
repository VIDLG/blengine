"""Cross-phase witnesses for link ends, deferred GATT operations and CCC refusals."""

from __future__ import annotations

import json
import unittest

from tools.rf.evidence import render_gatt_value
from tools.tests.rf.fault_fixtures import CONNECTION, controller_for, fault_trace
from tools.tests.support.scene_semantics_harness import (
    CANCEL_CONNECT_SCENE,
    CANCELLATION_SCENE,
    CCC_DISABLE_REJECT_SCENE,
    CCC_ENABLE_REJECT_SCENE,
    CONNECT_FAILURE_SCENE,
    DISCONNECT_SCENE,
    IO,
    REJECT_ATT_RESULT,
    SUBSCRIPTION,
    WRITE_REJECT_SCENE,
    SceneSemanticsMixin,
    _cancel_connect_ledger,
    _cancel_connect_projection,
    _cancellation_ledger,
    _cancellation_projection,
    _ccc_disable_ledger,
    _ccc_disable_projection,
    _ccc_enable_ledger,
    _ccc_enable_projection,
    _connect_failure_ledger,
    _connect_failure_projection,
    _disconnect_ledger,
    _disconnect_projection,
    _dispatch_ledger,
    _parked_ledger,
    _write_reject_ledger,
    _write_reject_projection,
)


class SceneObservationTests(SceneSemanticsMixin, unittest.TestCase):
    def test_connect_failure_uses_the_platform_identity_through_silence(self) -> None:
        frames = _connect_failure_projection()
        for name in ("refused", "silent"):
            frames["attempt"][name]["failure"] = "android/133"
        driver = self._scripted(
            CONNECT_FAILURE_SCENE,
            frames,
            ledgers={
                "attempt": _connect_failure_ledger(
                    detail="link/failed: lost [Android/133 GATT]"
                )
            },
        )
        self.assertEqual(
            driver._observations(driver.results), list(CONNECT_FAILURE_SCENE.trace)
        )
        frames["attempt"]["silent"]["failure"] = "link/failed"
        with self.assertRaisesRegex(RuntimeError, "during the quiet window"):
            driver._observations(driver.results)

    def test_cancel_connect_accepts_both_orders_but_no_late_link(self) -> None:
        for swapped in (False, True):
            with self.subTest(swapped=swapped):
                frames = _cancel_connect_projection()
                driver = self._scripted(
                    CANCEL_CONNECT_SCENE,
                    frames,
                    ledgers={"settle": _cancel_connect_ledger(swapped=swapped)},
                )
                self.assertEqual(
                    driver._observations(driver.results),
                    list(CANCEL_CONNECT_SCENE.trace),
                )
                frames["settle"]["silent"]["link"] = "connected"
                with self.assertRaisesRegex(RuntimeError, "silent.link"):
                    driver._observations(driver.results)

    def test_requested_disconnect_cannot_count_a_late_notification(self) -> None:
        frames = _disconnect_projection()
        driver = self._scripted(
            DISCONNECT_SCENE,
            frames,
            gatt={"uuid": SUBSCRIPTION["uuid"]},
            ledgers={"sever": _disconnect_ledger()},
            values={
                "open": {"disconnect-initial": f"{SUBSCRIPTION['uuid']}: 1 bytes [00]"}
            },
        )
        self.assertEqual(
            driver._observations(driver.results), list(DISCONNECT_SCENE.trace)
        )
        frames["sever"]["silent"]["notifyTotal"] = "2"
        with self.assertRaisesRegex(
            RuntimeError, "counted a value during the quiet window"
        ):
            driver._observations(driver.results)

    def _cancellation(self):
        value = f"{IO['uuid']}: 1 bytes [00]"
        return self._scripted(
            CANCELLATION_SCENE,
            _cancellation_projection(),
            gatt={"uuid": IO["uuid"]},
            ledgers={"settle": _cancellation_ledger()},
            values={
                "queue": {"cancel": "operation/bleng.cancelled"},
                "settle": {"completed-value": value, "recovered-value": value},
            },
        )

    def test_cancelled_wait_is_distinct_from_the_read_that_recovers(self) -> None:
        driver = self._cancellation()
        self.assertEqual(
            driver._observations(driver.results), list(CANCELLATION_SCENE.trace)
        )
        driver.results["settle"]["receipt"]["observations"]["ledger"] = (
            _cancellation_ledger(detail="observation/bleng.timeout")
        )
        with self.assertRaisesRegex(RuntimeError, "read waits must be"):
            driver._observations(driver.results)

    def test_refusal_must_settle_the_parked_write_not_the_retry(self) -> None:
        initial = f"{IO['uuid']}: 1 bytes [00]"
        payload = IO["write"].encode("ascii")
        driver = self._scripted(
            WRITE_REJECT_SCENE,
            _write_reject_projection(),
            gatt={"uuid": IO["uuid"], "write": IO["write"]},
            ledgers={"dispatch": _dispatch_ledger(), "settle": _write_reject_ledger()},
            values={
                "open": {"initial-value": initial},
                "settle": {
                    "rejection": f"gatt/gatt: refused [apple/{REJECT_ATT_RESULT} ATT]",
                    "unchanged": initial,
                    "recovered": f"{IO['uuid']}: wrote {len(payload)} bytes (withResponse)",
                    "stored": f"{IO['uuid']}: {render_gatt_value(payload)}",
                },
            },
        )
        self.assertEqual(
            driver._observations(driver.results), list(WRITE_REJECT_SCENE.trace)
        )
        driver.results["settle"]["receipt"]["observations"]["ledger"] = (
            _write_reject_ledger(refused_attempt=2)
        )
        with self.assertRaisesRegex(RuntimeError, "parked write wait"):
            driver._observations(driver.results)

    def test_wrong_fault_target_keeps_the_trace_unpublished(self) -> None:
        scene = CANCELLATION_SCENE
        driver = self._cancellation()
        driver.results["open"]["projection"]["topology"]["gattTarget"] = (
            "another-target"
        )
        _, trace = fault_trace(scene)
        options = {**self._options(), "fixture": controller_for(trace)}
        with self.assertRaisesRegex(RuntimeError, "topology.gattTarget"):
            driver.drive(scene, options)
        self.assertEqual(options["observations"], [])

    def test_fault_driver_never_arms_a_persistent_owner(self) -> None:
        driver = self._cancellation()
        _, trace = fault_trace(CANCELLATION_SCENE)
        fixture = controller_for(trace)
        fixture.spec.persistent = True
        options = {**self._options(), "fixture": fixture}
        with self.assertRaisesRegex(RuntimeError, "non-persistent"):
            driver.drive(CANCELLATION_SCENE, options)
        fixture.arm_fault.assert_not_called()
        fixture.resolve_fault.assert_not_called()
        self.assertEqual(options["observations"], [])

    def test_invalid_hold_is_retained_without_resolving_or_publishing_success(
        self,
    ) -> None:
        driver = self._cancellation()
        _, trace = fault_trace(CANCELLATION_SCENE)
        trace["held"]["operation"] = "write"
        fixture = controller_for(trace)
        options = {**self._options(), "fixture": fixture}
        with self.assertRaisesRegex(RuntimeError, "fault-held operation mismatch"):
            driver.drive(CANCELLATION_SCENE, options)
        self.assertEqual(options["observations"], [])
        self.assertEqual(fixture.arm_fault.call_args.kwargs["conn_id"], CONNECTION)
        fixture.resolve_fault.assert_not_called()
        record = json.loads((self.last_output / "record.json").read_text())
        self.assertEqual(record["status"], "failed")
        self.assertIn("fault-held operation mismatch", record["primary_error"])
        self.assertEqual(record["completed_handoffs"], ["hold-arm"])
        self.assertEqual(record["peer_hold"]["held"], trace["held"])
        self.assertIsNone(record["peer_hold"]["terminal"])
        self.assertNotIn("peer_hex", record["peer_hold"]["connected"])

    def test_resolution_failure_keeps_partial_wire_witnesses(self) -> None:
        for missing in ("decision", "terminal"):
            with self.subTest(missing=missing):
                driver = self._cancellation()
                _, trace = fault_trace(CANCELLATION_SCENE)
                fixture = controller_for(trace)
                if missing == "terminal":
                    fixture.resolve_fault.side_effect = RuntimeError("terminal timeout")
                else:
                    del trace["terminal"]["decision"]
                options = {**self._options(), "fixture": fixture}
                with self.assertRaisesRegex(
                    RuntimeError, "terminal (timeout|decision mismatch)"
                ):
                    driver.drive(CANCELLATION_SCENE, options)
                self.assertEqual(options["observations"], [])
                record = json.loads((self.last_output / "record.json").read_text())
                self.assertEqual(record["status"], "failed")
                self.assertEqual(
                    record["peer_hold"]["resolve_ack"], trace["resolve_ack"]
                )
                self.assertEqual(
                    record["peer_hold"]["terminal"],
                    None if missing == "terminal" else trace["terminal"],
                )
                self.assertNotIn("hold-release", record["completed_handoffs"])

    def test_ccc_enable_needs_a_pending_wait_before_rejection(self) -> None:
        driver = self._scripted(
            CCC_ENABLE_REJECT_SCENE,
            _ccc_enable_projection(),
            ledgers={
                "enable": _parked_ledger("notify-enable", "pending"),
                "collect": _ccc_enable_ledger(),
            },
        )
        self.assertEqual(
            driver._observations(driver.results), list(CCC_ENABLE_REJECT_SCENE.trace)
        )
        driver.results["enable"]["receipt"]["observations"]["ledger"] = _parked_ledger(
            "notify-enable", "succeeded"
        )
        with self.assertRaisesRegex(RuntimeError, "wait is outstanding"):
            driver._observations(driver.results)

    def test_ccc_disable_probe_branch_must_agree_with_the_pull_ledger(self) -> None:
        for delivered in (False, True):
            with self.subTest(delivered=delivered):
                driver = self._scripted(
                    CCC_DISABLE_REJECT_SCENE,
                    _ccc_disable_projection(delivered=delivered),
                    ledgers={
                        "hold": _parked_ledger("notify-disable", "pending"),
                        "probe": _ccc_disable_ledger(delivered=delivered),
                    },
                    wait_any_for={"probe": 0 if delivered else 1},
                )
                self.assertEqual(
                    driver._observations(driver.results),
                    list(CCC_DISABLE_REJECT_SCENE.trace),
                )
                _, trace = fault_trace(CCC_DISABLE_REJECT_SCENE)
                fixture = controller_for(trace)
                options = {**self._options(), "fixture": fixture}
                driver.drive(CCC_DISABLE_REJECT_SCENE, options)
                self.assertEqual(
                    options["observations"], list(CCC_DISABLE_REJECT_SCENE.trace)
                )
                fixture.wait_connected.assert_called_once()
                self.assertEqual(fixture.publish.call_count, 2)
                for action in driver._host_actions:
                    self.assertEqual(action["conn_id"], CONNECTION)
                for call in (
                    *fixture.publish.call_args_list,
                    fixture.arm_fault.call_args,
                    fixture.resolve_fault.call_args,
                ):
                    self.assertEqual(call.kwargs["conn_id"], CONNECTION)
                driver.results["probe"]["receipt"]["observations"]["ledger"] = (
                    _ccc_disable_ledger(delivered=not delivered)
                )
                with self.assertRaisesRegex(
                    RuntimeError, "failures this scene did not cause"
                ):
                    driver._observations(driver.results)
