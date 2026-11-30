"""The Tauri consumer's scene plans: shape, names and the dashboard's pinned surface.

A plan is a test asset, not sample data: it may only drive `data-testid` nodes the
dashboard actually declares. Renaming a control in the UI therefore fails here by name,
instead of surfacing as a timeout on a device.
"""

from __future__ import annotations

import json
import re
import unittest
from pathlib import Path
from typing import Any

from tools.scenes import plan_schema

ROOT = Path(__file__).resolve().parents[3]
WORKBENCH = ROOT / "tests/consumers/tauri-bleng"
# The neutral plan store: one JSON plan per capability, driven by every lane.
SCENES = ROOT / "tests/scenes"
DEMO = ROOT / "examples/tauri-quickstart"
UI_SOURCE = ROOT / "frontends/dashboard/src"


def plans() -> list[tuple[Path, dict[str, Any]]]:
    """Every plan in the lane, with the file it came from."""
    return [
        (path, json.loads(path.read_text(encoding="utf-8")))
        for path in sorted(SCENES.glob("*.json"))
    ]


def declared_testids() -> set[str]:
    """The `data-testid` vocabulary the dashboard declares, from its sources."""
    text = "".join(
        path.read_text(encoding="utf-8") for path in sorted(UI_SOURCE.rglob("*.tsx"))
    )
    return set(re.findall(r'data-testid="([^"]+)"', text))


class ScenePlanTests(unittest.TestCase):
    def test_the_store_owns_plans(self) -> None:
        self.assertTrue(plans(), f"no scene plans under {SCENES}")

    def test_no_app_owns_a_second_copy(self) -> None:
        self.assertFalse(
            (DEMO / "scenes").exists(),
            "scene plans belong to tests/scenes; the demo embeds none",
        )
        self.assertFalse(
            (WORKBENCH / "scenes").exists(),
            "the plans are lane-neutral data; a consumer does not keep its own copy",
        )
        self.assertFalse(
            (WORKBENCH / "app").exists(),
            "the workbench is the consumer directory itself, not a nested app/",
        )

    def test_every_plan_names_itself_and_has_steps(self) -> None:
        for path, plan in plans():
            with self.subTest(plan=path.name):
                self.assertEqual(plan.get("scene"), path.stem)
                self.assertTrue(
                    plan.get("steps"), "a plan without steps proves nothing"
                )
                timeout = plan.get("step_timeout_ms")
                if timeout is not None:
                    self.assertIsInstance(timeout, int)
                    self.assertGreater(timeout, 0)

    def test_every_plan_matches_the_shared_schema(self) -> None:
        for path, plan in plans():
            with self.subTest(plan=path.name):
                self.assertEqual(
                    plan_schema.validate_plan(
                        plan, lane=plan_schema.TAURI, source=path.name
                    ),
                    [],
                )

    def test_every_non_radio_plan_runs_on_the_fake_backend(self) -> None:
        """Every fake-lane plan is drivable by every lane.

        `plan_schema.is_fake_lane` is the one naming rule: `tauri::scenes`, `tauri::ios-scenes`
        and the desktop consumer's Playwright runner all select plans with it. Such a plan must
        not pin a real platform — if it waits on `host-platform` at all, the value is `test` —
        or the three drivers would silently attempt it against a fake backend.
        """
        for path, plan in plans():
            if not plan_schema.is_fake_lane(path.stem):
                continue
            with self.subTest(plan=path.name):
                pinned = [
                    step["equals"]
                    for step in plan["steps"]
                    if step.get("op") == "wait"
                    and step.get("id") == "host-platform"
                    and "equals" in step
                ]
                self.assertEqual(pinned, [p for p in pinned if p == "test"])

    def test_a_fake_lane_plan_takes_no_host_action(self) -> None:
        """A `handoff` step writes the fixture's coordination marker.

        The fake backend has no fixture to coordinate, so a fake-lane plan that names one would
        fail on every lane that runs it. The action belongs to the device lanes, whose recipes
        start a fixture and pass `BLENG_SCENE_COORDINATION`.
        """
        for path, plan in plans():
            if not plan_schema.is_fake_lane(path.stem):
                continue
            with self.subTest(plan=path.name):
                actions = [
                    step.get("action")
                    for step in plan["steps"]
                    if step.get("op") == "handoff"
                ]
                self.assertEqual(
                    actions,
                    [],
                    f"{path.name} runs on the in-memory backend but takes host action(s) {actions}",
                )

    def test_a_hardware_plan_names_no_in_memory_peer(self) -> None:
        """The fake backend's vocabulary must not reach a radio lane.

        `FakeAdapter`, `FakePeripheral`, `FakeFlakyPeer`, … are answers of the in-memory backend.
        A `radio-*` / `mobile-radio-*` plan that waits for one of them would either hang on a real
        controller or, worse, pass against a leftover fake run. The hardware lanes are the ones
        whose screenshots and receipts a person reads, so "no `Fake` in a radio plan" is a rule,
        not a convention.
        """
        for path, plan in plans():
            if plan_schema.is_fake_lane(path.stem):
                continue
            with self.subTest(plan=path.name):
                text = json.dumps(plan)
                self.assertNotIn(
                    "Fake",
                    text,
                    f"{path.name} runs against a radio but names an in-memory peer; "
                    "a hardware plan may only assert what the platform reports",
                )

    def test_every_plan_id_is_declared_by_the_dashboard(self) -> None:
        declared = declared_testids()
        self.assertTrue(declared, f"no data-testid found under {UI_SOURCE}")
        for path, plan in plans():
            for index, step in enumerate(plan["steps"]):
                for key in ("id", "within"):
                    name = step.get(key)
                    if name is None:
                        continue
                    with self.subTest(plan=path.name, step=index, key=key):
                        self.assertIn(
                            name,
                            declared,
                            f"{path.name} step {index} drives {name!r} through {key!r}, "
                            "which the dashboard does not declare",
                        )


if __name__ == "__main__":
    unittest.main()
