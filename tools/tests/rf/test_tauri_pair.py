"""Offline evidence checks for the two managed Dashboard probes."""

import unittest
from unittest.mock import patch

from tools.rf import probe_tauri
from tools.tests.support.dual_probe import pair_receipt


class TauriPairTests(unittest.TestCase):
    def test_each_overlap_handoff_needs_its_own_acknowledgement(self):
        plan = probe_tauri.build_plan("overlap", "run")
        receipt = pair_receipt(plan)
        probe_tauri.verify_pair(plan, receipt)
        rows = [r for r in receipt["steps"] if r["op"] == "handoff"]
        self.assertEqual(len(rows), 3)
        for index, row in enumerate(rows):
            action = row["step"]["action"]
            for case, observed in (
                ("missing", None),
                ("empty", {}),
                ("no action", {"acknowledged": True}),
                ("no ack", {"action": action}),
                ("negative ack", {"action": action, "acknowledged": False}),
                ("integer ack", {"action": action, "acknowledged": 1}),
                ("wrong action", rows[index - 1]["observed"]),
            ):
                with (
                    self.subTest(index=index, case=case),
                    patch.dict(row, observed=observed),
                    self.assertRaises(RuntimeError),
                ):
                    probe_tauri.verify_pair(plan, receipt)

    def test_link_summaries_cannot_replace_or_contradict_the_raw_node(self):
        for probe in ("pair", "overlap"):
            plan = probe_tauri.build_plan(probe, "run")
            receipt = pair_receipt(plan)
            probe_tauri.verify_pair(plan, receipt)
            for row in receipt["steps"]:
                if row["op"] != "read" or row["step"]["id"] != "connection":
                    continue
                raw = row["observed"]
                text = raw["text"]
                for case, observed in (
                    ("missing", None),
                    ("empty", {}),
                    ("not found", raw | {"found": False}),
                    ("boolean count", raw | {"count": True}),
                    ("wrong count", raw | {"count": 2}),
                    ("wrong text", raw | {"text": "other"}),
                    ("wrong node", raw | {"texts": ["other"]}),
                    ("wrong summary", raw | {"texts": ["other"], "text": "other"}),
                    (
                        "duplicate",
                        raw
                        | {
                            "count": 2,
                            "texts": [text, text],
                            "text": f"{text}\n{text}",
                        },
                    ),
                ):
                    with (
                        self.subTest(probe=probe, label=row["step"]["as"], case=case),
                        patch.dict(row, observed=observed),
                        self.assertRaises(RuntimeError),
                    ):
                        probe_tauri.verify_pair(plan, receipt)

    def test_connection_label_can_include_details_after_the_tab_identifier(self):
        plan = probe_tauri.build_plan("pair", "run")
        receipt = pair_receipt(plan)
        seen = receipt["observations"]
        raw = next(
            r["observed"]
            for r in receipt["steps"]
            if r["step"].get("as") == "first_link"
        )
        seen["first_link"] += " rssi -50"
        raw.update(text=seen["first_link"], texts=[seen["first_link"]])
        probe_tauri.verify_pair(plan, receipt)

    def test_tabs_use_joined_text_and_identify_both_links_in_switch_order(self):
        plan = probe_tauri.build_plan("pair", "run")
        receipt = pair_receipt(plan)
        seen = receipt["observations"]
        raw = next(
            r["observed"] for r in receipt["steps"] if r["step"].get("as") == "tabs"
        )
        a, b = raw["texts"]
        with patch.dict(seen, tabs=a), self.assertRaises(RuntimeError):
            probe_tauri.verify_pair(plan, receipt)
        for tabs in ([a], [b, a], [b, b], [a, b, "other"]):
            text = "\n".join(tabs)
            with (
                self.subTest(tabs=tabs),
                patch.dict(raw, texts=tabs, text=text, count=len(tabs)),
                patch.dict(seen, tabs=text),
                self.assertRaises(RuntimeError),
            ):
                probe_tauri.verify_pair(plan, receipt)

    def test_characteristic_selector_requires_one_match_among_all_nodes(self):
        plan = probe_tauri.build_plan("overlap", "run")
        receipt = pair_receipt(plan)
        row = next(
            r for r in receipt["steps"] if r["step"].get("as") == "surviving_value"
        )
        value = receipt["observations"]["surviving_value"]
        raw = row["observed"]
        self.assertNotEqual(raw["text"], value)
        probe_tauri.verify_pair(plan, receipt)
        for change in (
            {"text": value},
            {"count": 1},
            {"texts": [value, value], "text": f"{value}\n{value}"},
        ):
            with patch.dict(raw, change), self.assertRaises(RuntimeError):
                probe_tauri.verify_pair(plan, receipt)
