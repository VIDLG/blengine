"""Offline DK A children under one separately released phone session."""

import hashlib
import json
import tempfile
import time
import unittest
import uuid
from collections import deque
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, Mock, patch

from nrfix.profile import multifunction_profile

from tools.io.digest import sha256_file
from tools.io.evidence_io import EvidenceError, strict_json
from tools.rf import managed_evidence as managed
from tools.rf import native_mobile as mobile
from tools.rf import probe
from tools.rf.evidence import render_gatt_value
from tools.scenes import receipts
from tools.tests.support.ios_session_evidence import (
    SESSION_ID,
    write_ios_release,
    write_json,
)
from tools.tests.support.scene_semantics_harness import (
    _link_facts_ledger,
    _link_facts_projection,
)


def _store(path, value):
    write_json(path, value)
    return sha256_file(path)


def _receipt(plan):
    """Exercise the real merged iOS plan, including the platform refusals and readback."""
    frames = _link_facts_projection(unsupported=True)["facts"]
    frames["initial"]["state"] = "closed"
    reads = {
        name: ";".join(f"{k}={v}" for k, v in frame.items())
        for name, frame in frames.items()
    }
    characteristic = plan._gatt["uuid"]
    value = plan._gatt["write"].encode()
    reads.update(
        {
            "ledger": _link_facts_ledger(unsupported=True),
            "post-refresh-write": f"{characteristic}: wrote {len(value)} bytes (withResponse)",
            "post-refresh-read": f"{characteristic}: {render_gatt_value(value)}",
        }
    )
    service, data = plan._expected_service_data
    company, manufacturer = plan._expected_manufacturer_data
    rows = []
    for index, step in enumerate(plan.document["steps"]):
        op = step["op"]
        observed = {}
        if op == "read":
            observed["text"] = reads[step["as"]]
        elif op == "setText":
            observed.update(typed=step["id"], value=step["text"])
        elif op == "tapUntil":
            observed["scan-latest"] = (
                f'exists label=name="{plan._expected_local_name}"; rssi=-50; '
                f"service=0000{service}-0000-1000-8000-00805f9b34fb: {render_gatt_value(data)}; "
                f"company={company}: {render_gatt_value(manufacturer)}"
            )
        elif op == "waitAny":
            observed["waitAny"] = "1"
        rows.append(
            {"index": index, "op": op, "step": step, "ok": True, "observed": observed}
        )
    return {
        "schema_version": receipts.SCHEMA_VERSION,
        "driver": plan.executor,
        "scene": plan.document["scene"],
        "run_id": plan.document["run_id"],
        "verdict": "passed",
        "failure": None,
        "steps": rows,
        "observations": reads,
    }


