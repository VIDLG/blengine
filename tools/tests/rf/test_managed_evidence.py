"""Offline native batch verification, with no transport or private run inputs."""

import json
import tempfile
import unittest
import uuid
from contextlib import nullcontext, redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from tools.io.digest import sha256_file
from tools.io.evidence_io import EvidenceError
from tools.rf import managed_evidence as managed
from tools.rf import native_mobile, verify_native_mobile
from tools.tests.support.ios_session_evidence import SESSION_ID, write_json


def _store(path, value):
    write_json(path, value)
    return sha256_file(path)


class ManagedSceneTests(unittest.TestCase):
    def test_intermediate_closes_are_unique_across_reconnect_and_recovery(self):
        scenes = ("auto-connect", "recovery", "recovery-ten")
        index = {
            "platform": "ios",
            "surface": "rn",
            "session_id": SESSION_ID,
            "worker_sha256": "f" * 64,
            "runs": [
                {
                    "scene": name,
                    "run_id": str(uuid.uuid4()),
                    "manifest_sha256": "e" * 64,
                }
                for name in scenes
            ],
        }
        args = SimpleNamespace(source=None, binary=None, image=None, binding=None)
        edges = [(Path(str(n)), f"{n:064x}") for n in range(1, 5)]
        openings = (13, 16, 19)
        closes = [[15, 16], [17, 18, 19], list(range(20, 30))]

        def verified(child, *, session_root, on_probe=None):
            scene = child.directory.parent.name
            i = scenes.index(scene)
            inputs = {
                "scope": native_mobile.MANAGED_SCOPE,
                "surface": "rn",
                "platform": "ios",
                "scene": scene,
                "session_id": SESSION_ID,
                "run_id": child.directory.name,
                "slot": "a",
                "host_gate_status": "pending",
                "status": "passed",
                "opening_snapshot_sha256": f"{openings[i]:064x}",
            }
            plan = SimpleNamespace(reconnect=i == 0, cycles=(None, 3, 10)[i])
            key = "windows" if plan.reconnect else "cycles"
            facts = {
                key: [{"close": {"snapshot_sha256": f"{s:064x}"}} for s in closes[i]]
            }
            if on_probe is not None:
                on_probe(inputs, None, plan, None, facts)
            summary = inputs | {
                "generation": openings[i],
                "closed": (16, 19, 29)[i],
                "snapshot_sha256": f"{closes[i][-1]:064x}",
                "binding_verified": True,
            }
            return summary, inputs, []

        def replay():
            return managed._replay(index, args, Path("batch"), edges)

        with patch.object(native_mobile, "_verified", side_effect=verified):
            self.assertEqual(replay(), (13, 29, f"{29:064x}"))
            # Reuse an earlier opening, an internal close, or a later outer edge.
            for scene, position, reused in (
                (1, 0, 13),
                (2, 8, 15),
                (2, 4, 18),
                (0, 0, 29),
            ):
                with self.subTest(scene=scenes[scene], position=position):
                    original = closes[scene][position]
                    closes[scene][position] = reused
                    with self.assertRaisesRegex(EvidenceError, "reused snapshot"):
                        replay()
                    closes[scene][position] = original


