"""Managed scene inventory, adoption, auto-connect, recovery, and background semantics."""

from __future__ import annotations

import unittest

from tools.rf import plans as scene_plans
from tools.tests.support.scene_semantics_harness import (
    AUTO_CONNECT_LEDGER,
    AUTO_CONNECT_SCENE,
    BACKGROUND_SCENE,
    INVENTORY_ADOPT_LEDGER,
    INVENTORY_ADOPT_SCENE,
    IO,
    RECOVERY_SCENE,
    SUBSCRIPTION,
    UNSUPPORTED_CODE,
    Any,
    Phase,
    SceneSemanticsMixin,
    _auto_connect_projection,
    _background_ledger,
    _frame,
    _InProcessDriver,
    _inventory_adopt_projection,
    _ledger,
    _ledger_from,
    _Peer,
    _recovery_ledger,
    _recovery_projection,
    _ScriptedDriver,
    json,
)


class SceneSemanticsInventoryTests(SceneSemanticsMixin, unittest.TestCase):
    def _inventory_adopt(
        self,
        *,
        projections: dict[str, dict] | None = None,
        ledger: str | None = None,
    ) -> tuple[_ScriptedDriver, _Peer, dict[str, Any]]:
        """Unified inventory + key adopt + platform adopt + no-scan reconnect."""
        driver = self._scripted(
            INVENTORY_ADOPT_SCENE,
            projections or _inventory_adopt_projection(),
            ledgers={
                "open": _ledger("start"),
                "reconnect": ledger or _ledger(*INVENTORY_ADOPT_LEDGER),
            },
        )
        fixture = _Peer()
        options = self._options()
        options.update(fixture=fixture)
        return driver, fixture, options

    def test_inventory_adopt_queries_adopts_and_reconnects_without_scanning(
        self,
    ) -> None:
        driver, fixture, options = self._inventory_adopt()
        driver.drive(INVENTORY_ADOPT_SCENE, options)
        self.assertEqual(options["observations"], list(INVENTORY_ADOPT_SCENE.trace))
        self.assertEqual(fixture.calls, ["settle", "resume"])

    def test_an_inventory_that_omits_the_linked_peer_cannot_pass(self) -> None:
        driver, _, options = self._inventory_adopt(
            projections=_inventory_adopt_projection(peer="no")
        )
        with self.assertRaisesRegex(RuntimeError, "does not contain the peer"):
            driver.drive(INVENTORY_ADOPT_SCENE, options)

    def test_an_empty_inventory_cannot_pass(self) -> None:
        driver, _, options = self._inventory_adopt(
            projections=_inventory_adopt_projection(count="0", peer="no")
        )
        with self.assertRaisesRegex(RuntimeError, "no usable entries"):
            driver.drive(INVENTORY_ADOPT_SCENE, options)

    def test_key_adopt_refusal_is_rejected(self) -> None:
        # `adopt_peripheral` is a pure key parser supported unconditionally on every platform.
        driver, _, options = self._inventory_adopt(
            projections=_inventory_adopt_projection(
                adopt="unsupported",
                adopt_failure="submission/" + UNSUPPORTED_CODE,
            )
        )
        with self.assertRaisesRegex(RuntimeError, "adopt submission did not succeed"):
            driver.drive(INVENTORY_ADOPT_SCENE, options)

    def test_a_resolved_identity_that_names_another_peer_cannot_pass(self) -> None:
        driver, _, options = self._inventory_adopt(
            projections=_inventory_adopt_projection(platform_matches="no")
        )
        with self.assertRaisesRegex(RuntimeError, "does not name the live link"):
            driver.drive(INVENTORY_ADOPT_SCENE, options)

    def test_inventory_adopt_ledger_refuses_missing_no_scan_reconnect(self) -> None:
        missing = list(INVENTORY_ADOPT_LEDGER[:-3]) + ["close"]
        driver, _, options = self._inventory_adopt(ledger=_ledger(*missing))
        with self.assertRaisesRegex(RuntimeError, "do not describe inventory-adopt"):
            driver.drive(INVENTORY_ADOPT_SCENE, options)

    def test_inventory_adopt_accepts_refused_bonded_and_companion_inventories(
        self,
    ) -> None:
        ledger = _ledger_from(
            [
                ("start", "succeeded", ""),
                ("begin-scan", "succeeded", ""),
                ("scan-start-wait", "succeeded", ""),
                ("scan-pull", "succeeded", ""),
                ("scan-stop", "succeeded", ""),
                ("connect", "succeeded", ""),
                ("connect-wait", "succeeded", ""),
                ("devices-query", "succeeded", ""),
                ("devices-query-wait", "succeeded", ""),
                ("adopt", "succeeded", ""),
                ("adopt-platform", "succeeded", ""),
                ("adopt-platform-wait", "succeeded", ""),
                ("devices-query", "failed", UNSUPPORTED_CODE + ": no bonded"),
                ("devices-query", "failed", UNSUPPORTED_CODE + ": no companion"),
                ("disconnect", "succeeded", ""),
                ("disconnect-wait", "succeeded", ""),
                ("connect", "succeeded", ""),
                ("connect-wait", "succeeded", ""),
                ("close", "succeeded", ""),
            ]
        )
        driver, _, options = self._inventory_adopt(
            projections=_inventory_adopt_projection(
                bonded="unsupported", companion="unsupported"
            ),
            ledger=ledger,
        )
        driver.drive(INVENTORY_ADOPT_SCENE, options)
        self.assertEqual(options["observations"], list(INVENTORY_ADOPT_SCENE.trace))

    def test_inventory_adopt_rejects_mismatched_bonded_kind(self) -> None:
        projections = _inventory_adopt_projection()
        projections["open"]["bonded"] = _frame(
            state="started",
            link="connected",
            devices="done",
            devicesKind="companion",
            devicesCount="0",
        )
        driver, _, options = self._inventory_adopt(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "answers a different inventory"):
            driver.drive(INVENTORY_ADOPT_SCENE, options)

    # -- the standing-request scene ------------------------------------------------

    def _auto_connect(
        self,
        *,
        projections: dict[str, dict] | None = None,
        ledger: str | None = None,
    ) -> tuple[_ScriptedDriver, _Peer, dict[str, Any]]:
        driver = self._scripted(
            AUTO_CONNECT_SCENE,
            projections or _auto_connect_projection(),
            ledgers={"settle": ledger or _ledger(*AUTO_CONNECT_LEDGER)},
        )
        fixture = _Peer()
        options = self._options()
        options.update(fixture=fixture)
        return driver, fixture, options

    def test_a_standing_request_links_after_the_peer_returns(self) -> None:
        driver, fixture, options = self._auto_connect()
        driver.drive(AUTO_CONNECT_SCENE, options)
        self.assertEqual(options["observations"], list(AUTO_CONNECT_SCENE.trace))
        self.assertEqual(fixture.calls, ["withdraw", "resume:adoption-expected"])

    def test_an_unsupported_auto_connect_is_rejected_on_both_platforms(self) -> None:
        driver, _, options = self._auto_connect(
            projections=_auto_connect_projection(
                answer="unsupported",
                link="none",
                failure="operation/" + UNSUPPORTED_CODE,
            ),
        )
        with self.assertRaisesRegex(RuntimeError, "did not link"):
            driver.drive(AUTO_CONNECT_SCENE, options)

    def test_an_unanswered_standing_request_cannot_pass(self) -> None:
        driver, _, options = self._auto_connect(
            projections=_auto_connect_projection(answer="pending", link="connecting")
        )
        with self.assertRaisesRegex(RuntimeError, "did not link"):
            driver.drive(AUTO_CONNECT_SCENE, options)

    # -- the repeated peer ends scene ---------------------------------------------

    def _recovery(
        self,
        *,
        cycles: int | None = None,
        projections: dict[str, dict] | None = None,
        ledger: str | None = None,
        cycle_0_after: str | None = None,
    ) -> tuple[_ScriptedDriver, _Peer, dict[str, Any]]:
        """N peer ends answered correctly, then bent by one fact."""
        cycles = RECOVERY_SCENE.cycles if cycles is None else cycles
        if cycles is None:
            raise AssertionError("the recovery scene declares no cycles")
        cycle_ledgers = {
            f"announce:{index}": (
                ledger
                if ledger is not None
                else _recovery_ledger(index + 1, closed=(index == cycles - 1))
            )
            for index in range(cycles)
        }
        cycle_ledgers["scan:0"] = cycle_ledgers[f"announce:{cycles - 1}"]
        values: dict[str, dict[str, str]] = {
            f"scan:{index}": {f"cycle-{index}-value": f"{IO['uuid']}: 1 bytes [00]"}
            for index in range(cycles)
        }
        values["announce:0"] = {
            "cycle-0-after": cycle_0_after or f"{IO['uuid']}: 1 bytes [00]"
        }
        driver = self._scripted(
            RECOVERY_SCENE,
            projections or _recovery_projection(cycles),
            gatt={"uuid": IO["uuid"]},
            ledgers=cycle_ledgers,
            values=values,
        )
        fixture = _Peer()
        options = self._options()
        options.update(fixture=fixture)
        return driver, fixture, options

    def test_a_recovery_repeats_the_cycle_on_one_owner(self) -> None:
        cycles = RECOVERY_SCENE.cycles or 0
        driver, fixture, options = self._recovery()
        driver.drive(RECOVERY_SCENE, options)
        self.assertEqual(options["observations"], list(RECOVERY_SCENE.trace))
        # One drop per cycle, and the peer offers itself again only between cycles: that
        # alternation is the scene, not an optimisation of it.
        self.assertEqual(fixture.calls, ["drop", "resume"] * (cycles - 1) + ["drop"])
        record = json.loads(
            (self.last_output / "record.json").read_text(encoding="utf-8")
        )
        hosts = [phase["host"] for phase in record["phases"]]
        self.assertEqual(len(hosts), cycles * 2)
        self.assertIsNone(hosts[0], "the first cycle opens the session")
        self.assertEqual(hosts[1::2], ["drop"] * cycles)
        self.assertEqual(hosts[2::2], ["resume"] * (cycles - 1))

    def test_a_cycle_whose_own_read_never_settled_cannot_pass(self) -> None:
        # A scan is a run in the App, so each cycle's read is that run's first settled read.
        # A zero here means the cycle reached the peer but read it from an older run.
        projections = _recovery_projection(RECOVERY_SCENE.cycles or 0)
        projections["scan:1"]["cycle-1-served"] = _frame(
            state="started",
            scan="stopped",
            link="connected",
            gatt="ready",
            gattMatch="one",
            gattRead="done",
            gattReadTotal="0",
        )
        driver, _, options = self._recovery(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "gattReadTotal is '0'"):
            driver.drive(RECOVERY_SCENE, options)

    def test_a_recovery_cycle_that_blames_nobody_cannot_pass(self) -> None:
        projections = _recovery_projection(RECOVERY_SCENE.cycles or 0)
        projections["announce:1"]["cycle-1-announced"] = _frame(
            state="started", link="disconnected", linkEnd="requested"
        )
        driver, _, options = self._recovery(projections=projections)
        with self.assertRaisesRegex(RuntimeError, "linkEnd is 'requested'"):
            driver.drive(RECOVERY_SCENE, options)

    def test_a_recovery_must_not_have_learned_an_end_from_a_failed_read(self) -> None:
        driver, _, options = self._recovery(
            ledger=_recovery_ledger(RECOVERY_SCENE.cycles or 0, read_wait="failed")
        )
        with self.assertRaisesRegex(RuntimeError, "recorded a failed action"):
            driver.drive(RECOVERY_SCENE, options)

    def test_recovery_cycle_0_refuses_value_appearing_after_passive_end(self) -> None:
        driver, _, options = self._recovery(cycle_0_after=f"{IO['uuid']}: 1 bytes [37]")
        with self.assertRaisesRegex(RuntimeError, "a value appeared"):
            driver.drive(RECOVERY_SCENE, options)

    def test_recovery_cycle_0_requires_sampled_quiet_window(self) -> None:
        driver, _, options = self._recovery()
        for row in driver.results["announce:0"]["receipt"]["steps"]:
            row["observed"].pop("still", None)
        with self.assertRaisesRegex(RuntimeError, "quiet window"):
            driver.drive(RECOVERY_SCENE, options)

    def _background(
        self,
        *,
        values_after_resume: str = "2",
        away: str = "passed",
        held: float | None = None,
        ledger: str | None = None,
    ) -> tuple[_InProcessDriver, dict[str, dict]]:
        """A background/foreground cycle the App answered correctly, then bent by one fact."""
        driver = self._driver(scene=BACKGROUND_SCENE)
        per_phase = {
            "open": self._phase_view(
                driver,
                "open",
                {
                    "initial": _frame(state="idle", scan="idle"),
                    "started": _frame(state="started"),
                    "scanning": _frame(
                        state="started",
                        scan="running",
                        scanTotal="2",
                        scanFilter=SUBSCRIPTION["uuid"],
                        failure="none",
                    ),
                    "stopped": _frame(scan="stopped"),
                    "linked": _frame(link="connected"),
                    "topology": _frame(
                        gatt="ready",
                        gattMatch="one",
                        gattProps="read,notify,indicate",
                    ),
                },
            ),
            "subscribe": self._phase_view(
                driver,
                "subscribe",
                {
                    "subscribed": _frame(
                        notify="subscribed", notifyMode=SUBSCRIPTION["mode"]
                    )
                },
            ),
            "value": self._phase_view(
                driver,
                "value",
                {
                    "notified": _frame(
                        notify="subscribed",
                        notifyMode=SUBSCRIPTION["mode"],
                        notifyTotal="1",
                    )
                },
            ),
            "away": {
                **self._phase_view(driver, "away", {}, held=held),
                "status": away,
            },
            "back": self._phase_view(
                driver,
                "back",
                {
                    "resumed": _frame(
                        link="connected",
                        notify="subscribed",
                        notifyMode=SUBSCRIPTION["mode"],
                    ),
                    "drained": _frame(
                        notify="subscribed",
                        notifyMode=SUBSCRIPTION["mode"],
                        notifyTotal=values_after_resume,
                    ),
                    "closed": _frame(state="closed"),
                },
                ledger=ledger if ledger is not None else _background_ledger(),
            ),
        }
        return driver, per_phase

    def test_a_subscription_that_outlived_the_background_window_is_the_whole_trace(
        self,
    ) -> None:
        # The scene's claim is an ordering, not a set of facts: the second value can only be
        # there because the subscription was still alive while the App was away.
        driver, per_phase = self._background()
        self.assertEqual(driver._observations(per_phase), list(BACKGROUND_SCENE.trace))

    def test_a_value_the_background_window_lost_cannot_pass(self) -> None:
        # One value after resuming means the window lost the second one, whatever the App's
        # link and subscription labels still say: "connected" is not "it kept delivering".
        driver, per_phase = self._background(values_after_resume="1")
        with self.assertRaisesRegex(
            RuntimeError, "did not outlive the background window"
        ):
            driver._observations(per_phase)

    def test_a_window_the_app_did_not_stay_away_for_cannot_pass(self) -> None:
        # The `away` phase is the fact, so a phase that did not pass cannot be narrated as one
        # that did — even when every later observation looks right.
        driver, per_phase = self._background(away="failed")
        with self.assertRaisesRegex(RuntimeError, "background phase did not pass"):
            driver._observations(per_phase)

    def test_a_window_the_receipt_does_not_show_cannot_pass(self) -> None:
        # A driver whose background step stopped holding the window would still report every
        # later fact correctly. The receipt has to show the dwell it claims, the same way the
        # passive-disconnect scene refuses a quiet window that was never sampled.
        driver, per_phase = self._background(held=12.0)
        with self.assertRaisesRegex(
            RuntimeError,
            f"of the declared {scene_plans.BACKGROUND_DWELL_SECONDS}s background window",
        ):
            driver._observations(per_phase)

    def test_a_background_step_without_a_sample_cannot_pass(self) -> None:
        driver, per_phase = self._background()
        for row in per_phase["away"]["receipt"]["steps"]:
            row["observed"].pop("background", None)
        with self.assertRaisesRegex(RuntimeError, "was not sampled"):
            driver._observations(per_phase)

    def test_the_background_step_declares_the_window_it_holds(self) -> None:
        # C8 stated for a platform wait: the App is put away for `for` seconds, so the plan
        # states that window and both drivers refuse a step that leaves it out. An undeclared
        # hold would be a driver's own idea of how long "in the background" means.
        driver = self._driver(scene=BACKGROUND_SCENE)
        (away,) = driver._steps(Phase("away"))
        self.assertEqual(away["op"], "background")
        self.assertIsInstance(away["for"], int)
        self.assertGreater(away["for"], 0, away)

    def test_returning_waits_for_the_away_value_instead_of_reading_the_old_one(
        self,
    ) -> None:
        # The pull's wait is satisfied by the value that was already on screen before the App
        # left, so the plan must wait for the App's own counter instead of reading a frame the
        # previous cycle already explains. Measured on 2026-11-26: `drained` read
        # `notifyTotal=1` and `closed` read 2 a moment later, which the derivation correctly
        # refused as "the value emitted while the App was away never arrived".
        driver = self._driver(scene=BACKGROUND_SCENE)
        steps = driver._steps(Phase("back"))
        drained = next(
            index for index, step in enumerate(steps) if step.get("as") == "drained"
        )
        counter = next(
            index
            for index, step in enumerate(steps[:drained])
            if step.get("op") == "wait"
            and (step.get("status") or {}).get("notifyTotal") == "2"
        )
        self.assertLess(counter, drained)

    def test_background_rejects_silent_reconnect_or_wrong_pull_count_in_ledger(
        self,
    ) -> None:
        driver, per_phase = self._background(
            ledger=(
                "omitted=0\n"
                "1|start|succeeded|\n"
                "2|begin-scan|succeeded|\n"
                "3|scan-start-wait|succeeded|\n"
                "4|scan-pull|succeeded|\n"
                "5|scan-stop|succeeded|\n"
                "6|connect|succeeded|\n"
                "7|connect-wait|succeeded|\n"
                "8|gatt-discover|succeeded|\n"
                "9|gatt-discover-wait|succeeded|\n"
                "10|notify-enable|succeeded|\n"
                "11|notify-enable-wait|succeeded|\n"
                "12|notify-pull|succeeded|\n"
                "13|close|succeeded|"
            )
        )
        with self.assertRaisesRegex(RuntimeError, "exactly 2 succeeded notify-pull"):
            driver._observations(per_phase)

        driver2, per_phase2 = self._background(
            ledger=(
                "omitted=0\n"
                "1|start|succeeded|\n"
                "2|begin-scan|succeeded|\n"
                "3|scan-start-wait|succeeded|\n"
                "4|scan-pull|succeeded|\n"
                "5|scan-stop|succeeded|\n"
                "6|connect|succeeded|\n"
                "7|connect-wait|succeeded|\n"
                "8|gatt-discover|succeeded|\n"
                "9|gatt-discover-wait|succeeded|\n"
                "10|notify-enable|succeeded|\n"
                "11|notify-enable-wait|succeeded|\n"
                "12|notify-pull|succeeded|\n"
                "13|connect|succeeded|\n"
                "14|connect-wait|succeeded|\n"
                "15|notify-pull|succeeded|\n"
                "16|close|succeeded|"
            )
        )
        with self.assertRaisesRegex(RuntimeError, "do not describe this scene"):
            driver2._observations(per_phase2)


if __name__ == "__main__":
    unittest.main()
