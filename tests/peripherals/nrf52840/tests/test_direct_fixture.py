from __future__ import annotations

import io
import json
import os
import tempfile
import time
import unittest
from builtins import BaseExceptionGroup
from collections.abc import Iterator
from contextlib import contextmanager, redirect_stdout
from dataclasses import replace
from functools import partial
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from nrfix import resource_lease
from nrfix.btp.attestation_wire import (
    encode_attestation,
)
from nrfix.btp.commands import GAP, GATT, BtpCommandError
from nrfix.btp.fault import EngineFlags, FaultController, FaultWireError, Opcode
from nrfix.btp.gap import (
    CONTROLLER_INFO,
    GAP_DEVICE_CONNECTED,
    GAP_DEVICE_DISCONNECTED,
)
from nrfix.btp.gatt import (
    GattAttribute,
    GattAttributeValue,
    uuid_to_le_bytes,
)
from nrfix.btp.gatt import (
    tester_characteristic_native_permissions as native_permissions,
)
from nrfix.btp.serial_transport import SerialByteTransport
from nrfix.btp.session import BtpSession
from nrfix.btp.transport import FramedTransport
from nrfix.fixture import direct as direct_fixture
from nrfix.fixture import doctor
from nrfix.fixture import session as fixture_session
from nrfix.fixture.attestation import (
    FixtureAttestationError,
    parse_attestation,
)
from nrfix.fixture.peers import PeerTracker
from nrfix.profile import (
    ProfileError,
    load_profile,
    multifunction_profile,
)
from nrfix.resource_lease import (
    DeviceLease,
    ResourceLeaseError,
)
from nrfix.resources import image_path
from nrfix.testing.direct_fixture_resources import (
    ServiceWire,
    bind_btp_session,
    emulator_session,
    sample_plan,
)
from nrfix.testing.direct_fixture_resources import (
    resources as fixture_resources,
)
from nrfix.testing.fault_emulator import PEER, Clock, Wire

from tests.peripherals.nrf52840 import direct_fixture as scene_fixture
from tests.peripherals.nrf52840.support.hold_fixture import bind_session


def _session_plan(**kwargs: str) -> SimpleNamespace:
    plan = sample_plan(**kwargs)
    plan.profile_plan = multifunction_profile("a")
    return plan


