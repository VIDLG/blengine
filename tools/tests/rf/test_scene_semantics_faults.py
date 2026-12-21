"""Managed scene cancellation, write/CCC rejection, disconnect, and connect-failure semantics."""

from __future__ import annotations

import unittest
from dataclasses import replace

from nrfix.btp.fault import (
    Operation,
    Winner,
    status_from_document,
    ticket_from_document,
)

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
    Any,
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
    _FaultPeer,
    _frame,
    _ledger,
    _parked_ledger,
    _Peer,
    _ScriptedDriver,
    _write_reject_ledger,
    _write_reject_projection,
    json,
    render_gatt_value,
)


class SceneSemanticsFaultTests(SceneSemanticsMixin, unittest.TestCase):
    def _cancellation(
        self,
        *,
        projections: dict[str, dict] | None = None,
        ledger: str | None = None,
    ) -> tuple[_ScriptedDriver, _Peer, dict[str, Any]]:
        """A cancelled queued read answered correctly, then bent by one fact."""
        driver = self._scripted(
            CANCELLATION_SCENE,
            projections or _cancellation_projection(),
            gatt={"uuid": IO["uuid"]},
            ledgers={
                "open": _ledger("start"),
                "hold": _ledger("start"),
                "queue": _ledger("start"),
                "settle": ledger if ledger is not None else _cancellation_ledger(),
            },
            values={
                "queue": {
                    "cancel": "operation/bleng.cancelled: Bleng operation was cancelled"
                },
                "settle": {
                    "completed-value": f"{IO['uuid']}: 1 bytes [00]",
                    "recovered-value": f"{IO['uuid']}: 1 bytes [00]",
                },
            },
        )
        fixture = _FaultPeer(self.last_output.parent, CANCELLATION_SCENE)
        options = self._options()
        options.update(fixture=fixture)
        return driver, fixture, options

    def test_a_cancellation_scene_holds_one_read_and_recovers(self) -> None:
        driver, fixture, options = self._cancellation()
        driver.drive(CANCELLATION_SCENE, options)
        self.assertEqual(options["observations"], list(CANCELLATION_SCENE.trace))
        # The host armed before the second run, confirmed the firmware held the request
        # before the third and released it before the fourth: those three commands are the
        # only reason the phases exist, so their order is part of the scene.
        self.assertEqual(
            [call.split(":")[0] for call in fixture.calls],
            ["arm", "held", "release"],
        )
        record = json.loads(
            (self.last_output / "record.json").read_text(encoding="utf-8")
        )
        self.assertEqual(
            [phase["host"] for phase in record["phases"]],
            [None, "hold-arm", "hold-verify", "hold-release"],
        )

    def test_a_matching_read_and_recovery_must_agree_with_the_held_value(self):
        driver, _, options = self._cancellation()
        reads = driver.results["settle"]["receipt"]["observations"]
        for key in ("completed-value", "recovered-value"):
            reads[key] = f"{IO['uuid']}: 1 bytes [11]"
        with self.assertRaisesRegex(RuntimeError, "held peer value"):
            driver.drive(CANCELLATION_SCENE, options)
        self.assertEqual(options["observations"], [])

    def test_a_read_that_was_not_queued_cannot_pass(self) -> None:
        # One outstanding read is the held one; the queued read only exists because the App
        # accepted a second submission while the peer was still holding the first.
        projections = _cancellation_projection()
        projections["queue"]["queued"] = _frame(
            state="started", gattRead="waiting", gattReads="1"
        )
        driver, _, options = self._cancellation(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "gattReads is '1'"):
            driver.drive(CANCELLATION_SCENE, options)

    def test_a_cancel_that_retired_the_held_read_cannot_pass(self) -> None:
        # A queue depth of zero would mean the cancel also retired the peer-held read, which
        # is a different scene: the read the App cancelled is the queued one.
        projections = _cancellation_projection()
        projections["queue"]["cancelled"] = _frame(
            state="started", gattRead="cancelled", gattReads="0"
        )
        driver, _, options = self._cancellation(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "gattReads is '0'"):
            driver.drive(CANCELLATION_SCENE, options)

    def test_a_recovery_read_must_be_its_own_settled_read(self) -> None:
        # The App keeps showing the previous read's rendering, so only the settled count
        # says the recovery read happened at all.
        projections = _cancellation_projection()
        projections["settle"]["recovered"] = _frame(
            state="started", gattRead="done", gattReads="0", gattReadTotal="2"
        )
        driver, _, options = self._cancellation(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "gattReadTotal is '2'"):
            driver.drive(CANCELLATION_SCENE, options)

    def test_the_ledger_must_show_exactly_one_cancelled_wait(self) -> None:
        # Every wait succeeded: nothing was actually cancelled, so the derived
        # `cancel:queued-accepted` would be a claim about a request, not about a result.
        driver, _, options = self._cancellation(
            ledger=_cancellation_ledger(cancel=False)
        )
        with self.assertRaisesRegex(RuntimeError, "not this scene"):
            driver.drive(CANCELLATION_SCENE, options)

    def test_a_cancelled_wait_must_name_the_cancellation(self) -> None:
        # A failed wait for any other reason is not a cancellation: the App has to name the
        # terminal it observed, and the contract's word for this one is `bleng.cancelled`.
        driver, _, options = self._cancellation(
            ledger=_cancellation_ledger(detail="peer reset the link")
        )
        with self.assertRaisesRegex(RuntimeError, "bleng.cancelled"):
            driver.drive(CANCELLATION_SCENE, options)

    # -- the refused-write scene --------------------------------------------------

    def _write_reject(
        self,
        *,
        projections: dict[str, dict] | None = None,
        ledger: str | None = None,
        values: dict | None = None,
        dispatched: str | None = None,
    ) -> tuple[_ScriptedDriver, _Peer, dict[str, Any]]:
        """A refused write that recovered correctly, then bent by one fact."""
        characteristic = IO["uuid"]
        receipt_values = {
            "initial-value": f"{characteristic}: 1 bytes [00]",
            "unchanged": f"{characteristic}: 1 bytes [00]",
            "rejection": (
                f"gatt/gatt: the peer refused the write [apple/{REJECT_ATT_RESULT} "
                "CBATTErrorDomain: The value's length is invalid.]"
            ),
            "recovered": f"{characteristic}: wrote 1 bytes (withResponse)",
            "stored": f"{characteristic}: 1 bytes [37]",
        }
        receipt_values.update(values or {})
        driver = self._scripted(
            WRITE_REJECT_SCENE,
            projections or _write_reject_projection(),
            gatt={"uuid": IO["uuid"], "write": IO["write"]},
            ledgers={
                "open": _ledger("start"),
                "dispatch": (
                    dispatched if dispatched is not None else _dispatch_ledger()
                ),
                "settle": ledger if ledger is not None else _write_reject_ledger(),
            },
            values={"open": receipt_values, "settle": receipt_values},
        )
        fixture = _FaultPeer(self.last_output.parent, WRITE_REJECT_SCENE)
        options = self._options()
        options.update(fixture=fixture)
        return driver, fixture, options

    def test_a_refused_write_changes_nothing_and_then_succeeds(self) -> None:
        driver, fixture, options = self._write_reject()
        driver.drive(WRITE_REJECT_SCENE, options)
        self.assertEqual(options["observations"], list(WRITE_REJECT_SCENE.trace))
        # The peer is armed for exactly the bytes this scene asks for, confirmed while the
        # App's wait is outstanding, and then refuses: three commands, in that order.
        self.assertEqual(
            fixture.calls,
            [
                "arm:RESPONSE_WRITE:{role}:{payload}".format(
                    role=WRITE_REJECT_SCENE.characteristic_role,
                    payload=IO["write"].encode("ascii").hex(),
                ),
                "held:armed",
                "release:REJECT",
            ],
        )
        record = json.loads(
            (self.last_output / "record.json").read_text(encoding="utf-8")
        )
        self.assertEqual(
            [phase["host"] for phase in record["phases"]],
            [None, "hold-arm", "hold-reject"],
        )

    def test_failed_app_observation_retains_the_actual_retired_peer_status(
        self,
    ) -> None:
        driver, fixture, options = self._write_reject(values={"rejection": "timeout"})
        with self.assertRaisesRegex(RuntimeError, "ATT status"):
            driver.drive(WRITE_REJECT_SCENE, options)
        record = json.loads((self.last_output / "record.json").read_bytes())
        self.assertEqual(record["status"], "failed")
        proof = record["peer_hold"]
        self.assertEqual(
            ticket_from_document(proof["arm"]["ticket"]), fixture.board.wire.ticket
        )
        self.assertEqual(status_from_document(proof["firmware"]), driver._hold.receipt)
        self.assertEqual(proof["decision"], "REJECT")

    def test_lost_resolution_reply_retains_arm_without_claiming_a_terminal(
        self,
    ) -> None:
        driver, fixture, options = self._cancellation()
        resolve = fixture.release_hold

        def lose_reply(*args, **kwargs):
            resolve(*args, **kwargs)
            raise TimeoutError("lost RESOLVE reply")

        fixture.release_hold = lose_reply
        with self.assertRaisesRegex(TimeoutError, "lost RESOLVE reply"):
            driver.drive(CANCELLATION_SCENE, options)
        record = json.loads((self.last_output / "record.json").read_bytes())
        self.assertEqual(record["status"], "failed")
        self.assertEqual(record["completed_handoffs"], ["hold-arm", "hold-verify"])
        proof = record["peer_hold"]
        self.assertEqual(
            ticket_from_document(proof["arm"]["ticket"]), fixture.board.wire.ticket
        )
        self.assertIs(proof["held"], True)
        self.assertEqual(proof["decision"], "COMMIT")
        self.assertIsNone(proof["firmware"])

    def test_a_refusal_that_is_not_the_peer_s_status_cannot_pass(self) -> None:
        # The refusal has to be the ATT status the firmware contract declares; a local
        # timeout or an observation error is a different failure wearing the same scene.
        driver, _, options = self._write_reject(
            values={
                "rejection": (
                    "gatt/gatt: the read timed out [apple/6 CBErrorDomain: timed out.]"
                )
            }
        )
        with self.assertRaisesRegex(RuntimeError, "does not name the peer"):
            driver.drive(WRITE_REJECT_SCENE, options)

    def test_a_value_that_moved_under_a_refusal_cannot_pass(self) -> None:
        driver, _, options = self._write_reject(
            values={"unchanged": f"{IO['uuid']}: 1 bytes [37]"}
        )
        with self.assertRaisesRegex(RuntimeError, "changed its value"):
            driver.drive(WRITE_REJECT_SCENE, options)

    def test_the_read_back_after_the_recovered_write_must_be_the_request(self) -> None:
        driver, _, options = self._write_reject(
            values={"stored": f"{IO['uuid']}: 1 bytes [00]"}
        )
        with self.assertRaisesRegex(RuntimeError, "after a successful write"):
            driver.drive(WRITE_REJECT_SCENE, options)

    def test_a_payload_the_peer_already_holds_cannot_prove_anything(self) -> None:
        # If the peer already stores the declared payload, "the value changed" can only mean
        # the scene wrote something else — so this is a refusal, not a weaker pass.
        held = f"{IO['uuid']}: {render_gatt_value(IO['write'].encode('ascii'))}"
        driver, _, options = self._write_reject(
            values={"initial-value": held, "unchanged": held}
        )
        with self.assertRaisesRegex(RuntimeError, "already the value the peer holds"):
            driver.drive(WRITE_REJECT_SCENE, options)

    def test_the_write_must_have_been_accepted_and_still_waiting_when_parked(
        self,
    ) -> None:
        # Nothing is published while a write waits, so the App's own record is the only
        # proof that a request was accepted and had not settled when its peer was parked.
        driver, _, options = self._write_reject(
            dispatched=_dispatch_ledger(pending=False)
        )
        with self.assertRaisesRegex(RuntimeError, "outstanding"):
            driver.drive(WRITE_REJECT_SCENE, options)

    def test_the_failed_wait_must_be_the_only_failure(self) -> None:
        driver, _, options = self._write_reject(
            ledger=_write_reject_ledger(outcome="succeeded")
        )
        with self.assertRaisesRegex(RuntimeError, "only failure"):
            driver.drive(WRITE_REJECT_SCENE, options)

    def test_the_recovery_write_cannot_be_the_refused_wait(self) -> None:
        driver, _, options = self._write_reject(
            ledger=_write_reject_ledger(refused_attempt=2)
        )
        with self.assertRaisesRegex(RuntimeError, "only failure"):
            driver.drive(WRITE_REJECT_SCENE, options)

    def test_the_parked_wait_must_belong_to_the_final_write_ledger(self) -> None:
        prefix, wait = _dispatch_ledger().rsplit("\n", 1)
        driver, _, options = self._write_reject(
            dispatched=prefix + "\n999|" + wait.split("|", 1)[1]
        )
        with self.assertRaisesRegex(RuntimeError, "parked dispatch"):
            driver.drive(WRITE_REJECT_SCENE, options)

    def test_a_duplicate_write_submission_cannot_be_collapsed(self) -> None:
        ledger = _write_reject_ledger().splitlines()
        index = next(i for i, row in enumerate(ledger) if "|gatt-write|" in row)
        ledger.insert(index, ledger[index])
        for i in range(index + 1, len(ledger)):
            ledger[i] = f"{i}|{ledger[i].split('|', 1)[1]}"
        driver, _, options = self._write_reject(ledger="\n".join(ledger))
        with self.assertRaisesRegex(RuntimeError, "action order"):
            driver.drive(WRITE_REJECT_SCENE, options)

    def test_the_refused_wait_must_name_the_peer_s_status_in_the_record(self) -> None:
        driver, _, options = self._write_reject(
            ledger=_write_reject_ledger(
                detail="operation/bleng.timeout: the wait expired"
            )
        )
        with self.assertRaisesRegex(RuntimeError, "does not name the peer"):
            driver.drive(WRITE_REJECT_SCENE, options)

    # -- the refused-enable scene ------------------------------------------------

    def _ccc_enable(
        self,
        *,
        projections: dict[str, dict] | None = None,
        ledger: str | None = None,
        values: dict | None = None,
        pending: str | None = None,
        mode: str = "notification",
    ) -> tuple[_ScriptedDriver, _Peer, dict[str, Any]]:
        """A refused CCC enable that recovers, then bent by one fact."""
        if pending is None:
            pending = _parked_ledger("notify-enable", "pending")
        receipt_values = {"rejected": f"apple/{REJECT_ATT_RESULT}"}
        receipt_values.update(values or {})
        driver = self._scripted(
            CCC_ENABLE_REJECT_SCENE,
            projections or _ccc_enable_projection(mode),
            ledgers={
                "open": _ledger("start"),
                "enable": pending,
                "settle": ledger if ledger is not None else _ccc_enable_ledger(),
                "collect": ledger if ledger is not None else _ccc_enable_ledger(),
            },
            values={"settle": receipt_values, "collect": receipt_values},
            subscription={**SUBSCRIPTION, "mode": mode},
        )
        fixture = _FaultPeer(self.last_output.parent, CCC_ENABLE_REJECT_SCENE, mode)
        options = self._options()
        options.update(fixture=fixture)
        return driver, fixture, options

    def test_a_refused_enable_is_a_failed_subscription_then_a_real_one(self) -> None:
        driver, fixture, options = self._ccc_enable()
        driver.drive(CCC_ENABLE_REJECT_SCENE, options)
        self.assertEqual(options["observations"], list(CCC_ENABLE_REJECT_SCENE.trace))
        # The peer is armed for this subscription's own CCC enable, refuses it, and only then
        # is asked to emit: the value that proves the retry worked is the host's, not the App's.
        self.assertEqual(
            [call.split(":")[0] for call in fixture.calls],
            ["arm", "held", "release", "publish"],
        )
        self.assertEqual(fixture.roles, [CCC_ENABLE_REJECT_SCENE.characteristic_role])

    def test_a_refusal_on_another_app_target_fails_even_with_a_valid_ticket(self):
        projections = _ccc_enable_projection()
        projections["open"]["topology"]["gattTarget"] = "foreign"
        driver, _, options = self._ccc_enable(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "gattTarget"):
            driver.drive(CCC_ENABLE_REJECT_SCENE, options)
        self.assertEqual(options["observations"], [])

    def test_a_refused_enable_the_app_calls_subscribed_cannot_pass(self) -> None:
        projections = _ccc_enable_projection()
        projections["settle"]["rejected"] = _frame(
            state="started",
            notify="subscribed",
            notifyMode="notification",
        )
        driver, _, options = self._ccc_enable(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "notify is 'subscribed'"):
            driver.drive(CCC_ENABLE_REJECT_SCENE, options)

    def test_a_refused_enable_must_name_the_peer_s_status(self) -> None:
        projections = _ccc_enable_projection()
        projections["settle"]["rejected"] = _frame(
            state="started", notify="failed", failure="operation/bleng.timeout"
        )
        driver, _, options = self._ccc_enable(projections=projections)
        with self.assertRaisesRegex(
            RuntimeError, "did not report the peer's ATT status"
        ):
            driver.drive(CCC_ENABLE_REJECT_SCENE, options)

    def test_an_enable_that_was_never_outstanding_cannot_be_held(self) -> None:
        driver, _, options = self._ccc_enable(
            pending=_parked_ledger("notify-enable", "succeeded")
        )
        with self.assertRaisesRegex(RuntimeError, "outstanding"):
            driver.drive(CCC_ENABLE_REJECT_SCENE, options)

    def test_a_late_status_read_does_not_cost_the_scene_its_claim(self) -> None:
        # The status is transient: a device whose automation channel stalls for two minutes
        # (measured 2026-11-26, one press at 120.6 s) reads it after the state has settled.
        # The ledger is the proof that the submission was accepted while outstanding, so a
        # settled status must not fail a scene whose real fact is intact.
        projections = _ccc_enable_projection()
        projections["enable"]["held"] = _frame(state="started", notify="subscribed")
        driver, _, options = self._ccc_enable(projections=projections)
        driver.drive(CCC_ENABLE_REJECT_SCENE, options)
        self.assertEqual(options["observations"], list(CCC_ENABLE_REJECT_SCENE.trace))

    def test_an_enable_whose_handler_never_ran_cannot_be_held(self) -> None:
        # Tolerating a settled status is not tolerating silence: a scene whose handler never
        # published a notify state has nothing to hold, and the ledger alone would otherwise
        # be the only witness.
        projections = _ccc_enable_projection()
        projections["enable"]["held"] = _frame(state="started")
        driver, _, options = self._ccc_enable(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "published no notify state"):
            driver.drive(CCC_ENABLE_REJECT_SCENE, options)

    # -- the refused-disable scene -----------------------------------------------

    def _ccc_disable(
        self,
        *,
        delivered: bool = False,
        projections: dict[str, dict] | None = None,
        ledger: str | None = None,
        branch: int | None = None,
        hold_ledger: str | None = None,
        mode: str = "notification",
    ) -> tuple[_ScriptedDriver, _Peer, dict[str, Any]]:
        """A refused CCC disable answered correctly, then bent by one fact."""
        if hold_ledger is None:
            hold_ledger = _parked_ledger("notify-disable", "pending")
        final = (
            ledger if ledger is not None else _ccc_disable_ledger(delivered=delivered)
        )
        driver = self._scripted(
            CCC_DISABLE_REJECT_SCENE,
            projections or _ccc_disable_projection(delivered=delivered, mode=mode),
            ledgers={
                "open": _ledger("start"),
                "subscribe": _ledger("start"),
                "value": _ledger("start"),
                "hold": hold_ledger,
                "reject": _ledger("start"),
                "probe": final,
            },
            values={"reject": {"rejected": f"apple/{REJECT_ATT_RESULT}"}},
            wait_any_for={
                "probe": branch if branch is not None else (0 if delivered else 1)
            },
            subscription={**SUBSCRIPTION, "mode": mode},
        )
        fixture = _FaultPeer(self.last_output.parent, CCC_DISABLE_REJECT_SCENE, mode)
        options = self._options()
        options.update(fixture=fixture)
        return driver, fixture, options

    def test_a_refused_disable_that_stops_delivery_is_probed_not_called_an_end(
        self,
    ) -> None:
        driver, _, options = self._ccc_disable(delivered=False)
        driver.drive(CCC_DISABLE_REJECT_SCENE, options)
        self.assertEqual(options["observations"], list(CCC_DISABLE_REJECT_SCENE.trace))

    def test_a_passing_app_cannot_replace_the_exact_retired_receipt(self) -> None:
        cases = (
            (self._cancellation, lambda status: None),
            (
                self._write_reject,
                lambda status: replace(
                    status,
                    ticket=replace(status.ticket, sequence=status.ticket.sequence + 1),
                ),
            ),
            (
                self._ccc_enable,
                lambda status: replace(
                    status,
                    ticket=replace(status.ticket, operation=Operation.RESPONSE_WRITE),
                ),
            ),
            (
                lambda: self._ccc_disable(delivered=True),
                lambda status: replace(status, winner=Winner.COMMIT),
            ),
        )
        for build, corrupt in cases:
            driver, fixture, options = build()
            release = fixture.release_hold

            def corrupted_release(*args, corrupt=corrupt, release=release, **kwargs):
                return corrupt(release(*args, **kwargs))

            fixture.release_hold = corrupted_release
            with self.subTest(scene=driver._scene.name):
                with self.assertRaisesRegex(RuntimeError, "peer hold receipt"):
                    driver.drive(driver._scene, options)
                self.assertEqual(options["observations"], [])
                self.assertEqual(
                    sum(c.startswith("release:") for c in fixture.calls), 1
                )

    def test_a_refused_disable_that_keeps_delivering_is_probed_too(self) -> None:
        driver, fixture, options = self._ccc_disable(delivered=True)
        driver.drive(CCC_DISABLE_REJECT_SCENE, options)
        self.assertEqual(options["observations"], list(CCC_DISABLE_REJECT_SCENE.trace))
        # The host emits while the subscription is established, arms/refuses the disable,
        # and then emits a second value so the probe genuinely tests post-refusal delivery.
        self.assertEqual(
            [call.split(":")[0] for call in fixture.calls],
            ["publish", "arm", "before", "held", "release", "publish"],
        )

    def test_the_probe_branch_must_match_what_the_app_reported(self) -> None:
        # A platform that stopped delivering may only say it does not know; a scene that
        # narrates that answer as "still subscribed" would claim a stream it cannot see.
        driver, _, options = self._ccc_disable(delivered=False, branch=0)
        with self.assertRaisesRegex(RuntimeError, "notify is 'unverified'"):
            driver.drive(CCC_DISABLE_REJECT_SCENE, options)

    def test_a_probe_failure_that_is_not_an_observation_failure_cannot_pass(
        self,
    ) -> None:
        driver, _, options = self._ccc_disable(
            delivered=False,
            ledger=_ccc_disable_ledger(
                delivered=False, probe_failure="gatt/gatt: peer refused"
            ),
        )
        with self.assertRaisesRegex(RuntimeError, "not an observation failure"):
            driver.drive(CCC_DISABLE_REJECT_SCENE, options)

    def test_a_disable_that_was_never_outstanding_cannot_be_held(self) -> None:
        driver, _, options = self._ccc_disable(
            hold_ledger=_parked_ledger("notify-disable", "succeeded")
        )
        with self.assertRaisesRegex(RuntimeError, "outstanding"):
            driver.drive(CCC_DISABLE_REJECT_SCENE, options)

    def test_an_indication_ccc_enable_is_armed_for_the_indication_bits(self) -> None:
        # The firmware contract names the enable value per mode: `0100` for notification and
        # `0200` for indication. A scene that armed the wrong bits would hold nothing, so the
        # bytes the peer is armed for are part of the derivation's evidence.
        driver, fixture, options = self._ccc_enable(mode="indication")
        driver.drive(CCC_ENABLE_REJECT_SCENE, options)
        self.assertEqual(
            fixture.calls[0],
            f"arm:CCC_WRITE:{CCC_ENABLE_REJECT_SCENE.characteristic_role}:0200",
        )

    def test_an_indication_ccc_disable_rechecks_the_indication_enable(self) -> None:
        # A disable parks the zero value and states the enable it must re-check first.
        driver, fixture, options = self._ccc_disable(delivered=True, mode="indication")
        driver.drive(CCC_DISABLE_REJECT_SCENE, options)
        self.assertEqual(
            fixture.calls[1:3], ["arm:CCC_WRITE:updates:0000", "before:0200"]
        )

    def test_ccc_disable_reject_requires_peer_att_14_and_branch_0_delivery_count(
        self,
    ) -> None:
        bad_att_projections = _ccc_disable_projection(delivered=True)
        bad_att_projections["reject"]["rejected"] = _frame(
            state="started",
            link="connected",
            notify="unverified",
            notifyTotal="1",
            failure="apple/13",
        )
        driver, _, options = self._ccc_disable(
            delivered=True, projections=bad_att_projections
        )
        with self.assertRaisesRegex(RuntimeError, "ATT status 14"):
            driver.drive(CCC_DISABLE_REJECT_SCENE, options)

        bad_count_projections = _ccc_disable_projection(delivered=True)
        bad_count_projections["probe"]["probed"] = _frame(
            state="started",
            link="connected",
            notify="subscribed",
            notifyMode="notification",
            notifyTotal="1",
        )
        driver2, _, options2 = self._ccc_disable(
            delivered=True, projections=bad_count_projections
        )
        with self.assertRaisesRegex(RuntimeError, "notifyTotal"):
            driver2.drive(CCC_DISABLE_REJECT_SCENE, options2)

    # -- the cancel-connect scene ------------------------------------------------

    def _cancel_connect(
        self,
        *,
        projections: dict[str, dict] | None = None,
        ledger: str | None = None,
    ) -> tuple[_ScriptedDriver, _Peer, dict[str, Any]]:
        """An in-flight connect cancelled while the peer is withdrawn, then peer resumed."""
        driver = self._scripted(
            CANCEL_CONNECT_SCENE,
            projections or _cancel_connect_projection(),
            ledgers={
                "open": _ledger("start"),
                "cancel": _ledger("start"),
                "settle": ledger if ledger is not None else _cancel_connect_ledger(),
            },
        )
        fixture = _Peer()
        options = self._options()
        options.update(fixture=fixture)
        return driver, fixture, options

    def test_a_cancelled_connect_proves_no_ghost_link_after_resume(self) -> None:
        driver, fixture, options = self._cancel_connect()
        driver.drive(CANCEL_CONNECT_SCENE, options)
        self.assertEqual(options["observations"], list(CANCEL_CONNECT_SCENE.trace))
        # Withdraw before connect+cancel, then strict resume (expect_adoption=False) before settle.
        self.assertEqual(fixture.calls, ["withdraw", "resume"])

    def test_a_cancelled_connect_accepts_swapped_cancel_and_wait_order(self) -> None:
        driver, _, options = self._cancel_connect(
            ledger=_cancel_connect_ledger(swapped=True)
        )
        driver.drive(CANCEL_CONNECT_SCENE, options)
        self.assertEqual(options["observations"], list(CANCEL_CONNECT_SCENE.trace))

    def test_a_cancelled_connect_wait_that_timed_out_instead_cannot_pass(self) -> None:
        driver, _, options = self._cancel_connect(
            projections=_cancel_connect_projection(failure="observation/bleng.timeout"),
            ledger=_cancel_connect_ledger(
                detail="observation/bleng.timeout: the wait expired"
            ),
        )
        with self.assertRaisesRegex(RuntimeError, "bleng.cancelled"):
            driver.drive(CANCEL_CONNECT_SCENE, options)

    def test_a_cancelled_connect_that_claims_a_link_cannot_pass(self) -> None:
        driver, _, options = self._cancel_connect(
            projections=_cancel_connect_projection(link="connected")
        )
        with self.assertRaisesRegex(RuntimeError, "link is 'connected'"):
            driver.drive(CANCEL_CONNECT_SCENE, options)

    def test_the_quiet_window_must_be_sampled_after_cancel_connect(self) -> None:
        driver, _, options = self._cancel_connect()
        for row in driver.results["settle"]["receipt"]["steps"]:
            row["observed"].pop("still", None)
        with self.assertRaisesRegex(RuntimeError, "quiet window"):
            driver.drive(CANCEL_CONNECT_SCENE, options)

    # -- the operator's own end scene -----------------------------------------------

    def _disconnect(
        self,
        *,
        projections: dict[str, dict] | None = None,
        ledger: str | None = None,
        values: dict | None = None,
    ) -> tuple[_ScriptedDriver, _Peer, dict[str, Any]]:
        """An operator end answered correctly, then bent by one fact."""
        receipt_values = {
            "disconnect-initial": f"{IO['uuid']}: 1 bytes [00]",
        }
        receipt_values.update(values or {})
        driver = self._scripted(
            DISCONNECT_SCENE,
            projections or _disconnect_projection(),
            gatt={"uuid": IO["uuid"]},
            ledgers={
                "open": _ledger("start"),
                "sever": ledger if ledger is not None else _disconnect_ledger(),
            },
            values={"open": receipt_values, "sever": receipt_values},
        )
        fixture = _Peer(bytes.fromhex(SUBSCRIPTION["value"]))
        options = self._options()
        options.update(fixture=fixture)
        return driver, fixture, options

    def test_an_operator_end_holds_and_retires_what_the_link_carried(self) -> None:
        driver, fixture, options = self._disconnect()
        driver.drive(DISCONNECT_SCENE, options)
        self.assertEqual(options["observations"], list(DISCONNECT_SCENE.trace))
        # The host's only act is the emission that proves the subscription delivered: the end
        # itself is the operator's command, so the peer hears nothing about it.
        self.assertEqual(fixture.calls, ["publish:updates"])

    def test_a_subscription_still_claimed_after_the_end_cannot_pass(self) -> None:
        # The bug this scene exists to catch: a link the App itself reported dead is not a
        # link that can carry a live subscription.
        projections = _disconnect_projection()
        projections["sever"]["severed"] = _frame(
            state="started",
            link="disconnected",
            linkEnd="requested",
            notify="subscribed",
            notifyTotal="1",
        )
        driver, _, options = self._disconnect(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "notify is 'subscribed'"):
            driver.drive(DISCONNECT_SCENE, options)

    def test_an_end_the_app_blames_on_nobody_cannot_pass(self) -> None:
        # The mirror of `passive-disconnect`: an end this screen submitted must be attributed
        # to the operator, not reported as one nobody asked for.
        projections = _disconnect_projection()
        projections["sever"]["severed"] = _frame(
            state="started",
            link="disconnected",
            linkEnd="unrequested",
            notify="ended",
            notifyTotal="1",
        )
        driver, _, options = self._disconnect(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "linkEnd is 'unrequested'"):
            driver.drive(DISCONNECT_SCENE, options)

    def test_a_value_counted_across_the_end_cannot_pass(self) -> None:
        projections = _disconnect_projection()
        projections["sever"]["severed"] = _frame(
            state="started",
            link="disconnected",
            linkEnd="requested",
            notify="ended",
            notifyTotal="2",
        )
        driver, _, options = self._disconnect(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "counted a value across its own end"):
            driver.drive(DISCONNECT_SCENE, options)

    def test_a_record_without_the_disconnect_is_a_different_scene(self) -> None:
        # The ledger is what separates this scene from a peer's end: the same preamble and
        # read without the submitted command describe a peer end, not this scene.
        driver, _, options = self._disconnect(
            ledger=_ledger(
                "start",
                "begin-scan",
                "scan-start-wait",
                "scan-pull",
                "scan-stop",
                "connect",
                "connect-wait",
                "gatt-discover",
                "gatt-discover-wait",
                "gatt-read",
                "gatt-read-wait",
                "close",
            )
        )
        with self.assertRaisesRegex(RuntimeError, "do not describe this scene"):
            driver.drive(DISCONNECT_SCENE, options)

    def test_a_disconnect_that_never_settled_cannot_pass(self) -> None:
        driver, _, options = self._disconnect(
            ledger=_disconnect_ledger(disconnect_wait="failed")
        )
        with self.assertRaisesRegex(RuntimeError, "recorded a failed action"):
            driver.drive(DISCONNECT_SCENE, options)

    def test_the_quiet_window_must_have_been_sampled_after_an_operator_end(
        self,
    ) -> None:
        driver, _, options = self._disconnect()
        for row in driver.results["sever"]["receipt"]["steps"]:
            row["observed"].pop("still", None)
        with self.assertRaisesRegex(RuntimeError, "quiet window"):
            driver.drive(DISCONNECT_SCENE, options)

    # -- the unanswerable connect scene ----------------------------------------------

    def _connect_failure(
        self,
        *,
        projections: dict[str, dict] | None = None,
        ledger: str | None = None,
    ) -> tuple[_ScriptedDriver, _Peer, dict[str, Any]]:
        """A failed connect answered honestly, then bent by one fact."""
        driver = self._scripted(
            CONNECT_FAILURE_SCENE,
            projections or _connect_failure_projection(),
            ledgers={
                "open": _ledger("start"),
                "attempt": ledger if ledger is not None else _connect_failure_ledger(),
            },
        )
        fixture = _Peer()
        options = self._options()
        options.update(fixture=fixture)
        return driver, fixture, options

    def test_an_unanswerable_connect_is_reported_and_never_becomes_a_link(self) -> None:
        driver, fixture, options = self._connect_failure()
        driver.drive(CONNECT_FAILURE_SCENE, options)
        self.assertEqual(options["observations"], list(CONNECT_FAILURE_SCENE.trace))
        # The host's only act is the withdrawal: the App is told nothing, and the peer hears
        # nothing about the attempt the central made.
        self.assertEqual(fixture.calls, ["withdraw"])

    def test_a_projection_that_disagrees_with_the_record_cannot_pass(self) -> None:
        # Two witnesses: the App's record says which failure happened, and its projection must
        # name the same identity. A `none` here would hide a failure behind a blank summary.
        projections = _connect_failure_projection()
        projections["attempt"]["refused"] = _frame(
            state="started", link="none", linkEnd="none", failure="none"
        )
        driver, _, options = self._connect_failure(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "failure is 'none'"):
            driver.drive(CONNECT_FAILURE_SCENE, options)

    def test_a_failed_connect_that_claims_the_link_cannot_pass(self) -> None:
        projections = _connect_failure_projection()
        projections["attempt"]["refused"] = _frame(
            state="started",
            link="connected",
            linkEnd="none",
            failure="observation/bleng.timeout",
        )
        driver, _, options = self._connect_failure(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "link is 'connected'"):
            driver.drive(CONNECT_FAILURE_SCENE, options)

    def test_a_failure_that_invents_an_end_cannot_pass(self) -> None:
        # Nothing began, so nothing ended: an end here would blame a peer or an operator for
        # a link that never existed.
        projections = _connect_failure_projection()
        projections["attempt"]["refused"] = _frame(
            state="started",
            link="none",
            linkEnd="unrequested",
            failure="observation/bleng.timeout",
        )
        driver, _, options = self._connect_failure(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "linkEnd is 'unrequested'"):
            driver.drive(CONNECT_FAILURE_SCENE, options)

    def test_a_platform_status_in_the_record_is_the_identity_it_renders(self) -> None:
        # The other shape of a failure: a status the platform reported. The projection must
        # carry that status, not the App's own domain code.
        ledger = _connect_failure_ledger(
            detail="gatt/bleng.gatt.connect_failed: GATT error "
            "[android/133 BluetoothGatt]"
        )
        projections = _connect_failure_projection()
        for name in ("refused", "silent"):
            projections["attempt"][name] = _frame(
                state="started", link="none", linkEnd="none", failure="android/133"
            )
        driver, _, options = self._connect_failure(
            projections=projections, ledger=ledger
        )
        driver.drive(CONNECT_FAILURE_SCENE, options)

    def test_a_connect_that_settled_cannot_pass_as_a_failure(self) -> None:
        # The scene exists to reject "still connecting" and "it worked".
        driver, _, options = self._connect_failure(
            ledger=_connect_failure_ledger(wait_outcome="succeeded")
        )
        with self.assertRaisesRegex(RuntimeError, "only failed action"):
            driver.drive(CONNECT_FAILURE_SCENE, options)

    def test_an_action_after_the_failed_connect_cannot_pass(self) -> None:
        # A failed link cannot carry a read, a write or a subscription; a record that tried is
        # a different scene, not a longer one.
        driver, _, options = self._connect_failure(
            ledger=_connect_failure_ledger(extra=("gatt-read",))
        )
        with self.assertRaisesRegex(RuntimeError, "do not describe this scene"):
            driver.drive(CONNECT_FAILURE_SCENE, options)

    def test_a_failure_the_record_does_not_identify_cannot_pass(self) -> None:
        driver, _, options = self._connect_failure(
            ledger=_connect_failure_ledger(detail="the connect failed")
        )
        with self.assertRaisesRegex(RuntimeError, "names no failure identity"):
            driver.drive(CONNECT_FAILURE_SCENE, options)

    def test_the_quiet_window_must_have_been_sampled_after_a_failure(self) -> None:
        driver, _, options = self._connect_failure()
        for row in driver.results["attempt"]["receipt"]["steps"]:
            row["observed"].pop("still", None)
        with self.assertRaisesRegex(RuntimeError, "quiet window"):
            driver.drive(CONNECT_FAILURE_SCENE, options)

    # -- the link-facts scene ------------------------------------------------------


if __name__ == "__main__":
    unittest.main()
