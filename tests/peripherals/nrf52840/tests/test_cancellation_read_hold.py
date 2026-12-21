"""Offline admission and held-read guarantees for the in-process cancellation scene."""

from __future__ import annotations

import os
import tempfile
import time
import unittest
from dataclasses import replace
from pathlib import Path

from nrfix.btp import fault
from nrfix.fixture.contract import (
    MULTIFUNCTION_CAPABILITIES,
    NOTIFICATION_OBSERVATION_CAPABILITY,
)
from nrfix.fixture.session import FixtureSessionError, verify_receipt
from nrfix.testing.fault_emulator import PEER

from tools.rf.peer_hold import PeerHold

from ..support.hold_fixture import ROLE, VALUE_HANDLE, bind
from ..support.session_receipts import fake_attempt


class MultifunctionAdmissionTests(unittest.TestCase):
    def test_multifunction_preflight_requires_ordered_contract_and_caller_needs(
        self,
    ) -> None:
        from nrfix.fixture.contract import FixtureContractError
        from nrfix.fixture.session import require_multifunction

        with tempfile.TemporaryDirectory() as tmp:
            plan = fake_attempt(Path(tmp)).plan
            reviewed = MULTIFUNCTION_CAPABILITIES
            self.assertEqual(plan.contract.capabilities, reviewed)
            for required in ((), reviewed, (NOTIFICATION_OBSERVATION_CAPABILITY,)):
                self.assertIs(
                    require_multifunction(plan, required_capabilities=required), plan
                )
            with self.assertRaisesRegex(
                FixtureContractError, "missing required capabilities: unknown"
            ):
                require_multifunction(plan, required_capabilities=("unknown",))

            invalid = [reviewed[:i] + reviewed[i + 1 :] for i in range(len(reviewed))]
            invalid.extend(
                [
                    (*reviewed, "unknown"),
                    (*reviewed, "notification-tx-observation-v2"),
                    (*reviewed, "notification-tx-observation-v1x"),
                    (*reviewed, NOTIFICATION_OBSERVATION_CAPABILITY),
                    (reviewed[1], reviewed[0], *reviewed[2:]),
                ]
            )
            for capabilities in invalid:
                with (
                    self.subTest(capabilities=capabilities),
                    self.assertRaises(FixtureContractError),
                ):
                    require_multifunction(
                        replace(
                            plan,
                            contract=replace(plan.contract, capabilities=capabilities),
                        )
                    )
            with self.assertRaises(FixtureContractError):
                require_multifunction(None)
            with self.assertRaises(FixtureContractError):
                require_multifunction(
                    replace(
                        plan, contract=replace(plan.contract, fixture_role="normal-rf")
                    )
                )


class CancellationReadHoldTests(unittest.TestCase):
    def setUp(self) -> None:
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.plan = fake_attempt(root).plan
        self.case = bind(root, plan=self.plan)
        self.addCleanup(self.case.fixture.close_resources)
        target = self.plan.profile_plan.characteristic_for_role(ROLE)
        self.hold = PeerHold(
            fixture=self.case.fixture,
            role=ROLE,
            target_uuid=target.uuid,
            operation=fault.Operation.READ,
            guard=self.require_owner,
            deadline=time.monotonic() + 2,
        )

    def require_owner(self) -> None:
        self.case.fixture.require_active_session(self.plan)
        verify_receipt(self.plan, fixture_identity=(os.getpid(), os.getpgid(0)))

    def test_only_the_held_read_can_complete_on_the_original_session(self) -> None:
        self.hold.arm()
        with self.assertRaises(RuntimeError):
            self.hold.release()
        self.assertFalse(self.case.wire.remote_reads)
        self.case.wire.capture_read()
        self.hold.require_held()
        self.hold.release()
        evidence = self.hold.evidence()
        ticket = fault.ticket_from_document(evidence["arm"]["ticket"])
        receipt = fault.status_from_document(evidence["firmware"])
        self.assertEqual(ticket.owner_nonce, fault.owner_nonce(self.plan.session_id))
        self.assertEqual(ticket.handle, VALUE_HANDLE)
        self.assertEqual(receipt.ticket, ticket)
        self.assertEqual(receipt.peer, PEER)
        self.assertTrue(fault.read_completed(receipt))
        self.assertEqual(receipt.outcome, fault.Outcome.NORMAL_NO_COMMIT)
        self.assertEqual(
            self.case.wire.remote_reads,
            [(ticket.sequence, VALUE_HANDLE, receipt.before)],
        )
        with self.assertRaises(RuntimeError):
            self.hold.release()
        self.assertEqual(
            [
                f.opcode
                for f in self.case.wire.commands
                if f.opcode != fault.Opcode.GET_LIMITS
                and f.opcode != fault.Opcode.STATUS
            ],
            [fault.Opcode.ARM_READ, fault.Opcode.RESOLVE],
        )

    def test_foreign_status_cannot_prove_capture_or_authorize_release(self) -> None:
        self.hold.arm()
        self.case.wire.capture_read()
        self.case.wire.fault = "status-drift"
        with self.assertRaises(fault.FaultWireError):
            self.hold.require_held()
        with self.assertRaises(RuntimeError):
            self.hold.release()
        self.assertFalse(self.hold.evidence()["held"])
        self.assertNotIn(
            fault.Opcode.RESOLVE, [f.opcode for f in self.case.wire.commands]
        )

    def test_lost_session_proof_blocks_release_without_losing_arm_evidence(
        self,
    ) -> None:
        self.hold.arm()
        self.case.wire.capture_read()
        self.hold.require_held()
        before = self.hold.evidence()
        self.plan.receipt_path.unlink()
        commands = list(self.case.wire.commands)
        with self.assertRaises(FixtureSessionError):
            self.hold.release()
        self.assertEqual(self.case.wire.commands, commands)
        self.assertEqual(self.hold.evidence(), before)
        self.assertIsNone(before["firmware"])
