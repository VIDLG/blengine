"""Managed scene link-facts and descriptor-IO semantics."""

from __future__ import annotations

import unittest

from tools.rf.evidence import render_gatt_value
from tools.rf.targets import LARGE_MTU_PAYLOAD
from tools.tests.support.scene_semantics_harness import (
    DESCRIPTOR_IO_LEDGER,
    DESCRIPTOR_IO_SCENE,
    LINK_FACTS_SCENE,
    SUBSCRIPTION,
    UNSUPPORTED_CODE,
    Any,
    SceneSemanticsMixin,
    _descriptor_io_ledger,
    _descriptor_io_projection,
    _frame,
    _ledger_from,
    _link_facts_ledger,
    _link_facts_projection,
    _Peer,
    _ScriptedDriver,
)

LINK_FACTS_GATT = {
    "uuid": "fff10000-0000-4000-8000-000000000000",
    "write": LARGE_MTU_PAYLOAD,
}


class SceneSemanticsGattTests(SceneSemanticsMixin, unittest.TestCase):
    def _link_facts(
        self,
        *,
        projections: dict[str, dict] | None = None,
        ledger: str | None = None,
        read_value: str | None = None,
        write_receipt: str | None = None,
    ) -> tuple[_ScriptedDriver, _Peer, dict[str, Any]]:
        """Four link facts plus post-refresh GATT re-discovery & >20B large-MTU write+read."""
        payload = LINK_FACTS_GATT["write"].encode("utf-8")
        post_write = (
            write_receipt
            if write_receipt is not None
            else f"{LINK_FACTS_GATT['uuid']}: wrote {len(payload)} bytes (withResponse)"
        )
        post_read = (
            read_value
            if read_value is not None
            else f"{LINK_FACTS_GATT['uuid']}: {render_gatt_value(payload)}"
        )
        driver = self._scripted(
            LINK_FACTS_SCENE,
            projections or _link_facts_projection(),
            gatt=LINK_FACTS_GATT,
            ledgers={"facts": ledger if ledger is not None else _link_facts_ledger()},
            values={
                "facts": {
                    "post-refresh-write": post_write,
                    "post-refresh-read": post_read,
                }
            },
            # Three disjunctions in this plan; the derivation reads the projection, so the
            # branch index only has to be a value the receipt can honestly carry.
            wait_any_for={"facts": 0},
        )
        fixture = _Peer()
        options = self._options()
        options.update(fixture=fixture)
        return driver, fixture, options

    def test_link_facts_are_answered_and_the_host_touches_nothing(self) -> None:
        driver, fixture, options = self._link_facts()
        driver.drive(LINK_FACTS_SCENE, options)
        self.assertEqual(options["observations"], list(LINK_FACTS_SCENE.trace))
        # Every one of these is answered by the platform on the live link: the peer is never
        # asked to do anything and the host never touches it.
        self.assertEqual(fixture.calls, [])

    def test_a_platform_refusal_is_an_answer_not_a_failure(self) -> None:
        # CoreBluetooth cannot request an MTU, set a priority or invalidate its cache. The
        # same trace must hold, because the claim is "the answer was surfaced", not "it worked".
        driver, _, options = self._link_facts(
            projections=_link_facts_projection(unsupported=True),
            ledger=_link_facts_ledger(unsupported=True),
        )
        driver.drive(LINK_FACTS_SCENE, options)
        self.assertEqual(options["observations"], list(LINK_FACTS_SCENE.trace))

    def test_an_unsupported_answer_must_carry_the_platform_code(self) -> None:
        projections = _link_facts_projection(unsupported=True)
        projections["facts"]["priority"] = _frame(
            state="started", link="connected", priority="unsupported", failure="none"
        )
        driver, _, options = self._link_facts(
            projections=projections, ledger=_link_facts_ledger(unsupported=True)
        )
        with self.assertRaisesRegex(RuntimeError, "only the platform's own refusal"):
            driver.drive(LINK_FACTS_SCENE, options)

    def test_a_failed_link_fact_cannot_pass(self) -> None:
        projections = _link_facts_projection()
        projections["facts"]["refresh"] = _frame(
            state="started", link="connected", refresh="failed", failure="gatt/133"
        )
        driver, _, options = self._link_facts(projections=projections)
        with self.assertRaisesRegex(
            RuntimeError, "must settle or be refused as unsupported"
        ):
            driver.drive(LINK_FACTS_SCENE, options)

    def test_a_pending_link_fact_cannot_pass(self) -> None:
        # A submission is not an answer: a lane left `pending` means the scene never learned
        # what the platform said, which is exactly the hang a timeout would hide.
        projections = _link_facts_projection()
        projections["facts"]["mtuRequest"] = _frame(
            state="started", link="connected", mtuRequest="pending"
        )
        driver, _, options = self._link_facts(projections=projections)
        with self.assertRaisesRegex(
            RuntimeError, "must settle or be refused as unsupported"
        ):
            driver.drive(LINK_FACTS_SCENE, options)

    def test_an_mtu_answer_without_limits_cannot_pass(self) -> None:
        projections = _link_facts_projection()
        projections["facts"]["mtu"] = _frame(
            state="started",
            link="connected",
            mtu="done",
            mtuWrites="none/none",
            mtuQueryTotal="1",
        )
        driver, _, options = self._link_facts(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "numeric limits"):
            driver.drive(LINK_FACTS_SCENE, options)

    def test_an_mtu_limit_below_the_att_floor_cannot_pass(self) -> None:
        projections = _link_facts_projection()
        projections["facts"]["mtu"] = _frame(
            state="started",
            link="connected",
            mtu="done",
            mtuWrites="19/19",
            mtuQueryTotal="1",
        )
        driver, _, options = self._link_facts(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "unusable payload limit"):
            driver.drive(LINK_FACTS_SCENE, options)

    def test_a_recorded_failure_that_is_not_a_missing_capability_cannot_pass(
        self,
    ) -> None:
        driver, _, options = self._link_facts(
            ledger=_link_facts_ledger(
                unsupported=True, detail="observation/bleng.timeout: expired"
            )
        )
        with self.assertRaisesRegex(
            RuntimeError, "other than an unsupported capability"
        ):
            driver.drive(LINK_FACTS_SCENE, options)

    def test_a_request_that_settled_must_show_up_in_the_re_query(self) -> None:
        # An accepted request is a receipt. The scene re-reads the limits so "applied" is an
        # observation: a settling request whose limits shrank cannot be that.
        projections = _link_facts_projection()
        projections["facts"]["mtu"] = _frame(
            state="started",
            link="connected",
            mtu="done",
            mtuWrites="244/241",
            mtuQueryTotal="1",
        )
        projections["facts"]["mtuAfter"] = _frame(
            state="started",
            link="connected",
            mtu="done",
            mtuWrites="244/200",
            mtuQueryTotal="2",
        )
        driver, _, options = self._link_facts(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "platform reports smaller limits"):
            driver.drive(LINK_FACTS_SCENE, options)

    def test_a_refused_request_must_not_change_the_limits(self) -> None:
        # The mirror: a platform that says it cannot do this must keep reporting what it had.
        projections = _link_facts_projection(unsupported=True)
        projections["facts"]["mtuAfter"] = _frame(
            state="started",
            link="connected",
            mtu="done",
            mtuWrites="244/244",
            mtuQueryTotal="2",
        )
        driver, _, options = self._link_facts(
            projections=projections, ledger=_link_facts_ledger(unsupported=True)
        )
        with self.assertRaisesRegex(RuntimeError, "limits changed"):
            driver.drive(LINK_FACTS_SCENE, options)

    def test_post_refresh_read_mismatch_cannot_pass(self) -> None:
        driver, _, options = self._link_facts(
            read_value=f"{LINK_FACTS_GATT['uuid']}: 1 bytes [00]"
        )
        with self.assertRaisesRegex(RuntimeError, "post-refresh large-MTU GATT read"):
            driver.drive(LINK_FACTS_SCENE, options)

    def test_stale_second_mtu_query_cannot_pass(self) -> None:
        projections = _link_facts_projection()
        projections["facts"]["mtuAfter"] = _frame(
            state="started",
            link="connected",
            mtu="done",
            mtuWrites="20/20",
            mtuQueryTotal="1",
        )
        driver, _, options = self._link_facts(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "mtuQueryTotal is '1', not '2'"):
            driver.drive(LINK_FACTS_SCENE, options)

    def test_platform_aware_link_facts_rejects_wrong_platform_capability(self) -> None:
        # Android must execute MTU request and raise limits above default 20/20.
        projections = _link_facts_projection()
        projections["facts"]["mtuAfter"] = _frame(
            state="started",
            link="connected",
            mtu="done",
            mtuWrites="20/20",
            mtuQueryTotal="2",
        )
        driver, _, options = self._link_facts(projections=projections)
        driver.platform_name = "android"
        with self.assertRaisesRegex(RuntimeError, "limits did not increase"):
            driver.drive(LINK_FACTS_SCENE, options)

        # iOS must refuse MTU request as unsupported rather than faking done.
        ios_driver, _, ios_options = self._link_facts(
            projections=_link_facts_projection(unsupported=False)
        )
        ios_driver.platform_name = "ios"
        with self.assertRaisesRegex(RuntimeError, "iOS must refuse MTU request"):
            ios_driver.drive(LINK_FACTS_SCENE, ios_options)

    # -- the CCCD scene -----------------------------------------------------------

    def _descriptor_io(
        self,
        *,
        mode: str = "notification",
        projections: dict[str, dict] | None = None,
        ledger: str | None = None,
    ) -> tuple[_ScriptedDriver, _Peer, dict[str, Any]]:
        """A subscription whose peer CCCD agrees with it, then bent by one fact."""
        driver = self._scripted(
            DESCRIPTOR_IO_SCENE,
            projections or _descriptor_io_projection(mode),
            subscription={**SUBSCRIPTION, "mode": mode},
            gatt={"uuid": SUBSCRIPTION["uuid"]},
            ledgers={"descriptor": ledger or _descriptor_io_ledger()},
        )
        fixture = _Peer()
        options = self._options()
        options.update(fixture=fixture)
        return driver, fixture, options

    def test_the_peers_descriptor_tracks_the_subscription_in_both_directions(
        self,
    ) -> None:
        driver, fixture, options = self._descriptor_io()
        driver.drive(DESCRIPTOR_IO_SCENE, options)
        self.assertEqual(options["observations"], list(DESCRIPTOR_IO_SCENE.trace))
        # Nothing here is the host's: every reading is the peer's own answer to a command
        # the App submitted, so the peer is never asked to act.
        self.assertEqual(fixture.calls, [])

    def test_a_read_retried_until_it_settled_is_still_one_command(self) -> None:
        # `tapUntil` re-taps whenever the condition is not yet visible, so the App can record
        # the same read twice for one command the host asked for. That is one command observed
        # until it settled, not two commands: the ledger folds adjacent `X, X-wait` repeats.
        doubled_entries: list[tuple[str, str, str]] = []
        refusal = f"submission/{UNSUPPORTED_CODE}: direct CCCD write is not supported"
        refused_once = False
        for name in DESCRIPTOR_IO_LEDGER:
            if name == "descriptor-write-wait" and not refused_once:
                refused_once = True
                doubled_entries.append((name, "failed", refusal))
            else:
                doubled_entries.append((name, "succeeded", ""))
            if name == "descriptor-read-wait":
                doubled_entries.extend(
                    [
                        ("descriptor-read", "succeeded", ""),
                        ("descriptor-read-wait", "succeeded", ""),
                    ]
                )
        driver, _, options = self._descriptor_io(ledger=_ledger_from(doubled_entries))
        driver.drive(DESCRIPTOR_IO_SCENE, options)
        self.assertEqual(options["observations"], list(DESCRIPTOR_IO_SCENE.trace))

    def test_an_unchanged_read_that_never_happened_cannot_pass(self) -> None:
        # The scene's last act is a *fresh* read of the unchanged CCCD. A record that stops at
        # the write proves the write but not that the peer still reports the same bytes, so a
        # plan whose final read silently settled on the cleared read's value must fail here.
        refusal = f"submission/{UNSUPPORTED_CODE}: direct CCCD write is not supported"
        truncated: list[tuple[str, str, str]] = []
        refused_once = False
        for name in DESCRIPTOR_IO_LEDGER:
            if name == "descriptor-write-wait" and not refused_once:
                refused_once = True
                truncated.append((name, "failed", refusal))
            else:
                truncated.append((name, "succeeded", ""))
        del truncated[-3:-1]
        driver, _, options = self._descriptor_io(ledger=_ledger_from(truncated))
        with self.assertRaisesRegex(RuntimeError, "do not describe this scene"):
            driver.drive(DESCRIPTOR_IO_SCENE, options)

    def test_a_record_the_app_truncated_cannot_be_read_as_the_whole_session(
        self,
    ) -> None:
        # The App's ledger is one bounded window. A scene that expects every action must fail
        # when the window dropped some, instead of comparing a suffix and passing on it.
        frame = _descriptor_io_ledger().replace("omitted=0", "omitted=1", 1)
        driver, _, options = self._descriptor_io(ledger=frame)
        with self.assertRaisesRegex(RuntimeError, "bounded action window dropped"):
            driver.drive(DESCRIPTOR_IO_SCENE, options)

    def test_the_enabled_bit_follows_the_declared_mode(self) -> None:
        # An indication subscription enables bit 1, not bit 0; a scene that hardcoded `01 00`
        # would pass on notification and lie on indication.
        driver, _, options = self._descriptor_io(
            mode="indication", projections=_descriptor_io_projection("indication")
        )
        driver.drive(DESCRIPTOR_IO_SCENE, options)
        self.assertEqual(options["observations"], list(DESCRIPTOR_IO_SCENE.trace))

    def test_a_peer_that_did_not_enable_its_cccd_cannot_pass(self) -> None:
        # The App says `subscribed`; the descriptor the peer stores says it never was. That
        # disagreement is exactly what a single-witness scene cannot see.
        projections = _descriptor_io_projection()
        projections["descriptor"]["cccd-enabled"] = _frame(
            state="started", link="connected", descriptor="done", descriptorValue="0000"
        )
        driver, _, options = self._descriptor_io(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "descriptorValue is '0000'"):
            driver.drive(DESCRIPTOR_IO_SCENE, options)

    def test_a_disable_the_peer_did_not_apply_cannot_pass(self) -> None:
        projections = _descriptor_io_projection()
        projections["descriptor"]["cccd-cleared"] = _frame(
            state="started", link="connected", descriptor="done", descriptorValue="0100"
        )
        driver, _, options = self._descriptor_io(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "descriptorValue is '0100'"):
            driver.drive(DESCRIPTOR_IO_SCENE, options)

    def test_a_platform_that_refuses_the_write_as_itself_still_passes(self) -> None:
        # CoreBluetooth refuses a direct CCCD write: the answer is the platform's own typed
        # refusal, and the bytes must still be the ones the disable left behind.
        projections = _descriptor_io_projection()
        projections["descriptor"]["cccd-written"] = _frame(
            state="started",
            link="connected",
            descriptor="done",
            descriptorValue="0000",
            descriptorWrite="unsupported",
            failure="submission/" + UNSUPPORTED_CODE,
        )
        ledger = _ledger_from(
            [
                ("start", "succeeded", ""),
                ("begin-scan", "succeeded", ""),
                ("scan-start-wait", "succeeded", ""),
                ("scan-pull", "succeeded", ""),
                ("scan-stop", "succeeded", ""),
                ("connect", "succeeded", ""),
                ("connect-wait", "succeeded", ""),
                ("gatt-discover", "succeeded", ""),
                ("gatt-discover-wait", "succeeded", ""),
                ("descriptor-read", "succeeded", ""),
                ("descriptor-read-wait", "succeeded", ""),
                ("notify-enable", "succeeded", ""),
                ("notify-enable-wait", "succeeded", ""),
                ("descriptor-read", "succeeded", ""),
                ("descriptor-read-wait", "succeeded", ""),
                ("notify-disable", "succeeded", ""),
                ("notify-disable-wait", "succeeded", ""),
                ("descriptor-read", "succeeded", ""),
                ("descriptor-read-wait", "succeeded", ""),
                (
                    "descriptor-write",
                    "failed",
                    UNSUPPORTED_CODE + ": use setNotifyValue",
                ),
                ("descriptor-read", "succeeded", ""),
                ("descriptor-read-wait", "succeeded", ""),
                ("descriptor-read", "succeeded", ""),
                ("descriptor-read-wait", "succeeded", ""),
                ("descriptor-write", "succeeded", ""),
                ("descriptor-write-wait", "succeeded", ""),
                ("descriptor-read", "succeeded", ""),
                ("descriptor-read-wait", "succeeded", ""),
                ("close", "succeeded", ""),
            ]
        )
        driver, _, options = self._descriptor_io(projections=projections, ledger=ledger)
        driver.drive(DESCRIPTOR_IO_SCENE, options)
        self.assertEqual(options["observations"], list(DESCRIPTOR_IO_SCENE.trace))

    def test_a_refusal_reported_for_the_queued_operation_also_passes(self) -> None:
        # The other boundary the same refusal can arrive at: the engine accepts the submission
        # and the backend's `not_supported` is the operation's terminal, so both rows exist.
        projections = _descriptor_io_projection()
        projections["descriptor"]["cccd-written"] = _frame(
            state="started",
            link="connected",
            descriptor="done",
            descriptorValue="0000",
            descriptorWrite="unsupported",
            failure="operation/" + UNSUPPORTED_CODE,
        )
        ledger = _ledger_from(
            [
                ("start", "succeeded", ""),
                ("begin-scan", "succeeded", ""),
                ("scan-start-wait", "succeeded", ""),
                ("scan-pull", "succeeded", ""),
                ("scan-stop", "succeeded", ""),
                ("connect", "succeeded", ""),
                ("connect-wait", "succeeded", ""),
                ("gatt-discover", "succeeded", ""),
                ("gatt-discover-wait", "succeeded", ""),
                ("descriptor-read", "succeeded", ""),
                ("descriptor-read-wait", "succeeded", ""),
                ("notify-enable", "succeeded", ""),
                ("notify-enable-wait", "succeeded", ""),
                ("descriptor-read", "succeeded", ""),
                ("descriptor-read-wait", "succeeded", ""),
                ("notify-disable", "succeeded", ""),
                ("notify-disable-wait", "succeeded", ""),
                ("descriptor-read", "succeeded", ""),
                ("descriptor-read-wait", "succeeded", ""),
                ("descriptor-write", "succeeded", ""),
                (
                    "descriptor-write-wait",
                    "failed",
                    UNSUPPORTED_CODE + ": use setNotifyValue",
                ),
                ("descriptor-read", "succeeded", ""),
                ("descriptor-read-wait", "succeeded", ""),
                ("descriptor-read", "succeeded", ""),
                ("descriptor-read-wait", "succeeded", ""),
                ("descriptor-write", "succeeded", ""),
                ("descriptor-write-wait", "succeeded", ""),
                ("descriptor-read", "succeeded", ""),
                ("descriptor-read-wait", "succeeded", ""),
                ("close", "succeeded", ""),
            ]
        )
        driver, _, options = self._descriptor_io(projections=projections, ledger=ledger)
        driver.drive(DESCRIPTOR_IO_SCENE, options)
        self.assertEqual(options["observations"], list(DESCRIPTOR_IO_SCENE.trace))

    def test_an_unsupported_write_must_name_the_platforms_code(self) -> None:
        projections = _descriptor_io_projection()
        projections["descriptor"]["cccd-written"] = _frame(
            state="started",
            link="connected",
            descriptor="done",
            descriptorValue="0000",
            descriptorWrite="unsupported",
            failure="operation/bleng.operation.gatt",
        )
        driver, _, options = self._descriptor_io(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "platform's own refusal"):
            driver.drive(DESCRIPTOR_IO_SCENE, options)

    def test_a_write_that_never_settled_cannot_pass(self) -> None:
        projections = _descriptor_io_projection()
        projections["descriptor"]["cccd-written"] = _frame(
            state="started",
            link="connected",
            descriptor="done",
            descriptorValue="0100",
            descriptorWrite="failed",
        )
        driver, _, options = self._descriptor_io(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "direct CCCD write must be refused"):
            driver.drive(DESCRIPTOR_IO_SCENE, options)

    def test_a_descriptor_read_that_never_settled_cannot_pass(self) -> None:
        projections = _descriptor_io_projection()
        projections["descriptor"]["cccd-initial"] = _frame(
            state="started", link="connected", descriptor="failed"
        )
        driver, _, options = self._descriptor_io(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "no descriptor value"):
            driver.drive(DESCRIPTOR_IO_SCENE, options)

    # -- the system inventory scene -------------------------------------------------


if __name__ == "__main__":
    unittest.main()
