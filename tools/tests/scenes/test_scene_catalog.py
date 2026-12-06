"""The scene catalog is the single source of truth for cross-lane coverage.

Both lanes are scanned for their real artifacts and compared with the catalog in
`tools/scenes/catalog.py`: nothing may exist outside it, nothing listed may be stale, every scene
present in both lanes must stay in both, and every one-lane scene must state on its own row why
it is intentional or what closes it.
"""

from __future__ import annotations

import unittest
from pathlib import Path

from tools.rf import driver as scene_native
from tools.rf import inproc_driver, sequence
from tools.rf import plans as scene_plans
from tools.scenes import catalog
from tools.scenes.catalog import Scene

ROOT = Path(__file__).resolve().parents[3]
TAURI_SCENES = ROOT / "tests/scenes"

# The same situations the RN schema test uses, so the plan keys are the real set.
SITUATIONS = (
    {},
    {"fresh_install": True, "attach": True},
    {
        "expected_local_name": "BleHubFixture",
        "service_filter": "fff20000-0000-1000-8000-00805f9b34fb",
        "gatt": {
            "uuid": "fff10000-0000-1000-8000-00805f9b34fb",
            "write": "x",
            "write_no_response": "y",
        },
        "subscription": {
            "uuid": "fff20000-0000-1000-8000-00805f9b34fb",
            "mode": "notification",
            "value": "0100",
        },
        "scene": "notification",
        "cycles": 2,
    },
)


def tauri_artifacts() -> set[str]:
    names = {
        catalog.tauri_logical(path.stem) for path in sorted(TAURI_SCENES.glob("*.json"))
    }
    # Tauri mobile drives every managed scene in `sequence.ORDER` through the shared RF harness.
    names |= {catalog.react_native_logical(name) for name in sequence.ORDER}
    return names


def react_native_artifacts() -> set[str]:
    """Every RN scene this lane can run.

    Two sources on purpose: the plan generator (which composes most scenes from arguments) and
    the managed scene list (which owns the repeating ones, `recovery` and `recovery-ten`, whose
    phases are derived rather than generated). Reading only the generator made the catalog blind
    to those two, so the parity report could not show them as a gap.
    """
    keys: set[str] = set(scene_native.PLANNED_SCENES)
    for situation in SITUATIONS:
        keys |= set(scene_plans.plans(**situation))
    return {catalog.react_native_logical(key) for key in keys}


class SceneCatalogTests(unittest.TestCase):
    def test_tauri_artifacts_match_the_catalog(self) -> None:
        self.assertEqual(
            catalog.problems(catalog_lane := "tauri", tauri_artifacts()),
            [],
            catalog_lane,
        )

    def test_react_native_artifacts_match_the_catalog(self) -> None:
        self.assertEqual(catalog.problems("react-native", react_native_artifacts()), [])

    def test_every_shared_scene_is_in_both_lanes(self) -> None:
        implemented = {
            "tauri": tauri_artifacts(),
            "react-native": react_native_artifacts(),
        }
        self.assertEqual(catalog.alignment_problems(implemented), [])

    def test_the_catalog_rows_are_well_formed(self) -> None:
        # No duplicates, no scene that is both intentional and a gap, no note on a shared row,
        # and no one-lane row that forgot to say what it is.
        self.assertEqual(catalog.catalog_problems(), [])

    def test_a_one_lane_scene_without_a_disposition_is_unclassified(self) -> None:
        # The guard that forces a decision: adding one lane's artifact and nothing else is not
        # silently "a gap" or silently fine — it is a catalog defect until the row says why.
        orphan = Scene("orphan", "one lane, no stated disposition", tauri=("orphan",))
        self.assertEqual(catalog.parity(orphan), "unclassified")
        self.assertNotIn(orphan.name, catalog.MUST_ALIGN)
        self.assertNotIn(orphan.name, catalog.INTENTIONAL_LANE_SPECIFIC)
        self.assertNotIn(orphan.name, catalog.PLANNED_GAPS)

    def test_shared_scenes_are_derived_not_authored(self) -> None:
        shared = {scene.name for scene in catalog.SCENES if not catalog.one_lane(scene)}
        self.assertEqual(shared, set(catalog.MUST_ALIGN))
        self.assertFalse(shared & catalog.PLANNED_GAPS)
        self.assertFalse(shared & catalog.INTENTIONAL_LANE_SPECIFIC)

    def test_every_one_lane_scene_has_a_reason_or_a_gap(self) -> None:
        one_lane = {scene.name for scene in catalog.SCENES if catalog.one_lane(scene)}
        self.assertEqual(
            one_lane,
            catalog.INTENTIONAL_LANE_SPECIFIC | catalog.PLANNED_GAPS,
        )
        self.assertFalse(catalog.INTENTIONAL_LANE_SPECIFIC & catalog.PLANNED_GAPS)
        for scene in catalog.SCENES:
            if catalog.one_lane(scene):
                self.assertTrue(
                    bool(scene.reason) != bool(scene.gap),
                    f"{scene.name} must state exactly one of reason/gap",
                )

    def test_the_report_lists_every_group_and_a_summary(self) -> None:
        text = catalog.report()
        self.assertIn("## shared (must align)", text)
        self.assertIn("## lane-specific (intentional)", text)
        self.assertIn("## gaps (planned)", text)
        self.assertIn("## unclassified (catalog defect)", text)
        self.assertIn("write-fault", text)
        self.assertIn("probe", text)
        self.assertIn("summary:", text)

    def test_all_four_mobile_rf_quadrants_align_on_the_same_managed_scenes(
        self,
    ) -> None:
        # Every quadrant executes the exact same 18 managed scenes from `sequence.ORDER`.
        self.assertEqual(len(sequence.ORDER), 18)
        self.assertIn("rn", inproc_driver.IOS_SURFACE_SPECS)
        self.assertIn("tauri", inproc_driver.IOS_SURFACE_SPECS)
        self.assertIn("rn", inproc_driver.ANDROID_SURFACE_SPECS)
        self.assertIn("tauri", inproc_driver.ANDROID_SURFACE_SPECS)
        quadrants = {
            "rn-ios": set(scene_native.PLANNED_SCENES),
            "rn-android": set(scene_native.PLANNED_SCENES),
            "tauri-android": set(scene_native.PLANNED_SCENES),
            "tauri-ios": set(scene_native.PLANNED_SCENES),
        }
        self.assertEqual(
            catalog.managed_rf_quadrant_problems(quadrants, sequence.ORDER), []
        )


if __name__ == "__main__":
    unittest.main()
