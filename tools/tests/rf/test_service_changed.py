"""Offline ownership checks for the Service Changed probe."""

import unittest
import uuid
from collections import deque
from contextlib import nullcontext
from types import SimpleNamespace
from unittest.mock import Mock, call, patch

from nrfix.btp.commands import GAP, GATT
from nrfix.btp.gap import GAP_DEVICE_CONNECTED, GAP_DEVICE_DISCONNECTED, GapCommands
from nrfix.btp.gatt import (
    GattAttribute,
    GattAttributeValue,
    GattCommands,
)
from nrfix.btp.protocol import BtpFrame
from nrfix.btp.session import BtpSession
from nrfix.fixture import service_changed as sc
from nrfix.fixture.direct import DirectFixture
from nrfix.fixture.lifecycle import AttestedOwner
from nrfix.fixture.peers import PeerTracker
from nrfix.profile import multifunction_profile

from tools.rf import probe_service_changed as probe


class ServiceChangeTests(unittest.TestCase):
    def setUp(self):
        session = Mock(spec=BtpSession)
        gap = Mock(spec=GapCommands)
        self.gatt = Mock(spec=GattCommands)
        profile = multifunction_profile("a")
        plan = SimpleNamespace(
            advertising_policy="one-shot",
            session_id=str(uuid.uuid4()),
            profile_plan=profile,
            local_name=profile.local_name,
            service_uuid=profile.service_uuid,
        )
        self.fixture = Mock(
            spec=DirectFixture,
            fixture_session=plan,
            _session=session,
            _gap=gap,
            _gatt=self.gatt,
            _lease=Mock(),
            _lifecycle=Mock(),
            _peers=PeerTracker(session, gap, self.gatt),
        )
        self.fixture._lifecycle.commands.side_effect = lambda *args: nullcontext()
        self.fixture._lifecycle.require_owner.return_value = AttestedOwner(
            plan, session, self.fixture._lease, b"boot"
        )
        self.fixture.require_attested_boot.return_value = b"boot"
        self.events = deque()
        session.pop_event.side_effect = lambda: (
            self.events.popleft() if self.events else None
        )
        session.poll_event.return_value = None
        gap.read_controller_info.return_value = sc.CONTROLLER_INFO.pack(
            bytes(6), 1, 1, bytes(3), bytes(249), bytes(11)
        )
        self.fixture._lifecycle.handles.return_value = {"updates": 9}
        self.fixture.require_ccc_handle.return_value = 10
        self.peer = bytes.fromhex("01010203040506")
        self.limits = SimpleNamespace(
            boot_nonce=b"boot",
            engine_flags=0,
            peer_present=False,
            peer=self.peer,
            connection_epoch=2,
            bearer_epoch=3,
            database_epoch=4,
        )
        self.fault = self.enterContext(patch.object(sc, "FaultController")).return_value
        self.fault.require_idle.return_value = self.limits
        self.fault.get_limits.return_value = self.limits
        self.core = self.enterContext(patch.object(sc, "CoreCommands")).return_value
        self.core.read_supported_commands.return_value = 1 << 30
        self.change = sc.ServiceChange(b"challenge", {})
        self.table = (
            GattAttribute(3, 0, "2a05"),
            GattAttribute(4, 3, "2902"),
            GattAttribute(8, 1, "2803"),
            GattAttribute(9, 1, "fff2"),
            GattAttribute(10, 3, "2902"),
        )
        self.extra = GattAttribute(11, 1, "2800")
        self.gatt.get_attributes.return_value = self.table
        self.values = {
            4: b"\x02\x00",
            9: b"\x00",
            10: b"\x00\x00",
            11: uuid.UUID(sc.TEST_SERVICE).bytes[::-1],
        }
        self.gatt.get_attribute_value.side_effect = lambda h, **kw: GattAttributeValue(
            0, self.values[h]
        )
        self.gatt.set_value.side_effect = self.values.__setitem__

    def connect(self):
        self.change.preflight(self.fixture)
        self.change.prepare()
        self.limits.peer_present = True
        self.events.append(BtpFrame(GAP, GAP_DEVICE_CONNECTED, 0, self.peer + bytes(6)))

    def disconnect(self):
        self.limits.peer_present = False
        self.events.append(BtpFrame(GAP, GAP_DEVICE_DISCONNECTED, 0, self.peer))

    def replace_peer(self, previous, current):
        self.events.append(BtpFrame(GAP, GAP_DEVICE_DISCONNECTED, 0, previous))
        self.events.append(BtpFrame(GAP, GAP_DEVICE_CONNECTED, 0, current + bytes(6)))

    def test_gap_before_att_adoption_blocks_challenge(self):
        self.change.preflight(self.fixture)
        self.events.append(BtpFrame(GAP, GAP_DEVICE_CONNECTED, 0, self.peer + bytes(6)))
        with self.assertRaisesRegex(RuntimeError, "no GAP or ATT peer"):
            self.change.prepare()
        self.gatt.set_value.assert_not_called()

    def test_bind_needs_a_gap_event_even_when_att_reports_a_peer(self):
        self.change.preflight(self.fixture)
        self.change.prepare()
        self.limits.peer_present = True
        with self.assertRaisesRegex(RuntimeError, "connected peer"):
            self.change.bind()
        self.assertIsNone(self.change.link)

    def test_cccd_read_preserves_the_exact_limits_peer_on_the_wire(self):
        session = Mock()
        session.request.return_value = SimpleNamespace(
            opcode=29, payload=bytes.fromhex("0002000200")
        )
        self.assertEqual(sc._read(GattCommands(session), 4, self.peer), b"\x02\x00")
        session.request.assert_called_once_with(
            service=GATT, opcode=29, index=0, payload=self.peer + b"\x04\x00"
        )

    def test_change_opcode_uses_explicit_operations_only(self):
        session = Mock()
        session.request.return_value = SimpleNamespace(opcode=30, payload=b"")
        commands = GattCommands(session)
        for add in (True, False):
            commands.change_test_service(add=add)
        self.assertEqual(
            session.request.call_args_list,
            [
                call(service=GATT, opcode=30, index=0, payload=bytes(4) + bytes([op]))
                for op in (1, 0)
            ],
        )

    def test_preexisting_service_is_never_adopted_or_removed(self):
        self.gatt.get_attributes.return_value = (*self.table, self.extra)
        with self.assertRaisesRegex(RuntimeError, "preexisting"):
            self.change.preflight(self.fixture)
        self.change.restore()
        self.gatt.change_test_service.assert_not_called()

    def test_secondary_replacement_does_not_grant_cleanup_authority(self):
        self.add_service()
        self.disconnect()
        self.gatt.get_attributes.return_value = (
            *self.table,
            GattAttribute(11, 1, "2801"),
        )
        with self.assertRaisesRegex(RuntimeError, "primary Zephyr test service"):
            self.change.restore()
        self.gatt.change_test_service.assert_called_once_with(add=True)
        self.assertTrue(self.change.created)

    def test_wrong_peer_or_missing_indications_cannot_change_database(self):
        self.connect()
        self.limits.peer = bytes(7)
        with self.assertRaisesRegex(RuntimeError, "peer differ"):
            self.change.bind()
        self.limits.peer = self.peer
        self.values[4] = bytes(2)
        self.change.bind()
        with (
            patch.object(sc, "time") as clock,
            self.assertRaisesRegex(RuntimeError, "CCCD 0000"),
        ):
            clock.monotonic.side_effect = [0, 4]
            self.change.add()
        self.gatt.get_attribute_value.assert_any_call(
            4, peer_address_type=1, peer_address="010203040506"
        )
        self.disconnect()
        self.change.restore()
        self.gatt.change_test_service.assert_not_called()
        self.assertEqual(self.values[9], b"\x00")

    def test_replacement_owner_cannot_publish_or_restore(self):
        self.connect()
        self.change.bind()
        owner = self.change.owner
        self.fixture._lifecycle.require_owner.return_value = AttestedOwner(
            owner.plan, owner.session, owner.lease, owner.boot_nonce
        )
        with self.assertRaisesRegex(RuntimeError, "owner changed"):
            self.change.add()
        with self.assertRaisesRegex(RuntimeError, "owner changed"):
            self.change.restore()
        self.gatt.change_test_service.assert_not_called()
        self.assertTrue(self.change.marked)
        self.assertEqual(self.values[9], b"challenge")

    def test_boot_drift_before_add_disallows_publication(self):
        self.connect()
        self.change.bind()
        self.limits.boot_nonce = b"new boot"
        with self.assertRaisesRegex(RuntimeError, "boot"):
            self.change.add()
        self.gatt.change_test_service.assert_not_called()

    def test_same_address_with_a_new_epoch_cannot_trigger_add(self):
        self.connect()
        self.change.bind()
        replacement = SimpleNamespace(**vars(self.limits))
        replacement.connection_epoch += 1
        self.fault.get_limits.return_value = replacement
        with self.assertRaisesRegex(RuntimeError, "epochs changed"):
            self.change.add()
        self.gatt.change_test_service.assert_not_called()

    def add_service(self):
        self.connect()
        self.change.bind()

        def mutate(*, add):
            self.gatt.get_attributes.return_value = (
                (*self.table, self.extra) if add else self.table
            )
            self.limits = SimpleNamespace(**vars(self.limits))
            self.limits.database_epoch += 1
            self.fault.get_limits.return_value = self.limits

        self.gatt.change_test_service.side_effect = mutate
        self.change.add()

    def test_recovery_checkpoint_precedes_close_and_follows_the_second_read(self):
        target = self.fixture.fixture_session
        steps = probe.ServiceChanged(target, target.session_id, {}).plan["steps"]
        close = steps.index({"op": "tap", "id": "close-session"})
        self.assertEqual(steps[close - 3]["as"], "recovered")
        self.assertEqual(steps[close - 2]["as"], "rediscovered")
        self.assertEqual(steps[close - 1], probe.handoff_step("publish"))

    def test_recovery_rejects_peer_or_epoch_drift_and_still_restores(self):
        self.add_service()
        for field, value in (
            ("peer", bytes.fromhex("01010203040507")),
            ("connection_epoch", 3),
            ("bearer_epoch", 4),
            ("database_epoch", 6),
        ):
            with self.subTest(field=field):
                current = SimpleNamespace(**vars(self.limits))
                setattr(current, field, value)
                if current.peer != self.peer:
                    self.replace_peer(self.peer, current.peer)
                self.fault.get_limits.return_value = current
                with self.assertRaisesRegex(RuntimeError, "after recovered read"):
                    self.change.confirm_recovery()
                self.assertNotIn("recovered_same_peer", self.change.evidence)
                if current.peer != self.peer:
                    self.replace_peer(current.peer, self.peer)
        self.disconnect()
        self.fault.get_limits.return_value = self.limits
        self.change.restore()
        self.assertTrue(self.change.evidence["restored"])
        self.assertEqual(self.values[9], b"\x00")

    def test_verifier_requires_matching_epochs_and_completed_cleanup(self):
        self.add_service()
        self.change.confirm_recovery()
        facts = self.change.evidence
        with self.assertRaisesRegex(RuntimeError, "cleanup"):
            probe.verify_fixture(facts)
        self.disconnect()
        self.change.restore()
        probe.verify_fixture(facts)
        for key in (
            "connection_epoch",
            "bearer_epoch",
            "database_epoch",
            "added_epoch",
            "recovered_connection_epoch",
            "recovered_bearer_epoch",
            "recovered_database_epoch",
        ):
            for value in (facts[key] + 1, 0, True, None):
                with (
                    self.subTest(key=key, value=value),
                    self.assertRaises(RuntimeError),
                ):
                    probe.verify_fixture({**facts, key: value})
        for key in ("removed", "restored", "recovered_same_peer"):
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                probe.verify_fixture({k: v for k, v in facts.items() if k != key})
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                probe.verify_fixture({**facts, key: False})

    def test_acknowledged_add_is_removed_after_failed_verification(self):
        self.connect()
        self.change.bind()
        self.gatt.get_attributes.side_effect = [self.table, RuntimeError("read failed")]
        with self.assertRaisesRegex(RuntimeError, "read failed"):
            self.change.add()
        self.disconnect()
        self.gatt.get_attributes.side_effect = [(*self.table, self.extra), self.table]
        self.change.restore()
        self.change.restore()
        self.assertEqual(
            self.gatt.change_test_service.call_args_list,
            [call(add=True), call(add=False)],
        )
        self.assertTrue(self.change.evidence["restored"])

    def test_rejected_add_does_not_grant_cleanup_authority(self):
        self.connect()
        self.change.bind()
        self.gatt.change_test_service.side_effect = RuntimeError("rejected")
        with self.assertRaisesRegex(RuntimeError, "rejected"):
            self.change.add()
        self.disconnect()
        self.change.restore()
        self.gatt.change_test_service.assert_called_once_with(add=True)