class ManagedChildTests(unittest.TestCase):
    def setUp(self):
        self.temp = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.root = self.temp / "sequence"
        self.output = self.root / "one"
        self.output.mkdir(parents=True)
        self.clock = 100.0
        self.enterContext(
            patch.object(time, "monotonic", side_effect=lambda: self.clock)
        )
        self.session = SimpleNamespace(
            session_id=SESSION_ID,
            app_id="dev.test.host",
            phone=Mock(),
            candidate=Mock(),
            deadline=300,
        )
        binary = self.temp / "cli"
        binary.write_bytes(b"synthetic CLI")
        image = self.temp / "image"
        image.mkdir()
        for name in ("image.bin", "image.elf", "profile.bin"):
            (image / name).write_bytes(name.encode())
        frozen = {
            "profile_sha256": sha256_file(
                mobile._PROFILES / "multifunction-rf-v2-a.json"
            ),
            "image_sha256": "1" * 64,
        }
        manifest = frozen | {
            "inputs": {"rustflags": []},
            "bin_sha256": sha256_file(image / "image.bin"),
            "elf_sha256": sha256_file(image / "image.elf"),
            "profile_bin_sha256": sha256_file(image / "profile.bin"),
        }
        pin = _store(image / "manifest.json", manifest)

        def host(args, copied):
            self.assertEqual(args.source, self.temp / "host")
            self.assertEqual(args.pin, "2" * 64)
            (copied / "profile.bin").write_bytes((image / "profile.bin").read_bytes())
            return frozen | {"sdk": {"version": "test"}}

        self.enterContext(patch.object(mobile.native, "_host", side_effect=host))
        self.args = SimpleNamespace(
            output=self.output,
            scene="link-facts",
            snapshot="3" * 64,
            platform="ios",
            surface="rn",
            device="00008110-001234567890ABCD",
            native=(binary, sha256_file(binary)),
            frozen_host=(self.temp / "host", "2" * 64),
            image=(image, pin),
            dk_a_identity="jlink:13",
        )
        self.args.app_tree_sha256 = self.release(self.root)
        self.binding = {
            "resource_identity": "jlink:13",
            "boot": "a" * 32,
            "session_id": str(uuid.uuid4()),
        }
        self.reference = self.enterContext(
            patch.object(mobile.native_compare, "verify_reference")
        )
        self.verify = SimpleNamespace(
            directory=self.output,
            source=self.args.frozen_host[0],
            binary=binary,
            image=image,
            binding=(self.temp / "reference", "4" * 64),
            swd=self.script_close(manifest, pin),
        )
        self.reference_close(13)
        staged = self.temp / "stage"
        staged.mkdir()
        self.a, _ = mobile._peers(
            staged, self.args.native, (self.args.frozen_host, self.args.image, "d" * 64)
        )
        self.a.board = SimpleNamespace(port="fake", probe_serial="13")
        self.profile = multifunction_profile("a")
        self.inputs = self.a.inputs | {
            "scope": mobile.MANAGED_SCOPE,
            "opening_snapshot_sha256": self.args.snapshot,
            "platform": "ios",
            "surface": "rn",
            "scene": self.args.scene,
            "session_id": SESSION_ID,
            "app_id": self.session.app_id,
            "device": self.args.device,
            "run_id": str(uuid.uuid4()),
            "host_gate_status": "pending",
            "app_tree_sha256": self.args.app_tree_sha256,
        }
        self.guard, self.checkpoint = Mock(), Mock()
        self.spawn = self.enterContext(
            patch.object(mobile.native.subprocess, "Popen", return_value=self.child)
        )
        self.enterContext(patch.object(mobile.native.os, "set_blocking"))
        self.send = self.enterContext(patch.object(mobile.native.NativePeer, "_send"))
        self.read = self.enterContext(
            patch.object(mobile.native.NativePeer, "_read", side_effect=self.read_event)
        )
        plan = mobile.MobilePlan(self.inputs, self.profile, self.output)
        self.ios = self.enterContext(
            patch.object(probe.ios_ipc, "run_harness_plan", return_value=_receipt(plan))
        )
        self.android = self.enterContext(
            patch.object(probe.android_ipc, "run_harness_plan")
        )
        self.open_phone = self.enterContext(
            patch.object(probe, "_open", return_value=self.session)
        )
        self.close_phone = self.enterContext(patch.object(probe, "_close"))
        self.bind_phone = self.enterContext(
            patch.object(
                probe, "bind_session", return_value=(self.guard, self.checkpoint)
            )
        )

    def reference_close(self, generation):
        path = self.verify.binding[0] / "close.json"
        pin = _store(path, {"generation": generation})
        self.reference.return_value = ({"close_sha256": pin, "facts": {}}, self.binding)

    def script_close(self, manifest, pin):
        before = {
            "generation": 13,
            "snapshot_sha256": self.args.snapshot,
            "idle": True,
            "observation_enabled": False,
            "records": 0,
            "evictions": 0,
            "disconnects": 6,
            "manifest_sha256": pin,
            **{
                k: manifest[k]
                for k in ("image_sha256", "profile_sha256", "profile_bin_sha256")
            },
        }
        after = before | {
            "generation": 15,
            "disconnects": 7,
            "snapshot_sha256": "5" * 64,
        }
        worker = "f" * 64
        swd = []
        for name, state in (("before", before), ("after", after)):
            binding = hashlib.sha256(
                b"nrfix:gatt:v1\0jlink:13\0"
                + bytes.fromhex(self.binding["boot"])
                + state["generation"].to_bytes(4, "little")
            ).hexdigest()
            path = self.temp / name
            swd.extend(
                [
                    path,
                    _store(
                        path,
                        {
                            "scope": "nrfix-native-dk-v1",
                            "action": "verify",
                            "worker_sha256": worker,
                            "original_bin_sha256": manifest["bin_sha256"],
                            "readback_sha256": manifest["bin_sha256"],
                            "checked_flash_bytes": len(b"image.bin"),
                            "checkpoints": 1,
                            "before_binding_sha256": binding,
                            "after_binding_sha256": binding,
                            "before": state,
                            "after": state,
                        },
                    ),
                ]
            )
        link = {
            "generation": 13,
            "database_epoch": 13,
            "mtu": 23,
            "binding_sha256": strict_json(swd[0].read_bytes())["before_binding_sha256"],
        }
        close = after | {
            "advertising": {
                "opening_generation": 13,
                "opening_snapshot_sha256": self.args.snapshot,
                "requested_ms": 60000,
                "observed_ms": 2000,
                "restarts": 1,
                "connection": link,
            }
        }
        self.child = MagicMock()
        self.child.poll.return_value = None
        self.child.wait.return_value = 0
        self.child.events = [{"event": "connected"}, {"event": "finished"}, close]
        return [*swd, worker]

    def release(self, root):
        path = root / "session" / SESSION_ID
        app = path / "candidate.app"
        app.mkdir(parents=True)
        (app / "Info.plist").write_bytes(b"<plist/>")
        return write_ios_release(path, self.args.device, self.session.app_id)[
            "app_tree_sha256"
        ]

    def read_event(self, deadline):
        if not self.child.events:
            return b""
        return json.dumps(self.child.events.pop(0)).encode() + b"\n"

    def run_child(self, deadline=104):
        return mobile.execute_managed_child(
            self.args,
            self.inputs,
            self.a,
            self.profile,
            self.session,
            self.guard,
            self.checkpoint,
            deadline,
        )

    def seal(self):
        trace, snapshot = self.run_child()
        self.verify.pin = probe._seal(
            self.output, self.inputs | {"status": "passed", "trace": trace}
        )
        return snapshot

    def reseal(self):
        self.verify.pin = _store(
            self.output / "manifest.json", probe.inventory(self.output)
        )

    def replay(self):
        return mobile.verify_managed_child(self.verify, self.root)

    def bundle(self):
        snapshot = self.seal()
        root = self.root
        scene = self.inputs["scene"]
        run_id = self.inputs["run_id"]
        (root / scene).mkdir()
        (root / scene / "console.log").touch()
        self.output.rename(root / scene / run_id)
        before, first, after, last, worker = self.verify.swd
        (root / "boundaries").mkdir()
        before.rename(root / "boundaries/00.json")
        after.rename(root / "boundaries/01.json")
        args = SimpleNamespace(
            directory=root,
            source=self.verify.source,
            binary=self.verify.binary,
            image=self.verify.image,
            binding=self.verify.binding,
        )
        run = {"scene": scene, "run_id": run_id, "manifest_sha256": self.verify.pin}
        index = {
            "scope": "nrfix-native-managed-session-v1",
            "status": "passed",
            "host_gate_status": "pending",
            "mode": "scene",
            "platform": "ios",
            "surface": "rn",
            "session_id": SESSION_ID,
            "session_sha256": managed.session_pin(root, SESSION_ID),
            "selection": {"scene": scene, "tier": None, "only": None},
            "worker_sha256": worker,
            "binding_sha256": args.binding[1],
            "runs": [run],
            "boundaries": [first, last],
        }
        return snapshot, args, index

    def test_real_child_requires_the_pinned_bound_release_and_both_swd_edges(self):
        snapshot, args, index = self.bundle()
        root, scene = self.root, self.inputs["scene"]
        first, last = index["boundaries"]
        (run,) = index["runs"]
        result = managed.validate(index, args)
        self.assertEqual(result["scenes"], [scene])
        self.assertEqual(result["snapshot_sha256"], snapshot)
        self.assertTrue(result["session_released"])
        self.assertFalse((root / "index.json").exists())
        args.pin = _store(root / "index.json", index)
        self.assertEqual(managed.verify(args), result)
        for selection in ({"scene": "io"}, {"tier": "full"}, {"only": scene}):
            with (
                patch.dict(index["selection"], selection),
                self.assertRaises(EvidenceError),
            ):
                args.pin = _store(root / "index.json", index)
                managed.verify(args)
        for change in (
            {"worker_sha256": "7" * 64},
            {"boundaries": [last, first]},
            {"boundaries": [first, "8" * 64]},
            {"runs": [run | {"manifest_sha256": "9" * 64}]},
        ):
            with self.subTest(fields=list(change)), self.assertRaises(EvidenceError):
                args.pin = _store(root / "index.json", index | change)
                managed.verify(args)
        journal = root / "session" / SESSION_ID / "phone.json"
        write_json(journal, strict_json(journal.read_bytes()) | {"status": "failed"})
        index["session_sha256"] = managed.session_pin(root, SESSION_ID)
        args.pin = _store(root / "index.json", index)
        with self.assertRaises(EvidenceError) as failure:
            managed.verify(args)
        self.assertNotIn(SESSION_ID, str(failure.exception))
        self.assertNotIn(self.args.device, str(failure.exception))

    def use_idle_binding(self):
        edge = strict_json(self.verify.swd[0].read_bytes())
        proof = self.binding | {
            "scope": "nrfix-native-idle-binding-v1",
            "inspection": edge["before"],
            "opening_binding_sha256": edge["before_binding_sha256"],
        }
        path = self.temp / "idle.json"
        pin = _store(path, proof)
        path.chmod(0o400)
        for args in (self.args, self.verify):
            args.binding = path, pin
            args.binding_kind = "rust-idle-v1"
        self.inputs.update(
            binding_kind="rust-idle-v1",
            binding_sha256=pin,
            apple_rf_reference_verified=False,
        )

    def test_idle_binding_replays_sealed_session_without_an_apple_reference(self):
        self.use_idle_binding()
        snapshot, args, index = self.bundle()
        args.binding_kind = "rust-idle-v1"
        index.update(
            scope="nrfix-native-managed-session-v2", binding_kind=args.binding_kind
        )
        args.pin = _store(self.root / "index.json", index)
        result = managed.verify(args)
        self.assertEqual(result["snapshot_sha256"], snapshot)
        self.assertEqual(result["binding_kind"], args.binding_kind)
        self.assertIs(result["apple_rf_reference_verified"], False)
        self.assertIs(result["binding_verified"], True)
        for value in self.binding.values():
            self.assertNotIn(value, json.dumps(result))
        with (
            patch.dict(vars(args), binding_kind=None),
            self.assertRaises(EvidenceError),
        ):
            managed.verify(args)
        for change in (
            {"scope": managed.SCOPE},
            {"binding_kind": None},
            {"binding_kind": "candidate_apple"},
            {"binding_sha256": "a" * 64},
            {"apple_rf_reference_verified": True},
        ):
            args.pin = _store(self.root / "index.json", index | change)
            with self.subTest(change=change), self.assertRaises(EvidenceError):
                managed.verify(args)
        legacy = {k: v for k, v in index.items() if k != "binding_kind"} | {
            "scope": managed.SCOPE
        }
        args.pin = _store(self.root / "index.json", legacy)
        with self.assertRaises(EvidenceError):
            managed.verify(args)
        with (
            patch.dict(vars(args), binding_kind=None),
            self.assertRaises(EvidenceError),
        ):
            managed.verify(args)
        self.reference.assert_not_called()

    def test_idle_binding_still_requires_the_current_owner_context_and_both_edges(self):
        self.use_idle_binding()
        self.seal()
        self.replay()
        path = self.output / "a-close.json"
        facts = strict_json(path.read_bytes())
        owner = facts["close"]["advertising"]["connection"]
        for target, change in (
            (owner, {"binding_sha256": "9" * 64}),
            (facts["context"], {"binding_sha256": "9" * 64}),
            (facts["context"], {"binding_kind": "candidate_apple"}),
            (facts["context"], {"session_id": str(uuid.uuid4())}),
        ):
            with patch.dict(target, change), self.assertRaises(EvidenceError):
                write_json(path, facts)
                self.reseal()
                self.replay()
        write_json(path, facts)
        self.reseal()
        for position in (0, 2):
            swd = list(self.verify.swd)
            edge = strict_json(swd[position].read_bytes())
            edge.update(before_binding_sha256="9" * 64, after_binding_sha256="9" * 64)
            swd[position] = self.temp / "tampered"
            swd[position + 1] = _store(swd[position], edge)
            with (
                patch.dict(vars(self.verify), swd=swd),
                self.assertRaises(EvidenceError),
            ):
                self.replay()
        self.reference.assert_not_called()

    def test_old_child_cannot_pose_as_an_idle_bound_run(self):
        self.seal()
        self.use_idle_binding()
        with self.assertRaises(EvidenceError):
            self.replay()
        with self.assertRaises(EvidenceError):
            mobile.verify(self.verify)
        self.reference.assert_not_called()

    def test_real_plan_close_and_offline_binding_use_current_opening_and_outer_phone(
        self,
    ):
        self.assertEqual(mobile.MANAGED_SCOPE, "nrfix-native-managed-scene-v1")
        snapshot = self.seal()
        self.open_phone.assert_not_called()
        self.bind_phone.assert_not_called()
        self.bind_phone.assert_not_called()
        self.checkpoint.assert_called_once_with(deadline=104)
        self.spawn.assert_called_once()
        self.assertEqual(self.spawn.call_args.args[0][-1], self.args.snapshot)
        self.assertEqual(self.a.inputs["opening_snapshot_sha256"], "d" * 64)
        self.assertNotIn("run_id", self.a.inputs)
        self.assertFalse(self.ios.call_args.kwargs["launch"])
        self.assertEqual(self.ios.call_args.kwargs["timeout"], 4)
        self.send.assert_called_once_with({"op": "finish"}, 104)
        self.assertEqual([c.args[0] for c in self.read.call_args_list], [104] * 4)
        self.child.wait.assert_called_once_with(timeout=4)
        self.assertFalse((self.output / "session").exists())
        close = strict_json((self.output / "a-close.json").read_bytes())
        self.assertEqual(
            close["context"],
            {
                key: self.inputs[key]
                for key in (
                    "scope",
                    "slot",
                    "scene",
                    "run_id",
                    "session_id",
                    "opening_snapshot_sha256",
                )
            },
        )
        summary, inputs, operations = self.replay()
        self.assertEqual(
            inputs["trace"], list(mobile.evidence.SCENES["link-facts"].trace)
        )
        self.assertEqual(summary["scope"], mobile.MANAGED_SCOPE)
        self.assertEqual((summary["generation"], summary["closed"]), (13, 15))
        self.assertEqual(summary["snapshot_sha256"], snapshot)
        self.assertEqual(snapshot, close["close"]["snapshot_sha256"])
        self.assertEqual(operations, [])
        self.assertTrue(summary["binding_verified"])
        self.assertEqual(summary["host_gate_status"], "pending")
        self.assertEqual(self.reference.call_args.args[2], self.verify.binding)
        with (
            patch.dict(self.binding, boot="b" * 32),
            self.assertRaisesRegex(EvidenceError, "physical device"),
        ):
            self.replay()
        with (
            patch.dict(vars(self.verify), swd=[*self.verify.swd[:-1], "1" * 64]),
            self.assertRaises(EvidenceError),
        ):
            self.replay()
        release = self.root / "session" / SESSION_ID / "session.json"
        write_json(release, strict_json(release.read_bytes()) | {"status": "failed"})
        with self.assertRaises(ValueError):
            self.replay()

    def test_one_generation_scan_can_start_at_the_frozen_reference_close(self):
        def check(**options):
            return mobile.native_compare.reference_binding(
                self.inputs, {}, self.verify.binding, completed=(14, []), **options
            )

        self.assertEqual(check(managed_opening=13), self.binding)
        for opening in (12, 14, 15):
            with self.subTest(opening=opening), self.assertRaises(EvidenceError):
                check(managed_opening=opening)
        with self.assertRaisesRegex(EvidenceError, "overlapping generations"):
            check()

    def test_managed_reference_cannot_overlap_or_follow_the_real_window(self):
        self.seal()
        # This scene occupies [13, 15). Even a later reference two generations
        # away from the close cannot attest a managed run.
        for generation in (14, 15, 17):
            self.reference_close(generation)
            with self.subTest(generation=generation), self.assertRaises(EvidenceError):
                self.replay()
        self.reference_close(12)
        self.assertEqual(self.replay()[0]["generation"], 13)

    def test_resealed_close_requires_every_context_field_and_exact_app_receipt(self):
        self.seal()
        path = self.output / "a-close.json"
        facts = strict_json(path.read_bytes())
        context = facts.pop("context")
        for change in (
            None,
            {"scope": mobile.SCOPE},
            {"slot": "b"},
            {"scene": "io"},
            {"run_id": str(uuid.uuid4())},
            {"session_id": str(uuid.uuid4())},
            {"opening_snapshot_sha256": "d" * 64},
            {"extra": True},
        ):
            write_json(
                path, facts if change is None else facts | {"context": context | change}
            )
            self.reseal()
            with self.subTest(change=change), self.assertRaises(EvidenceError):
                self.replay()
        write_json(path, facts | {"context": context})
        receipt = self.output / "receipt.json"
        write_json(
            receipt, strict_json(receipt.read_bytes()) | {"run_id": str(uuid.uuid4())}
        )
        self.reseal()
        with self.assertRaisesRegex(ValueError, "foreign or failed"):
            self.replay()

    def test_managed_scope_is_exclusive_even_with_a_resealed_embedded_session(self):
        self.seal()
        self.release(self.output)
        self.reseal()
        with self.assertRaisesRegex(EvidenceError, "unexpected native probe evidence"):
            self.replay()
        with self.assertRaisesRegex(EvidenceError, "foreign probe"):
            mobile.verify(self.verify)
        self.assertNotIn(mobile.MANAGED_SCOPE, mobile.MATRICES)
        for matrix in mobile.MATRICES:
            with self.subTest(matrix=matrix), self.assertRaises(EvidenceError):
                mobile._verified(self.verify, matrix_scope=matrix)

    def test_standalone_probe_still_replays_without_context_or_managed_summary(self):
        self.release(self.output)
        self.inputs["scope"] = mobile.SCOPE

        def admit(a, identity):
            self.assertEqual(identity, self.args.dk_a_identity)
            a.board = self.a.board
            return self.profile

        with patch.object(mobile, "_admit", side_effect=admit):
            trace, snapshots = mobile._execute(self.args, self.inputs)
        self.checkpoint.assert_called_once_with()
        self.close_phone.assert_called_once_with(self.session, None)
        self.verify.pin = probe._seal(
            self.output, self.inputs | {"status": "passed", "trace": trace}
        )
        path = self.output / "a-close.json"
        facts = strict_json(path.read_bytes())
        self.assertNotIn("context", facts)
        self.assertEqual(
            snapshots, {"snapshot_sha256": facts["close"]["snapshot_sha256"]}
        )
        self.reference_close(17)
        self.assertNotIn("snapshot_sha256", mobile.verify(self.verify))
        with self.assertRaisesRegex(EvidenceError, "foreign managed scene"):
            self.replay()
        write_json(path, facts | {"context": {"scope": mobile.MANAGED_SCOPE}})
        self.reseal()
        with self.assertRaises(EvidenceError):
            mobile.verify(self.verify)

    def test_failed_checkpoint_retains_close_and_receipt_without_phone_cleanup(self):
        self.checkpoint.side_effect = RuntimeError("lost process")
        with self.assertRaisesRegex(RuntimeError, "lost process"):
            self.run_child()
        self.assertEqual(
            {p.name for p in self.output.iterdir()},
            {"plan.json", "receipt.json", "a-close.json"},
        )
        self.close_phone.assert_not_called()
        self.send.assert_called_once()
        with self.assertRaisesRegex(EvidenceError, "empty"):
            self.run_child()
        self.spawn.assert_called_once()

    def test_late_ipc_retains_receipt_without_another_command_or_retry(self):
        def late(**kwargs):
            self.clock = 104
            return {"verdict": "failed"}

        self.ios.side_effect = late
        with self.assertRaises(TimeoutError):
            self.run_child()
        self.ios.assert_called_once()
        self.assertTrue((self.output / "receipt.json").is_file())
        self.send.assert_not_called()
        self.read.assert_not_called()
        self.checkpoint.assert_not_called()
        self.assertEqual(self.inputs["completed_handoffs"], [])

    def test_incomplete_gatt_keeps_captured_publication_without_reissuing_it(self):
        self.args.scene = self.inputs["scene"] = "notification"
        publication = {"status_sha256": "7" * 64}

        def fail(*, on_handoff, **kwargs):
            on_handoff("publish")
            raise TimeoutError("lost App reply")

        self.ios.side_effect = fail
        with (
            patch.object(
                mobile.native.NativePeer,
                "publish",
                autospec=True,
                side_effect=lambda peer, *_: peer.publications.append(publication),
            ) as publish,
            self.assertRaisesRegex(TimeoutError, "lost App reply"),
        ):
            self.run_child()
        publish.assert_called_once()
        facts = strict_json((self.output / "a-close.json").read_bytes())
        self.assertEqual(facts["context"]["run_id"], self.inputs["run_id"])
        self.assertEqual(facts["publications"], [publication])
        self.assertIsNone(facts["close"])
        self.assertEqual(self.inputs["completed_handoffs"], ["publish"])
        self.send.assert_not_called()

    def test_all_single_scenes_reuse_one_stage_and_apply_their_own_budget(self):
        self.assertEqual(len(mobile.SCENES), 18)
        opening = self.args.snapshot
        self.ios.return_value = {"verdict": "passed"}
        self.enterContext(
            patch.object(
                mobile.MobilePlan, "verify_app", return_value=(["verified"], {})
            )
        )
        for index, scene in enumerate(mobile.SCENES):
            self.args.scene = scene
            self.args.output = self.root / scene
            self.args.output.mkdir()
            self.args.snapshot = opening
            self.inputs.update(
                scene=scene, run_id=str(uuid.uuid4()), opening_snapshot_sha256=opening
            )
            final = {"snapshot_sha256": f"{index + 1:064x}"}
            if scene in probe.NATIVE_RECOVERY:
                adapter, budget = mobile.native_recovery, 160
            elif scene in probe.NATIVE_RECONNECT:
                adapter, budget = mobile.native_reconnect, 145
            elif scene in probe.NATIVE_ADVERTISING:
                adapter, budget = mobile.native_advertising, 60
            else:
                adapter, budget = None, 60
            with self.subTest(scene=scene):
                if adapter is None:
                    facts = {"close": final}
                    with (
                        patch.object(mobile.Handoffs, "finish", return_value=facts),
                        patch.object(mobile, "verify_fixture") as verify,
                    ):
                        result = self.run_child(400)
                    plan, _, row = verify.call_args.args
                    self.assertFalse(plan._fresh_install)
                    self.assertEqual(row["context"]["scene"], scene)
                    self.assertEqual(self.spawn.call_args.args[0][-1], opening)
                else:
                    facts = {"after": final}
                    if adapter is mobile.native_advertising:
                        facts["close"] = final

                    def run(
                        program,
                        board,
                        manifest,
                        inputs,
                        *rest,
                        budget=budget,
                        adapter=adapter,
                        facts=facts,
                    ):
                        self.assertIs(inputs, self.inputs)
                        guard, end, execute = rest[-3:]
                        self.assertEqual(end, self.clock + budget)
                        guard()
                        if adapter is not mobile.native_recovery:
                            private = rest[0]
                            self.assertFalse(private.is_relative_to(self.root))
                            private.mkdir()
                        return execute(Mock()), facts

                    with (
                        patch.object(adapter, "run", side_effect=run) as drive,
                        patch.object(adapter, "validate") as validate,
                    ):
                        result = self.run_child(400)
                    drive.assert_called_once()
                    validate.assert_called_once()
                    self.assertEqual(validate.call_args.args[-1], facts)
                    self.assertNotIn("context", facts)
                self.assertEqual(self.ios.call_args.kwargs["timeout"], budget)
                self.checkpoint.assert_called_with(deadline=self.clock + budget)
                self.assertEqual(result, (["verified"], final["snapshot_sha256"]))
                row = strict_json((self.args.output / "a-close.json").read_bytes())
                self.assertEqual(row["context"]["opening_snapshot_sha256"], opening)
                self.assertEqual(row["context"]["run_id"], self.inputs["run_id"])
                opening = result[1]
        self.assertEqual(self.checkpoint.call_count, 18)
        self.assertEqual(self.a.inputs["opening_snapshot_sha256"], "d" * 64)
        self.assertEqual(self.spawn.call_count, 11)
        self.open_phone.assert_not_called()
        self.close_phone.assert_not_called()

    def android_recovery(self, starts):
        self.args.platform = self.inputs["platform"] = "android"
        self.args.scene = self.inputs["scene"] = "recovery"
        self.args.use_root = True
        self.inputs["apk_sha256"] = self.inputs.pop("app_tree_sha256")
        self.session = Mock(
            spec=probe.android_session.AndroidSceneSession,
            session_id=SESSION_ID,
            app_id=self.inputs["app_id"],
            activity="MainActivity",
            phone=Mock(),
            candidate=Mock(),
            deadline=120,
        )
        key = (self.args.device, self.session.app_id)
        self.enterContext(
            patch.object(probe.android_session, "_ANDROID_SCAN_STARTS", {key: starts})
        )

    def test_scan_pacing_precedes_cli_and_recovery_resume_honors_session_deadline(self):
        starts = deque([70, 90, 91, 92, 93])
        self.android_recovery(starts)
        close = self.child.events[-1]
        close["generation"] = 14
        close["advertising"]["restarts"] = 0
        link = close["advertising"]["connection"]
        self.child.events = [{"event": "connected", "connection": link}, close]

        def wait(seconds):
            self.spawn.assert_not_called()
            self.clock += seconds

        def app(*, on_handoff, timeout, **kwargs):
            self.assertEqual(timeout, 18)
            self.assertEqual(list(starts), [90, 91, 92, 93, 102])
            on_handoff("drop")
            self.child.poll.return_value = 0
            on_handoff("resume")

        self.android.side_effect = app
        with (
            patch.object(time, "sleep", side_effect=wait) as sleep,
            self.assertRaisesRegex(TimeoutError, "scan pacing"),
        ):
            self.run_child(200)
        sleep.assert_called_once_with(2)
        self.android.assert_called_once()
        self.spawn.assert_called_once()
        self.send.assert_called_once_with(
            {"op": "end-link", "binding_sha256": link["binding_sha256"]}, 112
        )
        self.assertEqual(self.inputs["closed_cycles"], 1)
        self.assertEqual(self.inputs["completed_handoffs"], ["drop"])

    def test_android_pacing_cannot_outlive_the_outer_scene_deadline(self):
        self.android_recovery(deque([72, 73, 74, 75, 76]))
        with (
            patch.object(time, "sleep") as sleep,
            self.assertRaisesRegex(TimeoutError, "scan pacing"),
        ):
            self.run_child(104)
        sleep.assert_not_called()
        self.spawn.assert_not_called()
        self.android.assert_not_called()

    def test_deadline_expiring_in_checkpoint_does_not_accept_a_closed_scene(self):
        def late_ipc(**kwargs):
            self.clock = 159
            return self.ios.return_value

        self.ios.side_effect = late_ipc
        self.checkpoint.side_effect = lambda *, deadline: setattr(
            self, "clock", deadline
        )
        with (
            patch.object(mobile, "verify_fixture") as verify,
            self.assertRaises(TimeoutError),
        ):
            self.run_child(400)
        self.checkpoint.assert_called_once_with(deadline=160)
        verify.assert_not_called()
        self.assertTrue((self.output / "a-close.json").is_file())
        self.close_phone.assert_not_called()

    def test_staged_projection_drift_after_ipc_keeps_evidence_and_stops_the_scene(self):
        projection = self.a.manifest.with_name("profile.bin")
        self.checkpoint.side_effect = lambda *, deadline: projection.write_bytes(
            b"changed"
        )
        with self.assertRaisesRegex(EvidenceError, "native inputs changed"):
            self.run_child()
        self.assertTrue((self.output / "a-close.json").is_file())
        self.assertTrue((self.output / "receipt.json").is_file())
        self.spawn.assert_called_once()
        self.close_phone.assert_not_called()

    def test_failed_preconditions_never_open_a_cli(self):
        for change in (
            {"scope": mobile.SCOPE},
            {"slot": "b"},
            {"session_id": str(uuid.uuid4())},
            {"native_sha256": "7" * 64},
            {"opening_snapshot_sha256": "d" * 64},
        ):
            with (
                self.subTest(change=change),
                patch.dict(self.inputs, change),
                self.assertRaises(EvidenceError),
            ):
                self.run_child()
        with self.assertRaises(TimeoutError):
            self.run_child(self.clock)
        self.args.scene = self.inputs["scene"] = "pair"
        with self.assertRaisesRegex(EvidenceError, "unsupported native scene"):
            self.run_child()
        self.args.scene = self.inputs["scene"] = "link-facts"
        self.a.manifest.write_bytes(b"drift")
        with self.assertRaisesRegex(EvidenceError, "native inputs changed"):
            self.run_child()
        self.spawn.assert_not_called()
        self.ios.assert_not_called()
