"""Offline native A / Zephyr B handoffs and replay with synthetic BTP replies."""

from __future__ import annotations

import hashlib
import json
import tempfile
import time
import unittest
from contextlib import nullcontext
from dataclasses import replace
from pathlib import Path
from unittest.mock import Mock, patch

from nrfix.btp import fault
from nrfix.fixture import session
from nrfix.fixture.attestation import parse_attestation
from nrfix.fixture.direct import AdvertisingCloseReceipt, DirectFixture
from nrfix.testing.fault_emulator import PEER, TARGET, read_receipt

from tools.rf import probe_fixture as probe


class ReferencePeerTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.identity = "jlink:123456"
        contract = probe.PROJECT_ROOT / probe.desktop_session.CONTRACT_TEMPLATE.format(
            slot="b"
        )
        image = json.loads(contract.read_bytes())
        image.pop("fixture_role")
        lease = Mock(identity=self.identity)
        self.fixture = fixture = Mock(spec=DirectFixture)
        fixture.start.return_value = {"read-only": TARGET}
        fixture.command_budget.side_effect = lambda *a, **kw: nullcontext()
        deadline = time.monotonic() + 30
        with (
            patch.object(session, "identity_for_port", return_value=self.identity),
            patch.object(session, "VendorCommands") as vendor,
            patch.object(
                probe.resource_lease, "identity_for_port", return_value=self.identity
            ),
            patch.object(probe, "DirectFixture", return_value=fixture),
        ):
            self.plan = plan = session.prepare_session(
                contract,
                probe.NRF_MULTIFUNCTION_PATH,
                self.root / "b",
                port="offline",
                service_uuid=image["service_uuid"],
            )
            vendor.return_value.read_image_attestation.return_value = parse_attestation(
                image
            )
            session.attest_session(plan, Mock(), lease=lease, port=plan.port)
            self.peer = probe.start_peer(plan, lease, deadline, Mock())
        boot = bytes(range(16))
        value = plan.profile_plan.characteristic_for_role("read-only").initial_value
        ticket = fault.Ticket(
            boot,
            fault.owner_nonce(plan.session_id),
            9,
            2,
            3,
            4,
            fault.Operation.READ,
            TARGET,
        )
        self.arm = fault.ArmedHold(ticket, ticket.operation, TARGET, value, b"", PEER)
        fixture.require_attested_boot.return_value = boot
        fixture.fault_limits.return_value = Mock(
            peer_present=True,
            peer=PEER,
            boot_nonce=boot,
            connection_epoch=2,
            bearer_epoch=3,
            database_epoch=4,
        )
        fixture.arm_read_hold.return_value = self.arm
        self.armed, self.held, self.final = (
            replace(
                read_receipt(ticket, phase, winner),
                before=value,
                after=value,
                callback_result=len(value) if winner is fault.Winner.COMMIT else 0,
            )
            for phase, winner in (
                (fault.Phase.ARMED, fault.Winner.NONE),
                (fault.Phase.HELD, fault.Winner.NONE),
                (fault.Phase.RETIRED, fault.Winner.COMMIT),
            )
        )
        fixture.hold_status.side_effect = [self.armed, self.held, self.held]
        fixture.release_hold.return_value = self.final
        fixture.stop_advertising_and_close.return_value = AdvertisingCloseReceipt(
            plan.session_id, self.identity, boot.hex(), 1 << 10, 0
        )
        self.check_a = Mock()
        self.handoff = probe.ReadHandoffs(
            {"b": self.peer}, self.root, deadline, Mock(), None, check_a=self.check_a
        )

    def verify(self, overlap=True):
        return probe.verify_reference_peer(
            self.root,
            identity=self.identity,
            session_id=self.plan.session_id,
            overlap=overlap,
        )

    def finish(self):
        for action in ("hold-arm", "hold-verify", "hold-release"):
            self.handoff(action)
        self.peer.close(self.root / "b-close.json")

    def test_one_ticket_and_three_checks_replay_without_live_ownership(self):
        self.finish()
        self.assertFalse(self.handoff.expected)
        self.assertEqual(self.check_a.call_count, 3)
        self.fixture.arm_read_hold.assert_called_once()
        for method in (self.fixture.require_hold_held, self.fixture.release_hold):
            method.assert_called_once()
            self.assertIs(method.call_args.args[0], self.arm)
        with patch.object(session, "verify_receipt", side_effect=AssertionError):
            self.assertEqual(self.verify(), self.plan)
        with self.assertRaises(ValueError):
            self.verify(overlap=False)

    def test_wrong_phase_consumes_the_attempt(self):
        for action in ("hold-verify", "hold-arm"):
            with self.assertRaises(RuntimeError):
                self.handoff(action)
        self.check_a.assert_not_called()
        self.fixture.arm_read_hold.assert_not_called()

    def test_existing_evidence_blocks_arm_before_mutation(self):
        (self.root / "hold-arm.json").write_text("{}")
        with self.assertRaises(ValueError):
            self.handoff("hold-arm")
        self.check_a.assert_not_called()
        self.fixture.arm_read_hold.assert_not_called()

    def test_native_failure_prevents_commit_and_retry(self):
        self.check_a.side_effect = [None, None, RuntimeError("lost A")]
        self.handoff("hold-arm")
        self.handoff("hold-verify")
        for _ in range(2):
            with self.assertRaises(RuntimeError):
                self.handoff("hold-release")
        self.assertEqual(self.check_a.call_count, 3)
        self.fixture.release_hold.assert_not_called()

    def test_lost_release_reply_is_never_retried(self):
        self.fixture.release_hold.side_effect = TimeoutError
        with self.assertRaises(TimeoutError):
            self.finish()
        with self.assertRaises(RuntimeError):
            self.handoff("hold-release")
        self.fixture.release_hold.assert_called_once()
        self.assertFalse((self.root / "hold-release.json").exists())

    def test_wrong_provisioned_handle_cannot_authorize_a_read(self):
        self.peer.role_handles = {"read-only": TARGET + 1}
        with self.assertRaises(RuntimeError):
            self.handoff("hold-arm")
        self.fixture.hold_status.assert_not_called()

    def test_foreign_owner_cannot_supply_an_otherwise_matching_arm(self):
        ticket = replace(self.arm.ticket, owner_nonce=b"x" * 16)
        self.fixture.arm_read_hold.return_value = replace(self.arm, ticket=ticket)
        with self.assertRaisesRegex(RuntimeError, "reference ARM"):
            self.handoff("hold-arm")
        self.fixture.hold_status.assert_not_called()

    def test_release_requires_fresh_held_status_for_the_same_ticket(self):
        changed = replace(self.held.ticket, sequence=10)
        self.fixture.hold_status.side_effect = [
            self.armed,
            self.held,
            replace(self.held, ticket=changed),
        ]
        with self.assertRaises(RuntimeError):
            self.finish()
        self.fixture.release_hold.assert_not_called()

    def test_replay_rejects_individually_valid_but_unrelated_evidence(self):
        self.finish()
        for name, field, change in (
            ("hold-arm", "arm", {"target_uuid": "other"}),
            (
                "hold-verify",
                "status",
                fault.status_document(replace(self.held, peer=bytes(7))),
            ),
            (
                "hold-release",
                "firmware",
                fault.status_document(replace(self.final, after=b"x")),
            ),
            ("hold-release", "monotonic", 0.0),
            ("b-close", "boot_nonce", "ff" * 16),
            ("b-close", "current_settings", 1 << 10),
        ):
            with self.subTest(name=name, field=field):
                path = self.root / f"{name}.json"
                original = path.read_bytes()
                doc = json.loads(original)
                doc[field] = doc[field] | change if field == "arm" else change
                path.write_text(json.dumps(doc))
                with self.assertRaises((ValueError, RuntimeError)):
                    self.verify()
                path.write_bytes(original)

    def test_rehashed_profile_cannot_replace_the_reviewed_slot(self):
        self.peer.close(self.root / "b-close.json")
        path = self.plan.profile_path
        changed = path.read_bytes() + b"\n"
        path.unlink()
        path.write_bytes(changed)
        for path in (self.plan.request_path, self.plan.receipt_path):
            doc = json.loads(path.read_bytes())
            doc["profile_sha256"] = hashlib.sha256(changed).hexdigest()
            path.unlink()
            path.write_text(json.dumps(doc))
        with self.assertRaisesRegex(ValueError, "reviewed DK B"):
            self.verify(overlap=False)

    def test_pair_rejects_extra_holds_and_a_foreign_startup(self):
        self.peer.close(self.root / "b-close.json")
        self.assertEqual(self.verify(overlap=False), self.plan)
        extra = self.root / "hold-reject.json"
        extra.write_text("{}")
        with self.assertRaises(ValueError):
            self.verify(overlap=False)
        extra.unlink()
        path = self.plan.receipt_path
        receipt = json.loads(path.read_bytes())
        path.unlink()
        path.write_text(json.dumps(dict(receipt, resource_identity="jlink:654321")))
        with self.assertRaises(session.FixtureSessionError):
            self.verify(overlap=False)