class DirectFixtureActiveSessionTests(unittest.TestCase):
    def setUp(self) -> None:
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        firmware = Path(__file__).resolve().parents[1] / "firmware"
        profile_path = firmware / "profiles/multifunction-rf-v2-b.json"
        profile = load_profile(profile_path)
        declaration = json.loads(image_path("multifunction-rf-v2-b").read_bytes())
        declaration.pop("settings")
        declaration.update(
            image_sha256="ab" * 32,
            service_uuid=profile.service_uuid,
            local_name=profile.local_name,
        )
        contract_path = root / "synthetic-contract.json"
        contract_path.write_text(json.dumps(declaration), encoding="utf-8")
        with patch.object(
            fixture_session, "identity_for_port", return_value="jlink:123456"
        ):
            self.plan = fixture_session.prepare_session(
                contract_path,
                profile_path,
                root / "attempt",
                port="test-port",
                service_uuid=profile.service_uuid,
            )
        declaration.pop("fixture_role")
        self.wire = ServiceWire([])
        self.installed = parse_attestation(declaration)
        self.wire.attestation = encode_attestation(self.installed)
        self.resources = self.enterContext(fixture_resources(self.wire.events))
        self.resources.session.pop_event.return_value = None
        self.enterContext(
            patch.object(resource_lease, "RESOURCE_LOCK_ROOT", root / "locks")
        )
        self.lease = self.enterContext(
            DeviceLease("jlink", "123456", purpose="synthetic active guard")
        )
        self.resources.owner.require.side_effect = self.lease.require
        bind_btp_session(self.resources, BtpSession(self.wire))
        self.provision = self.enterContext(
            patch.object(doctor, "provision", return_value={"read-write": 51})
        )
        self.fixture = direct_fixture.DirectFixture(
            self.plan.port, self.plan.profile_path, fixture_session=self.plan
        )
        self.addCleanup(self.fixture.stop)

    def guard(self, plan: fixture_session.FixtureSession | None = None) -> None:
        before = (
            len(self.wire.sent),
            list(self.resources.serial.mock_calls),
            list(self.resources.gap.mock_calls),
            list(self.resources.gatt.mock_calls),
        )
        receipt = (
            (
                self.plan.receipt_path.read_bytes(),
                self.plan.receipt_path.stat().st_mtime_ns,
            )
            if self.plan.receipt_path.exists()
            else None
        )
        try:
            self.assertIsNone(
                self.fixture.require_active_session(self.plan if plan is None else plan)
            )
        finally:
            self.assertEqual(
                before,
                (
                    len(self.wire.sent),
                    list(self.resources.serial.mock_calls),
                    list(self.resources.gap.mock_calls),
                    list(self.resources.gatt.mock_calls),
                ),
            )
            self.assertEqual(
                receipt,
                (
                    self.plan.receipt_path.read_bytes(),
                    self.plan.receipt_path.stat().st_mtime_ns,
                )
                if self.plan.receipt_path.exists()
                else None,
            )

    def test_constructor_uses_the_frozen_session_profile_without_reopening_it(
        self,
    ) -> None:
        self.assertIs(self.fixture.profile, self.plan.profile_plan)
        direct_fixture.load_profile.assert_not_called()

    def test_unstarted_and_receipt_only_fixture_are_not_active(self) -> None:
        for old_receipt in (False, True):
            with self.subTest(old_receipt=old_receipt):
                if old_receipt:
                    self.plan.receipt_path.write_text("old receipt", encoding="utf-8")
                with self.assertRaisesRegex(RuntimeError, "not active"):
                    self.guard()
        self.resources.owner.require.assert_called_once()  # Constructor only.
        self.assertEqual(self.wire.sent, [])

    def test_one_shot_overrides_persistent_policy_before_advertising(self) -> None:
        self.wire.registered.update((GAP, GATT))
        self.wire.advertising_policy = "persistent"
        self.resources.gap.start_advertising.side_effect = lambda *_: self.assertEqual(
            self.wire.advertising_policy, "one-shot"
        )
        self.fixture.start()
        self.guard()
        self.resources.gap.start_advertising.assert_called_once()

    def test_policy_readback_mismatch_prevents_advertising_and_releases(self) -> None:
        self.wire.registered.update((GAP, GATT))
        self.wire.advertising_policy = "persistent"
        self.wire.fault = "policy-stuck"
        with self.assertRaisesRegex(BtpCommandError, "not one-shot"):
            self.fixture.start(deadline=direct_fixture.time.monotonic() + 5)
        self.resources.gap.start_advertising.assert_not_called()
        self.assertEqual(
            self.wire.events[-3:], ["session-close", "serial-close", "release"]
        )

    def test_real_start_attests_advertises_then_guard_is_read_only_until_stop(
        self,
    ) -> None:
        def advertising(*args: object) -> None:
            with self.assertRaisesRegex(RuntimeError, "not active"):
                self.guard()

        self.resources.gap.start_advertising.side_effect = advertising
        self.assertEqual(
            self.fixture.start(before_mutations=advertising), {"read-write": 51}
        )
        receipt = self.plan.receipt_path.read_bytes()
        fixture_session.verify_receipt(
            self.plan, fixture_identity=(os.getpid(), os.getpgid(0))
        )
        self.assertEqual(self.wire.events.count("attest"), 1)
        self.resources.gap.start_advertising.assert_called_once()
        self.resources.owner.require.reset_mock()
        self.guard(replace(self.plan))  # Value equality, not Python object identity.
        self.resources.owner.require.assert_called_once_with("jlink", "123456")

        def stopping() -> None:
            with self.assertRaisesRegex(RuntimeError, "not active"):
                self.guard()

        with patch.object(self.fixture._peers, "disconnect_all", side_effect=stopping):
            self.fixture.stop()
        with self.assertRaisesRegex(RuntimeError, "not active"):
            self.guard()
        self.assertEqual(self.plan.receipt_path.read_bytes(), receipt)

    def failed_start(self, stage: str) -> None:
        if stage == "attest":
            self.wire.attestation = encode_attestation(
                replace(self.installed, image_sha256="00" * 32)
            )
        elif stage == "provision":
            self.provision.side_effect = RuntimeError("provision failed")
        else:
            self.resources.gap.start_advertising.side_effect = RuntimeError(
                "advertise failed"
            )
        with self.assertRaises(RuntimeError):
            self.fixture.start()
        with self.assertRaisesRegex(RuntimeError, "not active"):
            self.guard()
        before = len(self.wire.sent), self.provision.call_count
        with self.assertRaises(RuntimeError):
            self.fixture.start()
        self.assertEqual((len(self.wire.sent), self.provision.call_count), before)
        self.fixture.stop()
        with self.assertRaisesRegex(RuntimeError, "not active"):
            self.guard()
        if stage == "attest":
            self.assertFalse(self.plan.receipt_path.exists())
            self.assertEqual(self.resources.gap.mock_calls, [])
            self.assertEqual(self.resources.gatt.mock_calls, [])
            self.provision.assert_not_called()
        else:
            self.assertTrue(self.plan.receipt_path.exists())

    def test_failed_proof_never_becomes_active_or_allows_teardown_mutation(
        self,
    ) -> None:
        self.failed_start("attest")

    def test_provision_failure_never_becomes_active_or_retries(self) -> None:
        self.failed_start("provision")

    def test_advertising_failure_never_becomes_active_or_retries(self) -> None:
        self.failed_start("advertise")

    def test_old_receipt_does_not_authorize_unstarted_or_new_fixture_start(
        self,
    ) -> None:
        self.fixture.start()
        original = self.plan.receipt_path.read_bytes()
        self.fixture.stop()
        self.wire.events.clear()
        with fixture_resources(self.wire.events) as resources:
            fixture = direct_fixture.DirectFixture(
                self.plan.port, self.plan.profile_path, fixture_session=self.plan
            )
            with self.assertRaisesRegex(RuntimeError, "not active"):
                fixture.require_active_session(self.plan)
            with self.assertRaisesRegex(
                fixture_session.FixtureSessionError, "existing receipt"
            ):
                fixture.start()
            resources.session.request.assert_not_called()
            self.assertEqual(resources.gap.mock_calls, [])
            self.assertEqual(resources.gatt.mock_calls, [])
            self.assertEqual(self.plan.receipt_path.read_bytes(), original)
            with self.assertRaisesRegex(RuntimeError, "not active"):
                fixture.require_active_session(self.plan)

    def test_foreign_plan_and_local_identity_drift_fail_before_lease_check(
        self,
    ) -> None:
        self.fixture.start()
        self.resources.owner.require.reset_mock()
        for foreign in (
            replace(self.plan, session_id="87654321-4321-4321-8321-cba987654321"),
            replace(self.plan, port="foreign-port"),
            replace(self.plan, resource_identity="jlink:999999"),
        ):
            with self.subTest(plan=foreign), self.assertRaises(RuntimeError):
                self.guard(foreign)
        for target, field, value in (
            (self.fixture, "_fixture_session", None),
            (self.fixture, "_port", "foreign-port"),
            (self.resources.owner, "identity", "jlink:999999"),
            (self.fixture, "_fixture_session", replace(self.plan)),
            (self.fixture, "_session", Mock()),
            (self.fixture, "_lease", Mock(identity=self.plan.resource_identity)),
        ):
            with (
                self.subTest(field=field),
                patch.object(target, field, value),
                self.assertRaises(RuntimeError),
            ):
                self.guard()
        self.fixture.request_stop()
        with self.assertRaisesRegex(RuntimeError, "stop"):
            self.guard()
        self.resources.owner.require.assert_not_called()

    def test_lease_loss_is_rejected_without_btp_or_serial_io(self) -> None:
        self.fixture.start()
        with (
            patch.object(os, "getpid", return_value=os.getpid() + 1),
            self.assertRaisesRegex(ResourceLeaseError, "not active"),
        ):
            self.guard()
        self.lease.release()
        try:
            with self.assertRaisesRegex(ResourceLeaseError, "not active"):
                self.guard()
        finally:
            self.lease.acquire()

    def test_local_state_is_rechecked_after_lease_validation(self) -> None:
        self.fixture.start()
        for target, field, value in (
            (self.fixture, "_fixture_session", None),
            (self.fixture, "_port", "foreign-port"),
            (self.resources.owner, "identity", "jlink:999999"),
            (self.fixture, "_fixture_session", replace(self.plan)),
            (self.fixture, "_session", Mock()),
            (self.fixture, "_lease", Mock(identity=self.plan.resource_identity)),
        ):
            with self.subTest(field=field):
                original = getattr(target, field)

                with patch.object(
                    self.fixture._transport,
                    "require",
                    side_effect=partial(setattr, target, field, value),
                ):
                    try:
                        with self.assertRaises(RuntimeError):
                            self.guard()
                    finally:
                        setattr(target, field, original)
        with (
            patch.object(
                self.fixture._transport,
                "require",
                side_effect=self.fixture.request_stop,
            ),
            self.assertRaisesRegex(RuntimeError, "stop"),
        ):
            self.guard()

    def test_close_during_lease_validation_revokes_the_active_session(self) -> None:
        self.fixture.start()
        sent = list(self.wire.sent)
        with (
            patch.object(
                self.fixture._transport,
                "require",
                side_effect=self.fixture.close_resources,
            ),
            self.assertRaisesRegex(RuntimeError, "not active"),
        ):
            self.fixture.require_active_session(self.plan)
        self.assertEqual(self.wire.sent, sent)
        self.resources.session.close.assert_called_once_with()

    def test_duplicate_start_is_rejected_without_attestation_or_provisioning(
        self,
    ) -> None:
        self.fixture.start()
        before = len(self.wire.sent), self.provision.call_count
        with self.assertRaisesRegex(RuntimeError, "already"):
            self.fixture.start()
        self.assertEqual((len(self.wire.sent), self.provision.call_count), before)
        self.guard()


