"""Pinned, offline cross-stack comparisons. All identities and receipts here are synthetic."""

import json
import tempfile
import unittest
import uuid
from contextlib import nullcontext, redirect_stdout
from copy import deepcopy
from io import StringIO
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from nrfix.profile import multifunction_profile

from tools.io.evidence_io import EvidenceError
from tools.rf import evidence, native_mobile, verify_native_mobile
from tools.rf import mobile_compare as comparison
from tools.rf.driver import SCAN_LEDGER
from tools.rf.fault_evidence import ManagedReplay, verify_managed_scene
from tools.rf.receipt import decode_projection
from tools.tests.support.scene_semantics_harness import (
    _frame,
    _ledger,
    _scan_projection,
)


class MobileCompareTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.profile = multifunction_profile("a")

    def _inventory(self):
        for host in comparison.HOSTS:
            for name in (*comparison.SCENES, "session"):
                directory = self.root / host / name / str(uuid.uuid4())
                directory.mkdir(parents=True)
                filename = "session.json" if name == "session" else "manifest.json"
                (directory / filename).write_text("{}")
        return comparison.inventory_only(self.root)

    def test_inventory_only_pins_every_scene_and_session_witness(self):
        result = self._inventory()
        self.assertEqual(result["status"], "inventory_only")
        self.assertEqual(result["manifests"], 108)
        self.assertNotIn("matched", result)
        pin = result["zephyr_fingerprint"]
        (self.root / "console.log").write_text("ignored")
        self.assertEqual(comparison.inventory_only(self.root), result)
        for path in (
            next(self.root.glob("*/scan/*/manifest.json")),
            next(self.root.glob("*/session/*/session.json")),
            next(self.root.glob("*/session/*")) / "phone.json",
        ):
            path.write_text('{"changed":true}')
            with self.assertRaisesRegex(EvidenceError, "fingerprint"):
                comparison.compare(None, self.root, pin)
            if path.name == "phone.json":
                path.unlink()
            else:
                path.write_text("{}")

    def test_missing_duplicate_and_linked_attempts_are_not_selected(self):
        self._inventory()
        parent = self.root / "flutter-ios" / "recovery-ten"
        extra = parent / str(uuid.uuid4())
        extra.mkdir()
        with self.assertRaises(EvidenceError):
            comparison.inventory_only(self.root)
        extra.rmdir()
        original = next(parent.iterdir())
        original.rename(self.root / "flutter-ios" / "extra")
        with self.assertRaises(EvidenceError):
            comparison.inventory_only(self.root)
        (self.root / "flutter-ios" / "extra").rename(original)
        extra.symlink_to(original, target_is_directory=True)
        with self.assertRaises(EvidenceError):
            comparison.inventory_only(self.root)

    def _plans(self, platform="ios", surface="rn", scene="scan"):
        digest = "app_tree_sha256" if platform == "ios" else "apk_sha256"
        inputs = {
            "device": "private-phone",
            "app_id": "test.host",
            digest: "1" * 64,
            "run_id": str(uuid.uuid4()),
            "scene": scene,
            "slot": "a",
            "platform": platform,
            "surface": surface,
            "image_sha256": "2" * 64,
            "sdk": {"version": "test", "sha256": "3" * 64},
            "profile_sha256": "4" * 64,
        }
        binding = {"resource_identity": "private-board", "boot": "candidate"}
        native = native_mobile.MobilePlan(inputs, self.profile, self.root)
        result = {key: inputs[key] for key in ("device", "app_id", digest, "platform")}
        result["fixture_close"] = {
            "boot_nonce": "reference",
            "resource_identity": "private-board",
        }
        plan = SimpleNamespace(
            profile_plan=self.profile,
            contract=SimpleNamespace(service_uuid=self.profile.service_uuid),
            root=self.root / "fixture",
            session_id=str(uuid.uuid4()),
            contract_sha256=comparison.CONTRACT,
            resource_identity="private-board",
            profile_sha256=inputs["profile_sha256"],
        )
        descriptor = evidence.SCENES[scene]
        request = dict(
            result,
            scope=descriptor.scope(platform),
            driver_kind=native.kind,
            activity="Main",
        )
        replay = ManagedReplay(
            descriptor, plan, request, platform == "ios" and scene == "scan"
        )
        return (
            inputs,
            binding,
            native,
            result,
            plan,
            replay,
            {"image_sha256": comparison.IMAGE},
            inputs["sdk"].copy(),
        )

    def test_all_plans_match_with_only_the_first_ios_scan_prompts(self):
        for platform, surface in comparison.HOSTS.values():
            for scene in comparison.SCENES:
                with self.subTest(platform=platform, surface=surface, scene=scene):
                    pair = self._plans(platform, surface, scene)
                    steps = comparison._pair(*pair)
                    count = 4 if platform == "ios" and scene == "scan" else 0
                    self.assertEqual(len(steps), len(pair[2].document["steps"]) + count)

    def test_a_passing_host_cannot_substitute_identity_or_firmware(self):
        pair = self._plans()
        inputs, binding, native, result, plan, replay, installed, sdk = pair
        for obj, change in (
            (result, {"device": "other"}),
            (result, {"app_id": "other.host"}),
            (result, {"app_tree_sha256": "5" * 64}),
            (binding, {"resource_identity": "other"}),
            (binding, {"boot": "reference"}),
            (inputs, {"slot": "b"}),
            (vars(plan), {"contract_sha256": "6" * 64}),
            (installed, {"image_sha256": "7" * 64}),
            (inputs, {"image_sha256": comparison.IMAGE}),
            (sdk, {"sha256": "8" * 64}),
            (vars(plan), {"profile_sha256": "9" * 64}),
            (vars(replay), {"kind": "other"}),
            (vars(replay), {"_fresh_install": False}),
        ):
            with (
                self.subTest(field=next(iter(change))),
                patch.dict(obj, change),
                self.assertRaises(EvidenceError),
            ):
                comparison._pair(*pair)
        with (
            patch.dict(native.document["steps"][1], timeout=999),
            self.assertRaises(ValueError),
        ):
            comparison._pair(*pair)

    def test_nonfault_replay_requires_original_steps_and_consistent_slices(self):
        _, _, _, result, plan, replay, _, _ = self._plans()
        scene = evidence.SCAN_SCENE
        request = dict(result, scope=scene.scope("ios"), driver_kind=replay.kind)
        steps = replay._merged_steps()
        frames = _scan_projection()
        values = {
            key: ";".join(f"{k}={v}" for k, v in frame.items())
            for key, frame in frames.items()
        }
        values["ledger"] = _ledger(*SCAN_LEDGER)
        service, data = self.profile.service_data
        company, payload = self.profile.manufacturer_data
        seen = (
            f'exists label=name="{self.profile.local_name}"; rssi=-45; '
            f"service=0000{service}-0000-1000-8000-00805f9b34fb: {evidence.render_gatt_value(data)}; "
            f"company={company}: {evidence.render_gatt_value(payload)}"
        )
        rows = []
        for index, step in enumerate(steps):
            op = step["op"]
            observed = {}
            if op == "read":
                observed = {"text": values[step["as"]]}
            elif op == "tapUntil":
                observed = {"scan-latest": seen}
            elif op == "setText":
                observed = {"typed": step["id"], "value": step["text"]}
            rows.append(
                {
                    "index": index,
                    "op": op,
                    "ok": True,
                    "observed": observed,
                    "step": deepcopy(step),
                }
            )
        receipt = {
            "schema_version": 1,
            "scene": "scan",
            "driver": replay.executor,
            "run_id": plan.session_id,
            "verdict": "passed",
            "observations": values,
            "steps": rows,
        }
        identity = {
            "schema_version": 1,
            "scope": replay.record_scope,
            "run_id": plan.session_id,
            "device": result["device"],
            "app_id": result["app_id"],
            "plan": "scan",
            "status": "passed",
            "app_tree_sha256": result["app_tree_sha256"],
        }
        merged = identity | {
            "receipt": receipt,
            "projection": decode_projection({"steps": steps}, receipt),
        }
        phase = deepcopy(replay._split_phases(merged)["scan"])
        record = identity | {
            "driver": replay.executor,
            "phases": [
                {
                    "name": "scan",
                    "host": None,
                    "steps": len(steps),
                    "result": "phase-scan.json",
                }
            ],
        }
        docs = {
            "driver/scene-scan.json": merged,
            "driver/record.json": record,
            "driver/plan.json": replay._plan_document(),
            "driver/phase-scan.json": phase,
            "driver/receipt-scan.json": deepcopy(phase["receipt"]),
            "scan/result.json": {
                "observations": list(scene.trace),
                "driver": replay._handoff_document(),
            },
        }
        verify_managed_scene(scene, plan, docs, result, request)
        for obj, change in (
            (rows[0]["step"], {"timeout": 999}),
            (rows[-1], {"ok": False}),
            (receipt, {"run_id": str(uuid.uuid4())}),
            (phase, {"projection": {}}),
            (merged, {"projection": {}}),
            (record, {"peer_hold": {}}),
            (docs["driver/receipt-scan.json"], {"verdict": "failed"}),
        ):
            with patch.dict(obj, change), self.assertRaises(ValueError):
                verify_managed_scene(scene, plan, docs, result, request)

    def test_every_frame_including_intermediate_mtu_is_compared(self):
        case = ("android", "rn", "link-facts")
        native = {
            "frames": {
                "mtu": _frame(mtuWrites="20/20"),
                "mtuAfter": _frame(mtuWrites="244/244"),
                "closed": _frame(),
            },
            "trace": ["closed"],
        }
        zephyr = deepcopy(native)
        self.assertIsNone(comparison._difference(case, native, zephyr))
        zephyr["frames"]["mtuAfter"]["mtuWrites"] = "248/248"
        diff = comparison._difference(case, native, zephyr)
        self.assertEqual(diff["fields"], ["mtuWrites"])
        self.assertEqual(diff["native"], ["20/20", "244/244"])
        self.assertEqual(diff["zephyr"], ["20/20", "248/248"])
        zephyr["frames"]["closed"]["failure"] = "private-detail"
        diff = comparison._difference(case, native, zephyr)
        self.assertIn("failure", diff["fields"])
        self.assertNotIn("private-detail", json.dumps(diff))

    def test_same_trace_cannot_hide_a_changed_branch_value_or_advertisement(self):
        case = ("ios", "flutter", "ccc-disable-reject")
        steps = [
            {"op": "waitAny", "any": [{}, {}]},
            {"op": "read", "id": "notify-latest", "as": "value"},
            {"op": "tapUntil", "until": {"id": "scan-latest"}},
        ]

        def app(branch="1", value="private-value", seen="name=A rssi=-50"):
            receipt = {
                "steps": [
                    {"observed": {"waitAny": branch}},
                    {},
                    {"observed": {"scan-latest": seen}},
                ],
                "observations": {"value": value},
            }
            return comparison._app(case[2], steps, receipt) | {
                "trace": ["notify:probed"]
            }

        self.assertIsNone(
            comparison._difference(case, app(), app(seen="name=A rssi=-60"))
        )
        for changed, field in (
            (app(branch="0"), "branches"),
            (app(value="other"), "values"),
            (app(seen="name=B rssi=-50"), "advertisements"),
        ):
            diff = comparison._difference(case, app(), changed)
            self.assertEqual(diff["fields"], [field])
            self.assertNotIn("private-value", json.dumps(diff))
        with self.assertRaises(EvidenceError):
            app(branch="2")

    def test_only_extra_successful_scan_polls_collapse_and_history_must_overlap(self):
        first = "omitted=0\n1|scan-pull|succeeded|\n2|scan-pull|succeeded|polled"
        history = []
        self.assertEqual(
            comparison._ledger(first, history),
            comparison._ledger(_ledger("scan-pull"), []),
        )
        self.assertEqual(
            len(
                comparison._ledger(
                    first.replace("succeeded|polled", "failed|error"), []
                )
            ),
            2,
        )
        self.assertEqual(
            len(comparison._ledger(_ledger("gatt-write", "gatt-write"), [])), 2
        )
        for bad in (
            "omitted=1\n2|scan-pull|failed|",
            "omitted=3\n4|close|succeeded|",
            "omitted=1\n3|close|succeeded|",
        ):
            with self.assertRaises(EvidenceError):
                comparison._ledger(bad, history)
        self.assertEqual(
            len(
                comparison._ledger(
                    "omitted=1\n2|scan-pull|succeeded|polled\n3|close|succeeded|",
                    history,
                )
            ),
            2,
        )

    def test_reused_cross_stack_session_fails_before_comparison(self):
        pin = "a" * 64
        inputs, binding, plan, *_ = self._plans()
        inputs.update(session_id="probe-session", trace=list(evidence.SCAN_SCENE.trace))
        binding["session_id"] = "reference-session"

        def matrix(_, *, on_probe):
            on_probe(inputs, binding, plan, {}, {})
            return {"scope": comparison.MATRIX, "runs": 1, "hosts": 1}

        for reused in (inputs["run_id"], inputs["session_id"], binding["session_id"]):
            lanes = {("ios", "rn"): (self.root / reused, [])}
            with (
                patch.object(comparison, "_inventory", return_value=(pin, lanes)),
                patch.object(native_mobile, "verify_matrix", side_effect=matrix),
                patch.object(comparison, "_app", return_value={}),
                self.assertRaisesRegex(EvidenceError, "reused"),
            ):
                comparison.compare(None, self.root, pin)

    def test_unpinned_cli_only_inventories(self):
        self._inventory()
        with (
            patch.object(verify_native_mobile, "rf_runtime", nullcontext),
            patch("sys.argv", ["verify", "--zephyr", str(self.root)]),
            patch.object(native_mobile, "verify_matrix") as matrix,
            redirect_stdout(StringIO()) as output,
        ):
            verify_native_mobile.main()
        matrix.assert_not_called()
        result = json.loads(output.getvalue())
        self.assertEqual(result["status"], "inventory_only")
        self.assertEqual(result["host_gate_status"], "pending")
        self.assertNotIn(str(self.root), output.getvalue())

    def test_missing_reference_pin_cannot_downgrade_comparison_to_inventory(self):
        with (
            patch(
                "sys.argv",
                ["verify", "candidate", "--index", "index", "--zephyr", "root"],
            ),
            patch("sys.stderr", StringIO()),
            patch.object(verify_native_mobile, "rf_runtime") as runtime,
            self.assertRaises(SystemExit) as exit_,
        ):
            verify_native_mobile.main()
        self.assertEqual(exit_.exception.code, 2)
        runtime.assert_not_called()

    def test_cli_keeps_raw_errors_private_and_mismatch_exits_nonzero(self):
        argv = [
            "verify",
            "candidate",
            "--index",
            "index",
            "--pin",
            "pin",
            "--source",
            "source",
            "--image",
            "image",
            "--binary",
            "binary",
            "--binding",
            "reference",
            "pin",
            "--zephyr",
            "private-root",
            "pin",
        ]
        self.enterContext(patch.object(verify_native_mobile, "rf_runtime", nullcontext))
        self.enterContext(patch("sys.argv", argv))
        output = self.enterContext(redirect_stdout(StringIO()))
        with (
            patch.object(comparison, "compare", return_value={"status": "different"}),
            self.assertRaises(SystemExit) as exit_,
        ):
            verify_native_mobile.main()
        self.assertEqual(exit_.exception.code, 1)
        self.assertEqual(json.loads(output.getvalue()), {"status": "different"})
        with (
            patch.object(comparison, "compare", side_effect=ValueError("private-root")),
            self.assertRaises(SystemExit) as exit_,
        ):
            verify_native_mobile.main()
        self.assertNotIn("private-root", str(exit_.exception))
