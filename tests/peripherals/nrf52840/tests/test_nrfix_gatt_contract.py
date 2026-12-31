"""Replay the reviewed host bytes at the controller's stdio boundary, without a child or DK."""

import json
import unittest
from collections import deque
from pathlib import Path
from unittest.mock import Mock

from tests.peripherals.nrf52840.nrfix_controller import (
    FAULT_OUTCOME_CODE,
    FaultRequest,
    GattOwnerSpec,
    NativeFixtureError,
    NrfixGattController,
    require_clean_close,
)
from tools.io.digest import sha256_file

V1 = Path(__file__).resolve().parents[2] / "contracts" / "nrfix-gatt-v1.ndjson"


class GattContractTests(unittest.TestCase):
    def setUp(self):
        self.assertEqual(
            V1.with_suffix(".ndjson.sha256").read_bytes(),
            f"{sha256_file(V1)}  {V1.name}\n".encode("ascii"),
            "nrfix gatt v1 snapshot drift",
        )
        self.rows = deque(
            (n, line, json.loads(line))
            for n, line in enumerate(V1.read_text(encoding="utf-8").splitlines(), 1)
        )

    def replay(self):
        owner = NrfixGattController(Mock(spec=GattOwnerSpec, seconds=1))
        child = Mock()
        child.poll.return_value = None
        child.wait.return_value = 0
        owner.process = child

        def deliver():
            # Only release the next stdout segment after its command. Preloading it
            # would correctly trigger the controller's stale-reply protection.
            while self.rows:
                _, line, row = self.rows[0]
                if "op" in row and "event" not in row:
                    break
                self.rows.popleft()
                owner._enqueue("stdout", line)
                if "event" not in row:  # closing Inspection, not the next session
                    break

        def write(line):
            n, _, expected = self.rows.popleft()
            self.assertTrue(line.endswith("\n") and line.count("\n") == 1)
            # Compare JSON including boolean vs integer types, ignoring only key order.
            self.assertEqual(
                json.dumps(json.loads(line), sort_keys=True),
                json.dumps(expected, sort_keys=True),
                f"{V1.name}:{n}",
            )
            deliver()
            return len(line)

        child.stdin.write.side_effect = write
        deliver()
        return owner

    def args(self, *omit):
        return {k: v for k, v in self.rows[0][2].items() if k != "op" and k not in omit}

    def test_controller_round_trip(self):
        owner = self.replay()

        def transport_only(op, reply="ack"):
            # These host operations have no Python convenience method.
            cmd = self.rows[0][2]
            self.assertEqual(cmd["op"], op)
            owner._send(cmd)
            event = owner.wait_event(reply)
            if reply == "ack":
                self.assertEqual(event["op"], op)
            return event

        owner.wait_advertising()
        transport_only("ping", "pong")
        owner.renew_lease(**self.args())
        transport_only("configure-link")
        transport_only("configure-security")
        owner.update_advertising(**self.args())
        peer = owner.wait_connected()
        self.assertEqual(owner.generation, peer["generation"])
        self.assertEqual(owner.conn_id, owner.wait_event("link-updated")["conn_id"])

        seq, _ = owner.arm_fault(
            FaultRequest(defer=True, **self.args("conn_id", "seq", "decision"))
        )
        held = owner.wait_fault_held(seq)
        resolution = self.args("conn_id", "seq")
        rejected = owner.resolve_fault(seq, **resolution)
        self.assertEqual(rejected["att_code"], resolution["att_error_code"])
        self.assertEqual(rejected["outcome"], FAULT_OUTCOME_CODE["reject"])
        self.assertEqual(rejected["decision"], "reject")
        committed = owner.fault(
            FaultRequest(**self.args("conn_id", "seq", "att_error_code"))
        )
        self.assertEqual(committed["outcome"], FAULT_OUTCOME_CODE["commit"])
        self.assertEqual(committed["decision"], "commit")
        owner.arm_fault(FaultRequest(**self.args("conn_id", "seq")))
        transport_only("abort-fault")
        cccd = owner.wait_event("cccd-changed")
        self.assertEqual(cccd["handle"], held["handle"])

        publish = self.args("conn_id")
        value = bytes.fromhex(publish.pop("value_hex"))
        owner.publish(value=value, **publish)
        publication = owner.wait_event("publication-progressed")
        burst = transport_only("start-burst", "burst-started")
        self.assertIs(owner.wait_event("burst-progress")["finished"], False)
        self.assertEqual(owner.query_state()["active_burst_id"], burst["burst_id"])
        transport_only("stop-burst")
        self.assertIs(owner.wait_event("burst-progress")["finished"], True)
        mutation = self.args()
        changed = owner.mutate_gatt(**mutation)
        self.assertEqual(changed["service_uuid_hex"], mutation["service_uuid_hex"])
        self.assertEqual(owner.end_link()["conn_id"], peer["conn_id"])
        close = require_clean_close(owner.finish())
        self.assertEqual(held["handle"], close["handles"]["updates_ccc"])
        self.assertEqual(publication["handle"], close["handles"][publish["role"]])

        owner = self.replay()
        owner.wait_advertising()
        owner.wait_event("frame-resynced")
        dirty = owner.finish()
        with self.assertRaisesRegex(NativeFixtureError, "clean idle"):
            require_clean_close(dirty)
        self.assertFalse(self.rows)
