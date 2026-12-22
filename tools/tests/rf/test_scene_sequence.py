"""Hardware-free tests for the shared RF scene sequence order, tiers, and budgets."""

from __future__ import annotations

import unittest

from tools.rf import sequence
from tools.rf.evidence import SCENES


class OrderTests(unittest.TestCase):
    def test_an_unknown_or_repeated_scene_is_refused(self) -> None:
        for order in (("scan", "nope"), ("scan", "scan")):
            with self.subTest(order=order), self.assertRaises(ValueError):
                sequence.require_order(order)
        self.assertEqual(sequence.require_order(("scan", "io")), ("scan", "io"))


class SceneBudgetTests(unittest.TestCase):
    def test_a_scene_without_a_declared_minimum_leaves_the_caller_in_charge(
        self,
    ) -> None:
        self.assertIsNone(
            sequence.scene_budget(SCENES["scan"], None, preparation_seconds=120)
        )
        self.assertEqual(
            sequence.scene_budget(SCENES["scan"], 480, preparation_seconds=120), 480
        )

    def test_a_repeating_scene_is_raised_to_its_own_declared_floor(self) -> None:
        ten = SCENES["recovery-ten"]
        self.assertEqual(
            sequence.scene_budget(ten, None, preparation_seconds=120),
            ten.min_seconds + 120,
        )
        self.assertEqual(
            sequence.scene_budget(ten, 480, preparation_seconds=120),
            ten.min_seconds + 120,
        )

    def test_a_caller_may_declare_more_than_a_scene_never_less(self) -> None:
        ten = SCENES["recovery-ten"]
        generous = ten.min_seconds + 120 + 600
        self.assertEqual(
            sequence.scene_budget(ten, generous, preparation_seconds=120), generous
        )

    def test_session_budget_covers_full_tier_floors_and_clamps_to_max_total(
        self,
    ) -> None:
        full_order = sequence.select_tier(sequence.ORDER, "full")
        budget = sequence.session_budget(
            full_order, 480.0, preparation_seconds=30.0, max_total=2400.0
        )
        self.assertEqual(budget, 2400.0)
        single = sequence.session_budget(
            ("scan",), 480.0, preparation_seconds=30.0, max_total=2400.0
        )
        self.assertEqual(single, 480.0)
        small_declared = sequence.session_budget(
            ("scan", "io"), 30.0, preparation_seconds=30.0, max_total=2400.0
        )
        self.assertEqual(small_declared, 120.0)
        with self.assertRaises(ValueError):
            sequence.session_budget(
                ("scan", "scan"), 100.0, preparation_seconds=30.0, max_total=2400.0
            )


class OrderVocabularyTests(unittest.TestCase):
    """One declared order for both platforms: a scene cannot be forgotten on one of them."""

    def test_the_shared_order_is_every_managed_scene_once(self) -> None:
        self.assertEqual(set(sequence.ORDER), set(SCENES))
        self.assertEqual(len(sequence.ORDER), len(set(sequence.ORDER)))
        self.assertEqual(len(sequence.select_tier(sequence.ORDER, "smoke")), 5)
        self.assertEqual(
            set(sequence.select_tier(sequence.ORDER, "smoke")),
            {"scan", "io", "notification", "disconnect", "write-reject"},
        )
        self.assertEqual(len(sequence.select_tier(sequence.ORDER, "gate")), 17)
        self.assertEqual(len(sequence.select_tier(sequence.ORDER, "full")), 18)

    def test_quick_is_an_ordered_subset_and_never_the_default(self) -> None:
        quick = sequence.select_tier(sequence.ORDER, "quick")
        self.assertEqual(quick, ("io", "disconnect", "write-reject"))
        self.assertLess(set(quick), set(sequence.select_tier(sequence.ORDER, "smoke")))
        self.assertEqual(sequence.select_tier(sequence.ORDER, None), sequence.ORDER)
        with self.assertRaises(sequence.SceneSequenceError):
            sequence.select_order(quick, "scan")
        with self.assertRaises(sequence.SceneSequenceError):
            sequence.select_order(sequence.ORDER, " , ")
        with self.assertRaises(sequence.SceneSequenceError):
            sequence.select_tier(sequence.ORDER, "bogus")

    def test_the_shared_order_is_the_dependency_order(self) -> None:
        position = {name: index for index, name in enumerate(sequence.ORDER)}
        self.assertLess(position["scan"], position["notification"])
        self.assertLess(position["scan"], position["indication"])
        self.assertLess(position["indication"], position["io"])
        self.assertLess(position["io"], position["link-facts"])
        self.assertLess(position["link-facts"], position["disconnect"])
        self.assertLess(position["disconnect"], position["descriptor-io"])
        self.assertLess(position["descriptor-io"], position["inventory-adopt"])
        self.assertLess(position["inventory-adopt"], position["connect-failure"])
        self.assertLess(position["connect-failure"], position["cancel-connect"])
        self.assertLess(position["cancel-connect"], position["auto-connect"])
        self.assertLess(position["auto-connect"], position["cancellation"])

        for fault in (
            "write-reject",
            "ccc-enable-reject",
            "ccc-disable-reject",
            "recovery",
        ):
            self.assertLess(position["io"], position[fault])
        self.assertLess(position["recovery"], position["recovery-ten"])


if __name__ == "__main__":
    unittest.main()
