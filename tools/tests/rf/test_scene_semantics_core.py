"""Managed scene vocabulary, scan, subscription, IO, and derivation core semantics."""

from __future__ import annotations

import unittest

from tools.tests.support.scene_semantics_harness import (
    ADVERTISED,
    CANCELLATION_SCENE,
    CCC_DISABLE_REJECT_SCENE,
    CCC_ENABLE_REJECT_SCENE,
    DEVICE,
    DISCONNECT_SCENE,
    FRAME,
    INDICATION_SCENE,
    IO,
    IO_LEDGER,
    IO_SCENE,
    NOTIFICATION_SCENE,
    RECOVERY_SCENE,
    SCAN_LEDGER,
    SCAN_SCENE,
    SCENES,
    SERVICE_UUID,
    SUBSCRIPTION,
    SUBSCRIPTION_LEDGER,
    WRITE_REJECT_SCENE,
    Phase,
    SceneSemanticsMixin,
    _Emitter,
    _InProcessDriver,
    _io_projection,
    _io_values,
    _ledger,
    _scan_projection,
    _subscription_projection,
    json,
    time,
    types,
)


class SceneSemanticsCoreTests(SceneSemanticsMixin, unittest.TestCase):
    def test_a_host_action_is_one_row_between_the_phases(self) -> None:
        # `notification` is `subscribe`, then the host emits, then `collect`. The handoff is
        # a step of the merged plan because a subscription can only receive a value after the
        # peer's CCC is written — it is not a second run of the App.
        driver = self._driver()
        steps = driver._merged_steps()
        handoffs = [
            index for index, step in enumerate(steps) if step.get("op") == "handoff"
        ]
        self.assertEqual(len(handoffs), 1, steps)
        handoff = steps[handoffs[0]]
        self.assertEqual(handoff["action"], "publish")
        subscribe = driver._steps(Phase("subscribe"))
        self.assertEqual(
            handoffs[0], len(subscribe), "the host acts after the subscribing phase"
        )
        # A read name that two phases could both use is prefixed with its phase, so one
        # process-wide receipt cannot overwrite the earlier value.
        reads = [step for step in steps if step.get("op") == "read"]
        self.assertTrue(reads)
        for step in reads:
            self.assertIn("::", step["as"], step)

    def test_the_slices_are_cut_by_the_plan_that_was_built(self) -> None:
        driver = self._ready(self._driver())
        steps = driver._merged_steps()
        # A passing receipt is exactly the plan; each read contributes its own value under
        # the name the plan emitted, which is how the slice restores plan-local names.
        values = {}
        for phase in driver._phases:
            for step in driver._steps(phase):
                if step.get("op") == "read":
                    values[f"{phase.name}::{step['as']}"] = FRAME
        document = {
            "status": "passed",
            "receipt": {
                "schema_version": 1,
                "driver": "android-scene-driver",
                "verdict": "passed",
                "steps": [
                    {
                        "index": index,
                        "op": step.get("op"),
                        "ok": True,
                        "elapsed_ms": 0,
                        "observed": {},
                    }
                    for index, step in enumerate(steps)
                ],
                "observations": values,
            },
        }

        sliced = driver._split_phases(document)

        self.assertEqual(sorted(sliced), sorted(phase.name for phase in driver._phases))
        for phase in driver._phases:
            view = sliced[phase.name]
            self.assertEqual(
                [row["step"] for row in view["receipt"]["steps"]],
                list(driver._steps(phase)),
                f"{phase.name} kept another phase's rows",
            )
            expected = {
                step["as"]: FRAME
                for step in driver._steps(phase)
                if step.get("op") == "read"
            }
            self.assertEqual(view["receipt"]["observations"], expected, phase.name)

    def test_a_short_receipt_is_refused_only_when_it_claims_to_have_passed(
        self,
    ) -> None:
        driver = self._ready(self._driver())
        steps = driver._merged_steps()
        short = {
            "status": "passed",
            "receipt": {
                "schema_version": 1,
                "driver": "android-scene-driver",
                "verdict": "passed",
                "steps": [
                    {
                        "index": index,
                        "op": step.get("op"),
                        "ok": True,
                        "elapsed_ms": 0,
                        "observed": {},
                    }
                    for index, step in enumerate(steps[:-1])
                ],
                "observations": {},
            },
        }
        with self.assertRaisesRegex(RuntimeError, "shorter than the plan"):
            driver._split_phases(short)
        # A failed receipt is a prefix of its plan by definition, and slicing it as far as
        # it goes is what lets a failed scene still explain itself.
        failed = {
            **short,
            "receipt": {**short["receipt"], "verdict": "failed"},
        }
        sliced = driver._split_phases(failed)
        self.assertTrue(sliced)

    # -- publishing -------------------------------------------------------------

    def test_a_failed_scene_publishes_its_record_and_still_raises(self) -> None:
        driver = self._ready(self._driver(scene=SCAN_SCENE, fail=True))
        with self.assertRaisesRegex(RuntimeError, "never answered"):
            driver.drive(SCAN_SCENE, self._options())
        published = {path.name for path in self.output.iterdir()}
        self.assertEqual(published, {"plan.json", "record.json"})
        record = json.loads((self.output / "record.json").read_text(encoding="utf-8"))
        self.assertEqual(record["status"], "failed")
        self.assertIn("never answered", record["primary_error"])
        self.assertEqual(record["kind"], "test-semantics")
        self.assertEqual(record["scope"], "test-semantics-scene")

    def test_the_driver_is_one_shot(self) -> None:
        # `require_handoff` is the one entry that binds a scene to a run, and it may succeed
        # exactly once: a second call would let one scene inherit another's identity.
        driver = self._driver(scene=SCAN_SCENE)
        phone = types.SimpleNamespace(device="00000000-0000-0000-0000-000000000000")
        arguments = {
            "platform": "test",
            "candidate": None,
            "phone": phone,
            "run_id": self.run_id,
            "app_id": "test.bundle",
            "deadline": time.monotonic() + 60.0,
        }
        handoff = driver.require_handoff(**arguments)
        self.assertEqual(handoff["kind"], "test-semantics")
        self.assertEqual(handoff["session_id"], f"test-semantics:{self.run_id}")
        # `require_handoff` is the only caller of the artifact seam: the handoff states the
        # exact bytes this run will drive, before anything is installed.
        self.assertEqual(handoff["test_artifact_sha256"], "0" * 64)
        self.assertEqual(driver.seams, [], "no device work before the plan is made")
        with self.assertRaisesRegex(RuntimeError, "one-shot"):
            driver.require_handoff(**arguments)

    def test_an_unknown_scene_is_refused_before_the_driver_exists(self) -> None:
        from tools.rf.evidence import SceneEvidence

        with self.assertRaisesRegex(ValueError, "no native plan yet"):
            self._driver(
                scene=SceneEvidence(name="no-such-scene", rf="x", trace=("x",))
            )

    # -- the scan scene ----------------------------------------------------------

    def test_a_scan_that_matched_the_fixture_is_the_whole_trace(self) -> None:
        driver = self._scripted(
            SCAN_SCENE,
            {"scan": _scan_projection()},
            ledgers={"scan": _ledger(*SCAN_LEDGER)},
        )
        options = self._options()
        driver.drive(SCAN_SCENE, options)
        self.assertEqual(options["observations"], list(SCAN_SCENE.trace))
        # Nothing here is a platform fact: one plan, one receipt, one derived trace.
        self.assertEqual(driver.seams, ["phase:scan"])

    def test_a_flat_executor_receipt_gets_its_plan_steps_back(self) -> None:
        # The iOS XCTest executor publishes `op`/`observed` rows without the plan step. The
        # derivations read the plan's own fields (`id`, `enabled`, `for`, `waitAny`), so the
        # rows must be normalized exactly as the one-process slice does.
        driver = self._driver(scene=SCAN_SCENE)
        steps = driver._steps(driver._phases[0])
        result = {
            "receipt": {
                "steps": [
                    {"index": 0, "op": steps[0]["op"], "observed": {}},
                    {
                        "index": 1,
                        "op": steps[1]["op"],
                        "observed": {},
                        "step": {"sentinel": True},
                    },
                ]
            }
        }

        rows = driver._attach_plan_steps(result, steps)["receipt"]["steps"]

        self.assertIs(rows[0]["step"], steps[0])
        self.assertEqual(rows[1]["step"], {"sentinel": True})

    def test_an_advertisement_that_is_not_the_fixture_cannot_pass(self) -> None:
        # The pull loop reports what it saw; a scene that accepted any nearby advertisement
        # would be evidence about the room, not about the peer this run leased.
        driver = self._scripted(
            SCAN_SCENE,
            {"scan": _scan_projection()},
            ledgers={"scan": _ledger(*SCAN_LEDGER)},
            advertised='exists label=name="neighbour"; rssi=-50',
        )
        with self.assertRaisesRegex(RuntimeError, "does not name the fixture"):
            driver.drive(SCAN_SCENE, self._options())

    def test_matching_the_peer_does_not_establish_a_usable_scan_rssi(self) -> None:
        for value in ("not reported", "127", "0", "-128"):
            driver = self._scripted(
                SCAN_SCENE,
                {"scan": _scan_projection()},
                ledgers={"scan": _ledger(*SCAN_LEDGER)},
                advertised=ADVERTISED.replace("rssi=-50", f"rssi={value}"),
            )
            with (
                self.subTest(rssi=value),
                self.assertRaisesRegex(RuntimeError, "unusable RSSI"),
            ):
                driver.drive(SCAN_SCENE, self._options())

    def test_advertisement_missing_rssi_connectable_or_services_fails_closed(
        self,
    ) -> None:
        cases = [
            (
                'exists label=name="RF-Test-A"; connectable=true\nservices='
                + SERVICE_UUID,
                "unusable RSSI",
                None,
            ),
            (
                'exists label=name="RF-Test-A"; rssi=-50\nservices=' + SERVICE_UUID,
                "not connectable",
                None,
            ),
            (
                'exists label=name="RF-Test-A"; rssi=-50; connectable=true',
                "does not advertise service",
                SERVICE_UUID,
            ),
        ]
        for advertised, pattern, service_filter in cases:
            driver = self._scripted(
                SCAN_SCENE,
                {"scan": _scan_projection()},
                ledgers={"scan": _ledger(*SCAN_LEDGER)},
                advertised=advertised,
            )
            if service_filter is not None:
                driver._service_filter = service_filter
            with (
                self.subTest(advertised=advertised),
                self.assertRaisesRegex(RuntimeError, pattern),
            ):
                driver.drive(SCAN_SCENE, self._options())

    def test_a_ledger_that_does_not_describe_the_scene_cannot_pass(self) -> None:
        # The App's own ordered record is the second witness: it says the operations ran in
        # the order the scene claims, independently of the projection it renders.
        driver = self._scripted(
            SCAN_SCENE,
            {"scan": _scan_projection()},
            ledgers={
                "scan": _ledger("start", "begin-scan", "scan-start-wait", "close")
            },
        )
        with self.assertRaisesRegex(RuntimeError, "do not describe this scene"):
            driver.drive(SCAN_SCENE, self._options())

    def test_a_scene_that_starts_after_another_closed_it_is_the_same_precondition(
        self,
    ) -> None:
        # A batched sequence reuses one App process: a previous scene's own `close-session`
        # leaves `closed`, while a fresh launch reports `idle`. Both mean no run is in
        # progress, and the scene's next step starts the one it owns.
        projection = _scan_projection()
        projection["initial"]["state"] = "closed"
        driver = self._scripted(
            SCAN_SCENE,
            {"scan": projection},
            ledgers={"scan": _ledger(*SCAN_LEDGER)},
        )
        options = self._options()
        driver.drive(SCAN_SCENE, options)
        self.assertEqual(options["observations"], list(SCAN_SCENE.trace))

    def test_a_scene_that_starts_over_a_running_run_cannot_pass(self) -> None:
        projection = _scan_projection()
        projection["initial"]["state"] = "started"
        driver = self._scripted(
            SCAN_SCENE,
            {"scan": projection},
            ledgers={"scan": _ledger(*SCAN_LEDGER)},
        )
        with self.assertRaisesRegex(RuntimeError, "initial.state"):
            driver.drive(SCAN_SCENE, self._options())

    def test_a_contradictory_projection_cannot_pass(self) -> None:
        # The trace is derived from what the App published, so a receipt whose facts
        # contradict the scene must fail here instead of producing an accepted trace.
        projection = _scan_projection()
        projection["scanning"]["scan"] = "failed"
        driver = self._scripted(
            SCAN_SCENE,
            {"scan": projection},
            ledgers={"scan": _ledger(*SCAN_LEDGER)},
        )
        with self.assertRaisesRegex(RuntimeError, "scanning.scan"):
            driver.drive(SCAN_SCENE, self._options())

    # -- the subscription scene --------------------------------------------------

    def test_a_subscription_keeps_the_emission_between_its_two_phases(self) -> None:
        # The scene's claim is an ordering the App cannot produce alone: the subscription is
        # established before the host emits, so the value's arrival is evidence about the
        # subscription rather than about the App's own state.
        subscribe, collect = _subscription_projection()
        driver = self._scripted(
            NOTIFICATION_SCENE,
            {"subscribe": subscribe, "collect": collect},
            ledgers={
                "subscribe": _ledger("start"),
                "collect": _ledger(*SUBSCRIPTION_LEDGER),
            },
        )
        emitter = _Emitter(bytes.fromhex(SUBSCRIPTION["value"]))
        # One list for both witnesses: a phase boundary and an authority check interleave,
        # and their exact order is what says the host acted between two App runs.
        order = driver.seams
        options = self._options()
        options.update(
            fixture=emitter, require_app_authority=lambda: order.append("authority")
        )

        driver.drive(NOTIFICATION_SCENE, options)

        self.assertEqual(emitter.roles, [NOTIFICATION_SCENE.characteristic_role])
        self.assertEqual(
            order, ["phase:subscribe", "authority", "authority", "phase:collect"]
        )
        self.assertEqual(options["observations"], list(NOTIFICATION_SCENE.trace))

    def test_an_emission_the_profile_does_not_declare_is_refused(self) -> None:
        # The peer emits on a role, and the bytes it emits are the profile's, not the
        # fixture's idea of them: a different value would make the collected observation
        # describe a scene the profile never declared.
        subscribe, _ = _subscription_projection()
        driver = self._scripted(
            NOTIFICATION_SCENE,
            {"subscribe": subscribe, "collect": {}},
            ledgers={"subscribe": _ledger("start")},
        )
        options = self._options()
        options.update(fixture=_Emitter(b"\xff\xff"))
        with self.assertRaisesRegex(RuntimeError, "does not declare"):
            driver.drive(NOTIFICATION_SCENE, options)

    def test_an_indication_subscription_is_the_same_scene_with_its_own_mode(
        self,
    ) -> None:
        # `indication` is the same derivation as `notification` with the other mode, and the
        # mode is asserted rather than assumed: the App has to report what it actually
        # established, so one platform cannot silently deliver the other kind.
        subscribe, collect = _subscription_projection(mode="indication")
        driver = self._scripted(
            INDICATION_SCENE,
            {"subscribe": subscribe, "collect": collect},
            ledgers={
                "subscribe": _ledger("start"),
                "collect": _ledger(*SUBSCRIPTION_LEDGER),
            },
            subscription={**SUBSCRIPTION, "mode": "indication"},
        )
        options = self._options()
        options.update(fixture=_Emitter(bytes.fromhex(SUBSCRIPTION["value"])))

        driver.drive(INDICATION_SCENE, options)

        self.assertEqual(options["observations"], list(INDICATION_SCENE.trace))

    def test_an_indication_the_app_reports_as_a_notification_cannot_pass(self) -> None:
        subscribe, collect = _subscription_projection()
        driver = self._scripted(
            INDICATION_SCENE,
            {"subscribe": subscribe, "collect": collect},
            ledgers={
                "subscribe": _ledger("start"),
                "collect": _ledger(*SUBSCRIPTION_LEDGER),
            },
            subscription={**SUBSCRIPTION, "mode": "indication"},
        )
        options = self._options()
        options.update(fixture=_Emitter(bytes.fromhex(SUBSCRIPTION["value"])))
        with self.assertRaisesRegex(RuntimeError, "notifyMode is 'notification'"):
            driver.drive(INDICATION_SCENE, options)

    # -- the read/write scene ----------------------------------------------------

    def _io(self, *, projection: dict | None = None, values: dict | None = None):
        """A read/write scene answered correctly, then bent by one fact."""
        return self._scripted(
            IO_SCENE,
            {"io": projection or _io_projection()},
            gatt=IO,
            ledgers={"io": _ledger(*IO_LEDGER)},
            values={"io": values or _io_values()},
        )

    def test_an_io_scene_proves_the_peer_stored_the_write(self) -> None:
        driver = self._io()
        options = self._options()
        driver.drive(IO_SCENE, options)
        self.assertEqual(options["observations"], list(IO_SCENE.trace))
        # What a reviewer reads back: one phase, its own plan, and no fixture action — the
        # read/write scene never needs the host to touch the peer between two App runs.
        record = json.loads(
            (self.last_output / "record.json").read_text(encoding="utf-8")
        )
        self.assertEqual(record["plan"], "io")
        self.assertEqual([phase["name"] for phase in record["phases"]], ["io"])
        self.assertIsNone(record["phases"][0]["host"])

    def test_a_read_back_that_did_not_change_cannot_pass(self) -> None:
        # A write receipt proves the App handed the bytes over; only the second read proves
        # the peer stored them, so an unchanged value is a failure rather than a no-op.
        driver = self._io(values=_io_values(readback="1 bytes [00]"))
        with self.assertRaisesRegex(RuntimeError, "not a stored value"):
            driver.drive(IO_SCENE, self._options())

    def test_a_write_without_response_that_did_not_mutate_peer_cannot_pass(
        self,
    ) -> None:
        driver = self._io(values=_io_values(readback_nr="1 bytes [37]"))
        with self.assertRaisesRegex(RuntimeError, "did not mutate peer storage"):
            driver.drive(IO_SCENE, self._options())

    def test_a_reading_routed_through_another_characteristic_is_refused(self) -> None:
        values = _io_values()
        values["io-readback"] = f"{SERVICE_UUID}: 1 bytes [37]"
        driver = self._io(values=values)
        with self.assertRaisesRegex(RuntimeError, "another characteristic"):
            driver.drive(IO_SCENE, self._options())

    def test_a_write_receipt_is_not_a_read_value(self) -> None:
        values = _io_values()
        values["io-initial"] = f"{IO['uuid']}: wrote 1 bytes (withResponse)"
        driver = self._io(values=values)
        with self.assertRaisesRegex(RuntimeError, "not a value rendering"):
            driver.drive(IO_SCENE, self._options())

    def test_a_target_the_peer_cannot_serve_is_refused_before_any_io(self) -> None:
        for properties, message in (
            ("write,writeNoResponse", "not readable"),
            ("read,notify", "both write and writeNoResponse"),
            ("read,write", "both write and writeNoResponse"),
        ):
            with (
                self.subTest(properties=properties),
                self.assertRaisesRegex(RuntimeError, message),
            ):
                self._io(projection=_io_projection(properties=properties)).drive(
                    IO_SCENE, self._options()
                )

    def test_a_connected_rssi_must_be_a_negative_reading(self) -> None:
        for reading, message in (
            ("0 dBm", "-127..-1 dBm"),
            ("-200 dBm", "-127..-1 dBm"),
            ("RSSI not read", "not a reading"),
        ):
            with (
                self.subTest(reading=reading),
                self.assertRaisesRegex(RuntimeError, message),
            ):
                self._io(values=_io_values(rssi=reading)).drive(
                    IO_SCENE, self._options()
                )

    def test_the_io_ledger_must_show_the_write_between_its_two_reads(self) -> None:
        # The projection says a value changed; the App's own ordered record says the change
        # happened because of the write, and not between two reads it happened to make.
        driver = self._scripted(
            IO_SCENE,
            {"io": _io_projection()},
            gatt=IO,
            ledgers={"io": _ledger("start", "gatt-read", "gatt-read-wait", "close")},
            values={"io": _io_values()},
        )
        with self.assertRaisesRegex(RuntimeError, "do not describe this scene"):
            driver.drive(IO_SCENE, self._options())

    # -- construction -------------------------------------------------------------

    def test_a_scene_must_name_the_peer_it_drives(self) -> None:
        # Without a name the pull loop would succeed on any nearby advertisement, so this is
        # a refusal rather than a default.
        with self.assertRaisesRegex(ValueError, "expected local name"):
            _InProcessDriver(
                scene=SCAN_SCENE,
                device=DEVICE,
                app_id="test.bundle",
                output=self.output,
                cwd=self.root,
            )

    def test_a_scene_that_reads_a_profile_target_needs_one(self) -> None:
        # The lane never chooses a characteristic: the producer derives it from the profile,
        # and a scene that would read or subscribe without one has nothing to address.
        for scene in (
            NOTIFICATION_SCENE,
            IO_SCENE,
            CANCELLATION_SCENE,
            WRITE_REJECT_SCENE,
            CCC_ENABLE_REJECT_SCENE,
            CCC_DISABLE_REJECT_SCENE,
            RECOVERY_SCENE,
            DISCONNECT_SCENE,
        ):
            with (
                self.subTest(scene=scene.name),
                self.assertRaisesRegex(ValueError, "profile-derived"),
            ):
                self._driver(scene=scene, subscription=None, gatt=None)

    def test_a_scene_cannot_declare_a_target_it_does_not_drive(self) -> None:
        # A key no scene uses is refused instead of ignored: an ignored target is a scene
        # that silently did not exercise what its caller asked for.
        with self.assertRaisesRegex(ValueError, "declares no read/write target"):
            self._driver(scene=SCAN_SCENE, gatt=IO)

    def test_an_io_payload_the_write_input_cannot_carry_is_refused(self) -> None:
        # The App encodes its write input as UTF-8 text, so the payload has to be printable
        # ASCII of the declared length; anything else would write different bytes.
        for payload in ("", " 7", "7\n", "\x00", "é", "7" * 17):
            with (
                self.subTest(payload=payload),
                self.assertRaisesRegex(ValueError, "printable ASCII"),
            ):
                self._driver(
                    scene=IO_SCENE,
                    gatt={
                        "uuid": IO["uuid"],
                        "write": payload,
                        "write_no_response": "8",
                    },
                )

    def test_the_run_budget_must_be_usable(self) -> None:
        driver = self._driver(scene=SCAN_SCENE)
        with self.assertRaisesRegex(ValueError, "finite positive budget"):
            driver.drive(SCAN_SCENE, {"timeout": 0, "observations": []})

    def test_every_managed_scene_kind_reaches_a_derivation(self) -> None:
        """A new scene with a phase list but no derivation would fail only on a phone.

        This drives the dispatcher with an empty phase map: the derivation's own complaint
        (a missing phase) is fine — what must never happen is "no observation derivation
        for a <kind> scene", because that scene could never pass anywhere.
        """
        for scene in SCENES.values():
            with self.subTest(scene=scene.name):
                driver = self._driver_for(scene)
                with self.assertRaises(Exception) as caught:
                    driver._observations({})
                self.assertNotIn(
                    "no observation derivation", str(caught.exception), scene.name
                )

    def test_corrupt_retained_result_or_publish_error_never_masks_primary_failure(
        self,
    ) -> None:
        from unittest.mock import patch

        driver = self._ready(self._driver(scene=SCAN_SCENE))

        def _failing_run_scene_plan(raw_dir, *args, **kwargs):
            target = raw_dir / SCAN_SCENE.name / str(driver._run_id)
            target.mkdir(parents=True, exist_ok=True)
            (target / "result.json").write_text("{truncated", encoding="utf-8")
            raise TimeoutError("PRIMARY DEVICE TIMEOUT")

        with (
            patch.object(
                driver, "_run_scene_plan", side_effect=_failing_run_scene_plan
            ),
            patch.object(driver, "_publish", side_effect=OSError("disk full")),
            self.assertRaisesRegex(TimeoutError, "PRIMARY DEVICE TIMEOUT") as ctx,
        ):
            driver.drive(SCAN_SCENE, self._options())
        notes = getattr(ctx.exception, "__notes__", [])
        self.assertTrue(
            any("driver witness publication failed" in note for note in notes),
            notes,
        )

        # When _run_scene_plan already captured merged in memory and a later step fails
        # while disk result.json is absent or non-dict, _publish still keeps _run_document.
        driver2 = self._ready(self._driver(scene=SCAN_SCENE))
        driver2._output = self.root / "attempt-2" / "driver"
        in_memory_doc = {
            "status": "failed",
            "failure": "synthetic failure",
            "receipt": {
                "schema_version": 1,
                "driver": "android-scene-driver",
                "scene": SCAN_SCENE.name,
                "run_id": str(driver2._run_id),
                "verdict": "failed",
                "failure": "synthetic failure",
                "steps": [],
                "observations": {},
            },
        }
        with (
            patch.object(driver2, "_run_scene_plan", return_value=in_memory_doc),
            self.assertRaises(RuntimeError),
        ):
            driver2.drive(SCAN_SCENE, self._options())
        record = json.loads(
            (driver2._output / "record.json").read_text(encoding="utf-8")
        )
        self.assertIn("scene_artifact", record)
        self.assertIsNotNone(record["phases"][0]["result"])

    # -- the cancellation scene ---------------------------------------------------


if __name__ == "__main__":
    unittest.main()