class ManagedSequenceTests(unittest.TestCase):
    def setUp(self):
        base = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.root = base / "sequence"
        self.args = SimpleNamespace(
            directory=self.root,
            source=base / "source",
            binary=base / "binary",
            image=base / "image",
            binding=(base / "reference", "f" * 64),
        )
        self.session = self.root / "session" / SESSION_ID
        write_json(
            self.session / "session.json",
            {"session_id": SESSION_ID, "status": "released"},
        )
        (self.session / "candidate.apk").write_bytes(b"synthetic APK")
        self.path = self.root / "index.json"
        self.edges = [self.root / "boundaries" / f"{i:02d}.json" for i in range(3)]
        self.rows = {}
        self.runs = []
        self.index = {
            "scope": managed.SCOPE,
            "status": "passed",
            "host_gate_status": "pending",
            "mode": "sequence",
            "platform": "android",
            "surface": "tauri",
            "session_id": SESSION_ID,
            "session_sha256": managed.session_pin(self.root, SESSION_ID),
            "selection": {"tier": "smoke", "only": "io,scan", "scene": None},
            "worker_sha256": "e" * 64,
            "binding_sha256": self.args.binding[1],
            "runs": self.runs,
            "boundaries": [_store(p, {"edge": i}) for i, p in enumerate(self.edges)],
        }
        for i, scene in enumerate(("scan", "io")):
            run_id = str(uuid.uuid4())
            folder = self.root / scene
            pin = _store(folder / run_id / "manifest.json", {"scene": scene})
            (folder / "console.log").touch()
            self.runs.append({"scene": scene, "run_id": run_id, "manifest_sha256": pin})
            case = {
                "scope": native_mobile.MANAGED_SCOPE,
                "scene": scene,
                "surface": "tauri",
                "platform": "android",
                "host_gate_status": "pending",
            }
            summary = case | {
                "generation": (7, 8)[i],
                "closed": (8, 10)[i],
                "snapshot_sha256": "bc"[i] * 64,
                "binding_verified": True,
            }
            inputs = case | {
                "run_id": run_id,
                "session_id": SESSION_ID,
                "status": "passed",
                "device": "private-phone",
                "app_id": "private-app",
                "apk_sha256": sha256_file(self.session / "candidate.apk"),
                "slot": "a",
                "sdk": {"version": "test"},
                "host_manifest_sha256": "1" * 64,
                "candidate_manifest_sha256": "2" * 64,
                "native_sha256": "3" * 64,
                "image_sha256": "4" * 64,
                "profile_sha256": "5" * 64,
                "profile_bin_sha256": "6" * 64,
                "opening_snapshot_sha256": "ab"[i] * 64,
                "trace": [scene],
            }
            self.rows[scene] = summary, inputs, [{"ticket_sha256": "78"[i] * 64}]
        self.child = self.enterContext(
            patch.object(native_mobile, "verify_managed_child", side_effect=self.replay)
        )

    def replay(self, args, session_root, *, on_intermediate=None):
        return self.rows[args.directory.parent.name]

    def publish(self):
        self.args.pin = _store(self.path, self.index)

    def test_full_selection_replays_once_in_canonical_order_and_only_shares_one_edge(
        self,
    ):
        (self.root / "progress.jsonl").touch()
        result = managed.validate(self.index, self.args)
        self.assertEqual(
            result,
            {
                "scope": managed.SCOPE,
                "status": "passed",
                "host_gate_status": "pending",
                "mode": "sequence",
                "surface": "tauri",
                "platform": "android",
                "scenes": ["scan", "io"],
                "boundaries": 3,
                "generation": 7,
                "closed": 10,
                "snapshot_sha256": "c" * 64,
                "binding_verified": True,
                "session_released": True,
            },
        )
        for i, call in enumerate(self.child.call_args_list):
            item, root = call.args
            run = self.runs[i]
            self.assertEqual(root, self.root)
            self.assertEqual(item.directory, root / run["scene"] / run["run_id"])
            self.assertEqual(item.pin, run["manifest_sha256"])
            pins = self.index["boundaries"]
            self.assertEqual(
                item.swd,
                (self.edges[i], pins[i], self.edges[i + 1], pins[i + 1], "e" * 64),
            )
            for key in ("source", "binary", "image", "binding"):
                self.assertEqual(getattr(item, key), getattr(self.args, key))
        self.assertEqual(self.child.call_count, 2)
        self.publish()
        self.assertEqual(managed.verify(self.args), result)

    def test_strict_schema_and_selection_cannot_borrow_a_passing_subset(self):
        pins = self.index["boundaries"]
        for change in (
            {"unknown": None},
            {"scope": native_mobile.SCOPE},
            {"status": "failed"},
            {"host_gate_status": "passed"},
            {"mode": "probe"},
            {"mode": "scene"},
            {"platform": "desktop"},
            {"surface": "other"},
            {"session_id": "../other"},
            {"session_sha256": "a" * 64},
            {"binding_sha256": "b" * 64},
            {"worker_sha256": "invalid"},
            {"boundaries": pins[:-1]},
            {"boundaries": [pins[0], pins[1], pins[0]]},
            {"boundaries": [*pins[:-1], {}]},
            {"runs": self.runs[::-1]},
            {"runs": []},
            {"runs": self.runs[:1], "boundaries": pins[:2]},
        ):
            with self.subTest(fields=list(change)), self.assertRaises(EvidenceError):
                managed.validate(self.index | change, self.args)
        for change in (
            {"tier": "other"},
            {"only": None},
            {"only": ""},
            {"only": "io,background"},
            {"only": ["scan", "io"]},
            {"scene": "scan"},
            {"extra": 1},
        ):
            with (
                patch.dict(self.index["selection"], change),
                self.assertRaises(EvidenceError),
            ):
                managed.validate(self.index, self.args)
        for change in (
            {"run_id": SESSION_ID},
            {"run_id": self.runs[0]["run_id"]},
            {"run_id": ".."},
            {"manifest_sha256": 1},
            {"scene": "scan"},
            {"extra": ""},
        ):
            with patch.dict(self.runs[1], change), self.assertRaises(EvidenceError):
                managed.validate(self.index, self.args)
        self.child.assert_not_called()

    def test_child_scope_phone_input_continuity_and_tickets(self):
        summary, inputs, operations = self.rows["io"]
        for field in (
            "scope",
            "platform",
            "surface",
            "scene",
            "device",
            "app_id",
            "apk_sha256",
            "session_id",
            "run_id",
            "slot",
            "host_manifest_sha256",
            "candidate_manifest_sha256",
            "native_sha256",
            "image_sha256",
            "profile_sha256",
            "profile_bin_sha256",
            "sdk",
            "opening_snapshot_sha256",
        ):
            with (
                self.subTest(field=field),
                patch.dict(inputs, {field: "9" * 64}),
                self.assertRaises(EvidenceError),
            ):
                managed.validate(self.index, self.args)
        for change in (
            {"scope": native_mobile.SCOPE},
            {"generation": 9},
            {"closed": 8},
            {"snapshot_sha256": "a" * 64},
            {"binding_verified": False},
        ):
            with patch.dict(summary, change), self.assertRaises(EvidenceError):
                managed.validate(self.index, self.args)
        operations.append({"witness_sha256": self.rows["scan"][2][0]["ticket_sha256"]})
        with self.assertRaises(EvidenceError):
            managed.validate(self.index, self.args)

    def test_session_pin_covers_contents_names_and_empty_directories_without_links(
        self,
    ):
        def pin():
            return managed.session_pin(self.root, SESSION_ID)

        initial = pin()
        folder = self.session / "candidate"
        folder.mkdir()
        self.assertNotEqual(pin(), initial)
        receipt = folder / "log"
        receipt.write_bytes(b"one")
        first = pin()
        receipt.write_bytes(b"two")
        self.assertNotEqual(pin(), first)
        receipt.write_bytes(b"one")
        receipt.rename(folder / "other")
        self.assertNotEqual(pin(), first)
        receipt.symlink_to(folder / "other")
        with self.assertRaises(EvidenceError):
            pin()
        receipt.unlink()
        manifest = self.session / "manifest.json"
        write_json(manifest, {})
        with self.assertRaises(EvidenceError):
            pin()
        manifest.unlink()
        (self.session.parent / "other").mkdir()
        with self.assertRaises(EvidenceError):
            pin()

    def test_unknown_files_scenes_runs_and_symlinks_are_not_diagnostics(self):
        for relative in (
            "failed.json",
            "unexpected",
            "scan/extra",
            "boundaries/03.json",
            "index.json",
        ):
            extra = self.root / relative
            extra.touch()
            with self.subTest(relative=relative), self.assertRaises(EvidenceError):
                managed.validate(self.index, self.args)
            extra.unlink()
        for relative in ("notification", "scan/other", "progress.jsonl"):
            extra = self.root / relative
            extra.mkdir()
            with self.assertRaises(EvidenceError):
                managed.validate(self.index, self.args)
            extra.rmdir()
        console = self.root / "scan/console.log"
        console.unlink()
        with self.assertRaises(EvidenceError):
            managed.validate(self.index, self.args)
        console.symlink_to(self.root / "io/console.log")
        with self.assertRaises(EvidenceError):
            managed.validate(self.index, self.args)
        self.child.assert_not_called()

    def test_direct_validation_cannot_reinterpret_a_published_selection(self):
        self.publish()
        selection = self.index["selection"] | {"only": "scan,io"}
        with self.assertRaises(EvidenceError):
            managed.validate(self.index | {"selection": selection}, self.args)
        self.child.assert_not_called()

    def test_external_index_pin_strict_json_and_drift_after_validation(self):
        self.publish()
        raw = self.path.read_bytes()
        self.path.write_bytes(raw + b"\n")
        with self.assertRaises(EvidenceError):
            managed.verify(self.args)
        self.path.write_bytes(b'{"mode":"sequence",' + raw[1:])
        self.args.pin = sha256_file(self.path)
        with self.assertRaises(EvidenceError):
            managed.verify(self.args)
        self.child.assert_not_called()
        self.publish()
        validate = managed.validate

        def change(index, args):
            result = validate(index, args)
            self.path.write_bytes(raw + b"\n")
            return result

        with (
            patch.object(managed, "validate", side_effect=change),
            self.assertRaises(EvidenceError),
        ):
            managed.verify(self.args)

    def test_replay_cannot_change_a_previous_child_session_or_boundary(self):
        earlier = self.root / "scan" / self.runs[0]["run_id"] / "manifest.json"
        self.publish()
        for path in (earlier, self.edges[0], self.session / "candidate.apk"):

            def change(item, root, target=path, *, on_intermediate=None):
                if item.directory.parent.name == "io":
                    target.write_bytes(b"changed")
                return self.replay(item, root)

            self.child.side_effect = change
            with self.subTest(filename=path.name), self.assertRaises(EvidenceError):
                managed.verify(self.args)

    def test_managed_cli_routing_exclusions_and_redaction(self):
        self.publish()
        argv = [
            "verify",
            str(self.root),
            "--managed",
            "--pin",
            self.args.pin,
            "--source",
            str(self.args.source),
            "--image",
            str(self.args.image),
            "--binary",
            str(self.args.binary),
            "--binding",
            str(self.args.binding[0]),
            self.args.binding[1],
        ]
        with patch.object(verify_native_mobile, "rf_runtime") as runtime:
            for extra in (
                ["--swd", *["x"] * 5],
                ["--index", "x"],
                ["--zephyr", "x"],
                ["--b-source", "x"],
                ["--b-image", "x"],
                ["--b-binding", "x", "y"],
                ["--b-swd", *["x"] * 5],
                ["--managed=true"],
                ["--binding-kind", "auto"],
                ["--binding-kind=rust-idle-v1", "--binding-kind", "rust-idle-v1"],
            ):
                with (
                    patch("sys.argv", argv + extra),
                    redirect_stderr(StringIO()),
                    self.assertRaises(SystemExit) as error,
                ):
                    verify_native_mobile.main()
                self.assertEqual(error.exception.code, 2)
            rust = [token for token in argv if token != "--managed"] + [
                "--binding-kind",
                "rust-idle-v1",
            ]
            for extra in (
                ["--swd", *["x"] * 5],
                ["--index", "file", "--zephyr", "root", "pin"],
                [
                    "--index",
                    "file",
                    "--b-source",
                    "x",
                    "--b-image",
                    "y",
                    "--b-binding",
                    "z",
                    "pin",
                ],
            ):
                with (
                    patch("sys.argv", rust + extra),
                    redirect_stderr(StringIO()),
                    self.assertRaises(SystemExit) as error,
                ):
                    verify_native_mobile.main()
                self.assertEqual(error.exception.code, 2)
            runtime.assert_not_called()
        self.enterContext(patch.object(verify_native_mobile, "rf_runtime", nullcontext))
        for extra, owner, name in (
            (["--managed"], managed, "verify"),
            (["--index", "file"], native_mobile, "verify_matrix"),
        ):
            with (
                patch("sys.argv", rust + extra),
                patch.object(owner, name, return_value={}) as check,
                redirect_stdout(StringIO()),
            ):
                verify_native_mobile.main()
                self.assertEqual(check.call_args.args[0].binding_kind, "rust-idle-v1")
        self.enterContext(patch("sys.argv", argv))
        with redirect_stdout(StringIO()) as output:
            verify_native_mobile.main()
        self.assertEqual(json.loads(output.getvalue())["scenes"], ["scan", "io"])
        self.child.side_effect = ValueError(f"private-phone {SESSION_ID}")
        with self.assertRaises(EvidenceError) as failure:
            managed.verify(self.args)
        with (
            redirect_stdout(StringIO()) as output,
            self.assertRaises(SystemExit) as exit_,
        ):
            verify_native_mobile.main()
        self.assertEqual(output.getvalue(), "")
        for error in (failure.exception, exit_.exception):
            self.assertNotIn(SESSION_ID, str(error))
            self.assertNotIn("private-phone", str(error))