class DirectFixtureLeaseTests(unittest.TestCase):
    def test_attestation_failure_blocks_all_mutation_and_ready_and_releases(
        self,
    ) -> None:
        plan = _session_plan()
        profile = plan.profile_path
        for error in (
            FixtureAttestationError("wrong image"),
            TimeoutError("attestation timed out"),
            ResourceLeaseError("selected identity mismatch"),
        ):
            with self.subTest(error=error):
                events: list[str] = []
                attest = Mock(side_effect=error)

                with (
                    fixture_resources(events) as resources,
                    patch.object(fixture_session, "attest_session", attest),
                    patch.object(direct_fixture, "NrfDoctor") as doctor,
                    redirect_stdout(io.StringIO()) as output,
                    self.assertRaisesRegex(type(error), str(error)),
                ):
                    scene_fixture.serve("test-port", profile, fixture_session=plan)
                resources.owner.pin_port.assert_called_once_with("test-port")
                attest.assert_called_once_with(
                    plan,
                    resources.session,
                    lease=resources.owner,
                    port="test-port",
                    verify_port=resources.owner.pin_port.return_value,
                )
                doctor.assert_not_called()
                self.assertEqual(resources.gap.mock_calls, [])
                self.assertEqual(resources.gatt.mock_calls, [])
                self.assertNotIn("NRF52840_DIRECT_READY", output.getvalue())
                resources.session.close.assert_called_once_with()
                resources.serial.close.assert_called_once_with()
                self.assertEqual(
                    events[-3:], ["session-close", "serial-close", "release"]
                )
                self.assertEqual(events.count("release"), 1)

    def test_real_start_registers_before_hook_and_provisions_only_after_hook(
        self,
    ) -> None:
        for warm in (False, True):
            with self.subTest(warm=warm):
                events: list[str] = []
                plan = _session_plan()
                profile = plan.profile_path
                session = BtpSession(ServiceWire(events, warm=warm))
                handles = {"read-write": 51}
                with (
                    fixture_resources(events) as resources,
                    patch.object(
                        fixture_session,
                        "attest_session",
                        side_effect=lambda *a, **kw: resources.step("attest"),
                    ),
                    patch.object(
                        doctor,
                        "provision",
                        side_effect=lambda *a, handles=handles: resources.step(
                            "provision", handles
                        ),
                    ),
                    patch.object(
                        direct_fixture.DirectFixture,
                        "_start_advertising",
                        side_effect=lambda: resources.step("advertise"),
                    ),
                ):
                    bind_btp_session(resources, session)
                    fixture = direct_fixture.DirectFixture(
                        "test-port", profile, fixture_session=plan
                    )

                    def hook(fixture: direct_fixture.DirectFixture = fixture) -> None:
                        resources.step("hook")
                        self.assertEqual(
                            FaultController(
                                emulator_session(fixture),
                                fixture.fixture_session.session_id,
                            )
                            .require_idle()
                            .engine_flags,
                            0,
                        )

                    start = len(events)
                    try:
                        self.assertEqual(fixture.start(before_mutations=hook), handles)
                        service_steps = ["services"]
                        for service in (GAP, GATT):
                            service_steps.append(f"probe-{service}")
                            if not warm:
                                service_steps.extend(
                                    (f"register-{service}", f"probe-{service}")
                                )
                        self.assertEqual(
                            events[start:],
                            [
                                "attest",
                                *service_steps,
                                "status",
                                "hook",
                                "status",
                                "status",  # Revalidate the boot after the hook.
                                "advertising-stop",
                                "controller",
                                "provision",
                                "status",  # Same boot before configuring GAP.
                                "advertising-stop",
                                "policy-one-shot",
                                "advertise",
                            ],
                        )
                    finally:
                        fixture.close_resources()
                    self.assertEqual(events.count("release"), 1)
                    resources.session.close.assert_called_once_with()

    def test_real_start_hook_failure_never_provisions_or_performs_teardown_mutations(
        self,
    ) -> None:
        for fault in ("foreign", "unknown", "hook"):
            with self.subTest(fault=fault):
                events: list[str] = []
                plan = _session_plan()
                profile = plan.profile_path
                session = BtpSession(ServiceWire(events, fault=fault))
                with (
                    fixture_resources(events) as resources,
                    patch.object(fixture_session, "attest_session"),
                    patch.object(doctor, "provision") as provision,
                    patch.object(
                        direct_fixture.DirectFixture, "_start_advertising"
                    ) as advertise,
                ):
                    bind_btp_session(resources, session)
                    fixture = direct_fixture.DirectFixture(
                        "test-port", profile, fixture_session=plan
                    )

                    def hook(fixture: direct_fixture.DirectFixture = fixture) -> None:
                        FaultController(
                            emulator_session(fixture),
                            fixture.fixture_session.session_id,
                        ).require_idle()
                        raise RuntimeError("hook failed")

                    error_type, message = (
                        (BtpCommandError, "ATT fault BTP failure")
                        if fault == "unknown"
                        else (FaultWireError, "foreign resources")
                        if fault == "foreign"
                        else (RuntimeError, "hook failed")
                    )
                    with self.assertRaisesRegex(error_type, message):
                        fixture.start(before_mutations=hook)
                    fixture.stop()
                    with self.assertRaisesRegex(RuntimeError, "not active"):
                        fixture.require_active_session(plan)
                    with self.assertRaisesRegex(RuntimeError, "not active"):
                        fixture.publish_notification("updates")
                    provision.assert_not_called()
                    advertise.assert_not_called()
                    self.assertEqual(resources.gap.mock_calls, [])
                    self.assertEqual(resources.gatt.mock_calls, [])
                    self.assertEqual(events.count(f"register-{GATT}"), 1)
                    self.assertLess(
                        events.index(f"probe-{GATT}"), events.index("status")
                    )
                    self.assertEqual(
                        events[-3:], ["session-close", "serial-close", "release"]
                    )
                    resources.session.close.assert_called_once_with()

    def test_session_profile_mismatch_fails_before_lease_or_serial(self) -> None:
        with (
            patch.object(direct_fixture, "port_lease") as lease,
            patch.object(direct_fixture, "open_serial") as serial,
            self.assertRaisesRegex(ValueError, "profile does not match"),
        ):
            direct_fixture.DirectFixture(
                "test-port",
                Path("canonical-profile.json"),
                fixture_session=_session_plan(),
            )
        lease.assert_not_called()
        serial.assert_not_called()

    def test_session_port_and_dk_identity_mismatch_release_without_serial_open(
        self,
    ) -> None:
        for port, identity, message in (
            ("swapped-port", "jlink:123456", "port does not match"),
            ("test-port", "jlink:999999", "resource identity does not match"),
        ):
            with self.subTest(port=port, identity=identity):
                events: list[str] = []
                plan = _session_plan(port=port, resource_identity=identity)
                with (
                    fixture_resources(events) as resources,
                    patch.object(fixture_session, "attest_session") as attest,
                    redirect_stdout(io.StringIO()) as output,
                    self.assertRaisesRegex(ResourceLeaseError, message),
                ):
                    scene_fixture.serve(
                        "test-port", plan.profile_path, fixture_session=plan
                    )
                resources.port_lease.assert_called_once_with(
                    "test-port", purpose="nrfix direct BTP fixture", lease=None
                )
                resources.open_serial.assert_not_called()
                resources.serial.close.assert_not_called()
                resources.session.close.assert_not_called()
                self.assertEqual(resources.gap.mock_calls, [])
                self.assertEqual(resources.gatt.mock_calls, [])
                attest.assert_not_called()
                self.assertNotIn("NRF52840_DIRECT_READY", output.getvalue())
                self.assertEqual(events, ["acquire", "release"])

    def test_lease_loss_before_start_closes_without_mutation(self) -> None:
        events: list[str] = []
        with fixture_resources(events) as resources:
            fixture = direct_fixture.DirectFixture("test-port", Path("test-profile"))
            resources.owner.require.side_effect = ResourceLeaseError("lease expired")
            with self.assertRaisesRegex(ResourceLeaseError, "lease expired"):
                fixture.start()
            fixture.stop()
            resources.gap.stop_advertising.assert_not_called()
            self.assertEqual(resources.gatt.mock_calls, [])
        self.assertEqual(events[-3:], ["session-close", "serial-close", "release"])
        self.assertEqual(events.count("release"), 1)

    def test_lease_loss_blocks_each_serial_read_and_write_but_not_close(self) -> None:
        owner = Mock(spec=DeviceLease)
        owner.identity = "jlink:123456"
        owner.require.side_effect = ResourceLeaseError("lease expired")
        serial = Mock()
        transport = direct_fixture.LeasedTransport(
            serial, lambda: owner.require("jlink", "123456")
        )
        for operation in (
            lambda: transport.write(b"command"),
            lambda: transport.read(1.0),
        ):
            with self.assertRaisesRegex(ResourceLeaseError, "lease expired"):
                operation()
        serial.write.assert_not_called()
        serial.read.assert_not_called()
        self.assertEqual(owner.require.call_count, 2)
        owner.require.assert_called_with("jlink", "123456")
        transport.close()
        serial.close.assert_called_once_with()

    def test_conflict_prevents_serial_open(self) -> None:
        events: list[str] = []
        with fixture_resources(events, ("acquire",)) as resources:
            with self.assertRaisesRegex(ResourceLeaseError, "failed acquire"):
                direct_fixture.DirectFixture("test-port", Path("test-profile"))
            resources.open_serial.assert_not_called()
            resources.serial.close.assert_not_called()
            resources.session.close.assert_not_called()
        self.assertEqual(events, ["acquire"])

    def test_constructor_failure_closes_resources_before_releasing_lease(self) -> None:
        for failure in ("open", "transport", "session", "gap", "gatt", "profile"):
            with self.subTest(failure=failure):
                events: list[str] = []
                with fixture_resources(events, (failure,)) as resources:
                    with self.assertRaisesRegex(RuntimeError, f"failed {failure}"):
                        direct_fixture.DirectFixture("test-port", Path("test-profile"))
                    if failure != "open":
                        resources.serial.close.assert_called_once_with()
                        self.assertEqual(events[-2], "serial-close")
                    if failure in ("gap", "gatt", "profile"):
                        resources.session.close.assert_called_once_with()
                        self.assertEqual(events[-3], "session-close")
                    else:
                        resources.session.close.assert_not_called()
                self.assertEqual(events[-1], "release")

    def test_constructor_cleanup_failures_still_release_lease(self) -> None:
        events: list[str] = []
        with (
            fixture_resources(events, ("profile", "session-close", "serial-close")),
            self.assertRaises(BaseExceptionGroup) as caught,
        ):
            direct_fixture.DirectFixture("test-port", Path("test-profile"))
        self.assertIsInstance(caught.exception, direct_fixture.FixtureConstructionError)
        self.assertIsInstance(caught.exception, Exception)
        self.assertEqual(
            [str(error) for error in caught.exception.exceptions],
            ["failed profile", "failed session-close", "failed serial-close"],
        )
        self.assertEqual(
            events[-4:], ["profile", "session-close", "serial-close", "release"]
        )

    def test_constructor_primary_and_each_unwind_error_keep_identity_and_kind(
        self,
    ) -> None:
        for interrupted in ("none", "construction", "session", "lease"):
            with self.subTest(interrupted=interrupted):
                events: list[str] = []
                primary = (
                    KeyboardInterrupt("construction interrupted")
                    if interrupted == "construction"
                    else ValueError("invalid profile")
                )
                session_error = (
                    KeyboardInterrupt("session close interrupted")
                    if interrupted == "session"
                    else RuntimeError("session close failed")
                )
                serial_error = OSError("serial close failed")
                lease_error = (
                    KeyboardInterrupt("lease release interrupted")
                    if interrupted == "lease"
                    else ResourceLeaseError("lease release failed")
                )
                with fixture_resources(events) as resources:
                    original_scope = resources.port_lease.side_effect

                    @contextmanager
                    def scope(
                        *args,
                        original_scope=original_scope,
                        lease_error=lease_error,
                        **kwargs,
                    ):
                        with original_scope(*args, **kwargs) as owner:
                            yield owner
                        raise lease_error

                    def fail(step, error):
                        resources.step(step)
                        raise error

                    resources.port_lease.side_effect = scope
                    direct_fixture.load_profile.side_effect = (
                        lambda _, primary=primary: fail("profile", primary)
                    )
                    resources.session.close.side_effect = partial(
                        fail, "session-close", session_error
                    )
                    resources.serial.close.side_effect = partial(
                        fail, "serial-close", serial_error
                    )
                    with self.assertRaises(BaseException) as caught:
                        direct_fixture.DirectFixture("test-port", Path("test-profile"))
                    error = caught.exception
                    self.assertIsInstance(error, BaseExceptionGroup)
                    self.assertIsInstance(
                        error, direct_fixture.FixtureConstructionError
                    )
                    self.assertEqual(
                        error.exceptions,
                        (primary, session_error, serial_error, lease_error),
                    )
                    self.assertEqual(
                        isinstance(error, Exception), interrupted == "none"
                    )
                    # Parent classification survives except*/subgroup processing.
                    ordinary, interruption = error.split(Exception)
                    self.assertIsInstance(
                        ordinary, direct_fixture.FixtureConstructionError
                    )
                    if interrupted != "none":
                        self.assertIsInstance(
                            interruption, direct_fixture.FixtureConstructionError
                        )
                    resources.session.close.assert_called_once()
                    resources.serial.close.assert_called_once()
                    self.assertEqual(
                        events[-4:],
                        ["profile", "session-close", "serial-close", "release"],
                    )
                    self.assertEqual(resources.gap.mock_calls, [])
                    self.assertEqual(resources.gatt.mock_calls, [])

    def test_constructor_real_session_and_serial_close_failure_is_collected_once(
        self,
    ) -> None:
        events: list[str] = []
        primary = ValueError("profile rejected after serial open")
        secondary = KeyboardInterrupt("physical serial close interrupted")
        port = Mock()
        port.close.side_effect = secondary
        serial = SerialByteTransport(port)
        with (
            fixture_resources(events) as resources,
            patch.object(direct_fixture, "FramedTransport", FramedTransport),
            patch.object(direct_fixture, "BtpSession", BtpSession),
        ):
            resources.open_serial.side_effect = lambda _: resources.step("open", serial)
            direct_fixture.load_profile.side_effect = primary
            with self.assertRaises(BaseExceptionGroup) as caught:
                direct_fixture.DirectFixture("test-port", Path("test-profile"))
            self.assertIsInstance(
                caught.exception, direct_fixture.FixtureConstructionError
            )
            self.assertEqual(caught.exception.exceptions, (primary, secondary))
            port.close.assert_called_once()
            port.write.assert_not_called()
            port.read.assert_not_called()
            self.assertEqual(events.count("release"), 1)
            self.assertEqual(events[-1], "release")
            self.assertEqual(resources.gap.mock_calls, [])
            self.assertEqual(resources.gatt.mock_calls, [])

    def test_constructor_clean_failure_and_interruption_are_reraised_unchanged(
        self,
    ) -> None:
        for primary in (
            ValueError("invalid profile"),
            KeyboardInterrupt("construct interrupted"),
        ):
            with self.subTest(primary=primary):
                events: list[str] = []
                with fixture_resources(events) as resources:
                    direct_fixture.load_profile.side_effect = primary
                    with self.assertRaises(type(primary)) as caught:
                        direct_fixture.DirectFixture("test-port", Path("test-profile"))
                    self.assertIs(caught.exception, primary)
                    resources.session.close.assert_called_once()
                    resources.serial.close.assert_called_once()
                    self.assertEqual(
                        events[-3:], ["session-close", "serial-close", "release"]
                    )
                    self.assertEqual(resources.gap.mock_calls, [])
                    self.assertEqual(resources.gatt.mock_calls, [])

    @contextmanager
    def sessionless_resources(
        self, events: list[str], failures: tuple[str, ...] = ()
    ) -> Iterator[SimpleNamespace]:
        # Keep the real doctor, profile inspection and teardown on the same GATT mock.
        profile = multifunction_profile("a")
        ch = profile.characteristic_for_role("read-write")
        profile = replace(profile, characteristics=(ch,))
        with (
            fixture_resources(events, failures) as resources,
            patch.object(direct_fixture, "load_profile", return_value=profile),
            patch.object(doctor.NrfDoctor, "ensure_services", return_value=(0, {})),
            patch.object(doctor, "GapCommands", return_value=resources.gap),
            patch.object(doctor, "GattCommands", return_value=resources.gatt),
        ):
            resources.session.pop_event.return_value = None
            resources.session.poll_event.side_effect = AssertionError(
                "unexpected event loop"
            )
            resources.gatt.get_attributes.return_value = (
                GattAttribute(1, 1, "2800"),
                GattAttribute(2, 1, "2803"),
                GattAttribute(3, native_permissions(ch.permissions), ch.uuid),
            )
            resources.gatt.get_attribute_value.side_effect = {
                1: GattAttributeValue(0, uuid_to_le_bytes(profile.service_uuid)),
                2: GattAttributeValue(
                    0, bytes((ch.properties, 3, 0)) + uuid_to_le_bytes(ch.uuid)
                ),
            }.__getitem__
            yield resources

    def test_unstarted_stop_releases_without_mutating_the_device(self) -> None:
        events: list[str] = []
        with fixture_resources(events) as resources:
            resources.session.pop_event.return_value = None
            fixture = direct_fixture.DirectFixture("test-port", Path("test-profile"))
            fixture.stop()
            self.assertEqual(resources.gatt.mock_calls, [])
            self.assertEqual(resources.gap.mock_calls, [])
        self.assertEqual(events[-3:], ["session-close", "serial-close", "release"])

    def test_sessionless_rejected_or_failed_attach_never_resets_resident_gatt(
        self,
    ) -> None:
        for failure, message in (
            ("inventory", "cannot inspect resident"),
            ("wrong-slot", "outside the requested service"),
            ("write", "write"),
            ("advertise", "advertise"),
        ):
            with self.subTest(failure=failure):
                events: list[str] = []
                with self.sessionless_resources(events) as resources:
                    gatt = resources.gatt
                    if failure == "inventory":
                        gatt.get_attributes.side_effect = BtpCommandError("inventory")
                    elif failure == "wrong-slot":
                        other = multifunction_profile("b")
                        gatt.get_attribute_value.side_effect = None
                        gatt.get_attribute_value.return_value = GattAttributeValue(
                            0, uuid_to_le_bytes(other.service_uuid)
                        )
                    elif failure == "write":
                        gatt.set_value.side_effect = BtpCommandError("write")
                    else:
                        resources.gap.start_advertising.side_effect = BtpCommandError(
                            "advertise"
                        )
                    with self.assertRaisesRegex(
                        (ProfileError, BtpCommandError), message
                    ):
                        scene_fixture.serve("test-port", Path("test-profile"))
                    if failure != "advertise":
                        gatt.get_attributes.assert_called_once()
                        resources.gap.stop_advertising.assert_called_once()
                    gatt.add_service.assert_not_called()
                    gatt.reset_server.assert_not_called()
                self.assertEqual(
                    events[-3:], ["session-close", "serial-close", "release"]
                )

    def test_sessionless_rollback_needs_acknowledged_add_on_unshared_database(
        self,
    ) -> None:
        for failure, message, resets in (
            ("add", "add", 0),
            ("initialize", "failed to initialize", 1),
            ("shared", "failed to initialize", 0),
            # An acknowledged START without the matching inventory no longer proves ownership.
            ("post-start", "expected only the new primary service", 0),
            ("advertise", "advertise", 1),
        ):
            with self.subTest(failure=failure):
                events: list[str] = []
                with self.sessionless_resources(events) as resources:
                    gatt = resources.gatt
                    if failure == "post-start":
                        gatt.get_attributes.return_value = ()
                    elif failure == "advertise":
                        resident = gatt.get_attributes.return_value
                        gatt.get_attributes.return_value = ()
                        gatt.start_server.side_effect = partial(
                            setattr, gatt.get_attributes, "return_value", resident
                        )
                        resources.gap.start_advertising.side_effect = BtpCommandError(
                            "advertise"
                        )
                    else:
                        gatt.get_attributes.return_value = (
                            GattAttribute(1, 1, "2800"),
                        )
                        gatt.get_attribute_value.side_effect = None
                        gatt.get_attribute_value.return_value = GattAttributeValue(
                            0, b"\x0f\x18" if failure == "shared" else b"\x00\x18"
                        )
                        if failure == "add":
                            gatt.add_service.side_effect = BtpCommandError("add")
                        else:
                            gatt.set_value.side_effect = BtpCommandError("initialize")
                    with self.assertRaisesRegex(
                        (ProfileError, BtpCommandError), message
                    ):
                        scene_fixture.serve("test-port", Path("test-profile"))
                    gatt.add_service.assert_called_once()
                    self.assertEqual(gatt.reset_server.call_count, resets)
                self.assertEqual(
                    events[-3:], ["session-close", "serial-close", "release"]
                )

    def test_stop_holds_lease_through_cleanup_and_releases_once(self) -> None:
        events: list[str] = []
        with self.sessionless_resources(events) as resources:
            fixture = direct_fixture.DirectFixture("test-port", Path("test-profile"))
            fixture.start()
            self.assertNotIn("release", events)
            with patch.object(
                fixture._peers,
                "disconnect_all",
                side_effect=lambda: resources.step("disconnect"),
            ):
                fixture.stop()
                fixture.stop()
            self.assertEqual(
                events[-6:],
                [
                    "disconnect",
                    "advertising-stop",
                    "reset",
                    "session-close",
                    "serial-close",
                    "release",
                ],
            )
            resources.port_lease.assert_called_once_with(
                "test-port", purpose="nrfix direct BTP fixture", lease=None
            )
            resources.session.close.assert_called_once_with()
            resources.serial.close.assert_called_once_with()
            self.assertEqual(events.count("release"), 1)

    def test_stop_failures_still_close_and_release_once(self) -> None:
        for failure in (
            "disconnect",
            "advertising-stop",
            "reset",
            "session-close",
            "serial-close",
        ):
            with self.subTest(failure=failure):
                events: list[str] = []
                with self.sessionless_resources(events, (failure,)) as resources:
                    fixture = direct_fixture.DirectFixture(
                        "test-port", Path("test-profile")
                    )
                    with patch.object(resources.gap, "stop_advertising"):
                        fixture.start()
                    with patch.object(
                        fixture._peers,
                        "disconnect_all",
                        side_effect=lambda: resources.step("disconnect"),
                    ):
                        with self.assertRaisesRegex(RuntimeError, f"failed {failure}"):
                            fixture.stop()
                        fixture.stop()
                    resources.session.close.assert_called_once_with()
                    resources.serial.close.assert_called_once_with()
                self.assertEqual(
                    events[-3:], ["session-close", "serial-close", "release"]
                )
                self.assertEqual(events.count("release"), 1)

    def test_serve_start_failure_uses_fixture_lease_and_cleanup(self) -> None:
        events: list[str] = []
        with (
            fixture_resources(events) as resources,
            patch.object(
                direct_fixture.DirectFixture,
                "start",
                side_effect=RuntimeError("start failed"),
            ),
            patch.object(PeerTracker, "disconnect_all"),
            self.assertRaisesRegex(RuntimeError, "start failed"),
        ):
            scene_fixture.serve("test-port", Path("test-profile"))
        resources.port_lease.assert_called_once()
        resources.open_serial.assert_called_once_with("test-port")
        self.assertEqual(events[-3:], ["session-close", "serial-close", "release"])


