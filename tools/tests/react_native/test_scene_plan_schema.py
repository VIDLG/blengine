"""Both lanes' plans validate against the one shared schema.

The plan *bodies* are lane-specific (native accessibility vs DOM), but the envelope, the step
registry and the read-label rule are shared. This test feeds every plan the RN composer emits
through `tools.scenes.plan_schema`, the same validator the Tauri guard uses.
"""

from __future__ import annotations

import unittest

from tools.react_native import scene_plans
from tools.scenes import plan_schema

SERVICE = "fff20000-0000-1000-8000-00805f9b34fb"
CHARACTERISTIC = "fff10000-0000-1000-8000-00805f9b34fb"


def situations() -> list[dict]:
    return [
        {},
        {"fresh_install": True, "attach": True},
        {
            "expected_local_name": "BleHubFixture",
            "service_filter": SERVICE,
            "gatt": {"uuid": CHARACTERISTIC, "write": "x"},
            "subscription": {"uuid": SERVICE, "mode": "notification", "value": "0100"},
            "scene": "notification",
            "cycles": 2,
        },
    ]


class SharedSchemaTests(unittest.TestCase):
    def test_every_generated_rn_plan_matches_the_schema(self) -> None:
        for situation in situations():
            for name, steps in scene_plans.plans(**situation).items():
                with self.subTest(scene=name, situation=sorted(situation)):
                    problems = plan_schema.validate_plan(
                        {"scene": name, "steps": list(steps)},
                        lane=plan_schema.REACT_NATIVE,
                        source=name,
                    )
                    self.assertEqual(problems, [])

    def test_the_shared_ops_are_named_once(self) -> None:
        self.assertEqual(plan_schema.canonical_op("type"), "set_text")
        self.assertEqual(plan_schema.canonical_op("setText"), "set_text")
        self.assertEqual(plan_schema.canonical_op("wait"), "wait")

    def test_a_lane_cannot_borrow_the_other_lanes_steps(self) -> None:
        answer = {"scene": "x", "steps": [{"op": "answerAlert", "rules": []}]}
        self.assertTrue(plan_schema.validate_plan(answer, lane=plan_schema.TAURI))
        dom_type = {"scene": "x", "steps": [{"op": "type", "id": "a", "text": "b"}]}
        self.assertTrue(
            plan_schema.validate_plan(dom_type, lane=plan_schema.REACT_NATIVE)
        )


if __name__ == "__main__":
    unittest.main()
