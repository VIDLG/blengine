"""Mobile dispatch must never turn a state gate or a direct-fixture action into a command."""

import json
import unittest

from tools.platform import handoff_bridge as bridge
from tools.scenes import handoffs


class HandoffBridgeTests(unittest.TestCase):
    def setUp(self) -> None:
        self.events: list[str] = []

    def dispatch(self, action: str, **payload: object) -> bool:
        return bridge.dispatch_handoff_request(
            action=action,
            raw_body=json.dumps(payload),
            on_handoff=lambda name: self.events.append(f"fixture:{name}"),
            on_background=lambda seconds: self.events.append(f"background:{seconds}"),
            on_activate=lambda: self.events.append("activate"),
            post_publish_settle=lambda: self.events.append("settle"),
        )

    def test_mobile_commands_dispatch_to_their_owner(self) -> None:
        for action in bridge.MOBILE_COMMANDS:
            with self.subTest(action=action):
                self.events.clear()
                self.assertEqual(
                    bridge.parse_request_name(action), (action, f"{action}-applied")
                )
                self.assertEqual(
                    bridge.parse_request_name(f"012-{action}.req"),
                    (action, f"012-{action}.ack"),
                )
                self.assertTrue(self.dispatch(action, seconds=2))
                expected = {"background": "background:2.0", "activate": "activate"}.get(
                    action, f"fixture:{action}"
                )
                self.assertEqual(self.events, [expected])

    def test_gates_peer_commands_and_unknown_files_never_get_mobile_acks(self) -> None:
        for action in handoffs.GATES | {"peer-withdraw", "peer-return", "unknown"}:
            with self.subTest(action=action):
                self.assertEqual(bridge.parse_request_name(action), (action, None))
                self.assertEqual(
                    bridge.parse_request_name(f"001-{action}.req"), (action, None)
                )
                self.assertFalse(self.dispatch(action))
        for name in ("001-publish.req.tmp", "publish-applied", "001-publish.ack"):
            self.assertEqual(bridge.parse_request_name(name), (name, None))
            self.assertFalse(self.dispatch(name))
        self.assertEqual(self.events, [])

    def test_background_validates_the_whole_sequence_before_dwell(self) -> None:
        for action in handoffs.GATES | {"peer-withdraw", "unknown", "background"}:
            with self.subTest(action=action), self.assertRaises(ValueError):
                self.dispatch("background", after_dwell=["publish", action])
        self.assertEqual(self.events, [])
        self.assertTrue(
            self.dispatch("background", seconds=15, after_dwell=["publish", "activate"])
        )
        self.assertEqual(
            self.events, ["background:15.0", "fixture:publish", "settle", "activate"]
        )