class DirectFixtureLocalAddressTests(unittest.TestCase):
    def fixture(self, *, started: bool = True) -> direct_fixture.DirectFixture:
        resources = self.enterContext(fixture_resources([]))
        fixture = direct_fixture.DirectFixture("test-port", Path("test-profile"))
        self.addCleanup(fixture.close_resources)
        resources.gap.read_controller_info.return_value = CONTROLLER_INFO.pack(
            bytes.fromhex("665544332211"), 0, 0, bytes(3), bytes(249), bytes(11)
        )
        if started:
            with (
                patch.object(direct_fixture, "NrfDoctor") as doctor,
                patch.object(fixture, "_start_advertising"),
            ):
                doctor.return_value.run.return_value.role_handles = {"updates": 9}
                fixture.start()
        return fixture

    def test_the_address_is_the_controllers_own_static_address(self):
        # BTP carries it little-endian; evidence and a sniffer both want display order.
        self.assertEqual(self.fixture().local_address(), "11:22:33:44:55:66")

    def test_an_inactive_fixture_refuses_to_report_an_address(self):
        with self.assertRaises(RuntimeError):
            self.fixture(started=False).local_address()


class DirectFixtureCycleTests(unittest.TestCase):
    def test_an_adopted_peer_is_refused_by_default(self) -> None:
        # The strict answer: a link that appears during the resume readback contradicts every
        # scene that expects the link to follow its own scan.
        with self.assertRaisesRegex(RuntimeError, "adopted a peer"):
            direct_fixture.require_resume_adoption_allowed(True, expect_adoption=False)

    def test_a_scene_that_states_adoption_is_not_refused(self) -> None:
        # `auto-connect` exists to prove a standing "connect when the peer appears" request,
        # so the peer adopting the resumed advertisement is the expected answer.
        direct_fixture.require_resume_adoption_allowed(True, expect_adoption=True)
        direct_fixture.require_resume_adoption_allowed(False, expect_adoption=False)

    def test_a_next_cycle_proves_absence_before_offering_the_peer_again(self) -> None:
        fixture = object.__new__(direct_fixture.DirectFixture)
        calls: list[tuple[str, float]] = []
        fixture.settle_no_peer = lambda **kwargs: calls.append(
            ("settle", kwargs["deadline"])
        )
        fixture.resume_advertising = lambda **kwargs: calls.append(
            ("resume", kwargs["deadline"])
        )
        fixture.prepare_next_cycle(deadline=12.5)
        self.assertEqual(calls, [("settle", 12.5), ("resume", 12.5)])

    def _connected(
        self, state: EngineFlags, *, transient: bool = False
    ) -> tuple[direct_fixture.DirectFixture, Wire]:
        wire = Wire(Clock(), "")
        fixture = bind_session(
            direct_fixture.DirectFixture,
            _session_plan(),
            wire,
            Mock(),
            {},
            connected=True,
        )
        self.addCleanup(fixture.close_resources)
        self.enterContext(patch.object(time, "monotonic", wire.clock.monotonic))
        self.enterContext(patch.object(time, "sleep", wire.clock.sleep))
        wire.commands.clear()
        # Only the engine flags are scripted. The session supplies the boot, peer,
        # epochs and events, including the disconnect confirmation.
        get_limits = FaultController.get_limits

        def read_limits(controller, **kwargs):
            nonlocal state
            limits = get_limits(controller, **kwargs)
            reply = replace(limits, engine_flags=limits.engine_flags | state)
            if transient:
                state = EngineFlags(0)
            return reply

        self.enterContext(patch.object(FaultController, "get_limits", read_limits))
        return fixture, wire

    def test_drop_waits_for_transient_uart_busy(self) -> None:
        fixture, wire = self._connected(EngineFlags.BUSY, transient=True)
        self.assertEqual(fixture.drop_peer(deadline=wire.clock.now + 0.5), PEER)
        self.assertEqual([f.opcode for f in wire.commands[:2]], [Opcode.GET_LIMITS] * 2)
        self.assertEqual(wire.drops, [PEER])
        self.assertFalse(fixture.observed_peers())

    def test_drop_refuses_same_address_reconnect_while_busy(self) -> None:
        fixture, wire = self._connected(EngineFlags.BUSY, transient=True)
        peer = fixture.single_observed_peer()
        wire.gap(GAP_DEVICE_DISCONNECTED)
        wire.gap(GAP_DEVICE_CONNECTED)
        with self.assertRaisesRegex(RuntimeError, "peer changed"):
            fixture.drop_peer(expected_peer=peer, deadline=wire.clock.now + 0.5)
        self.assertEqual(wire.drops, [])
        self.assertEqual(fixture.single_observed_peer(), peer)

    def test_drop_fails_immediately_on_quarantine(self) -> None:
        fixture, wire = self._connected(EngineFlags.QUARANTINED)
        with self.assertRaisesRegex(FaultWireError, "busy/quarantined"):
            fixture.drop_peer(deadline=wire.clock.now + 0.5)
        self.assertEqual([frame.opcode for frame in wire.commands], [Opcode.GET_LIMITS])
        self.assertEqual(wire.drops, [])

    def test_drop_stops_at_the_deadline_if_busy_persists(self) -> None:
        fixture, wire = self._connected(EngineFlags.BUSY)
        deadline = wire.clock.now + 0.03
        with self.assertRaisesRegex(FaultWireError, "busy/quarantined"):
            fixture.drop_peer(deadline=deadline)
        self.assertGreaterEqual(wire.clock.now, deadline)
        self.assertEqual(wire.drops, [])


if __name__ == "__main__":
    unittest.main()
