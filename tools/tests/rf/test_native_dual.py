"""Offline checks for mixed and all-native dual-link probes."""

import json
import tempfile
import time
import unittest
import uuid
from contextlib import ExitStack, nullcontext, redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, Mock, patch

from nrfix.profile import multifunction_profile

from tools.fixture_runtime import pinned_wheel, runtime_identity
from tools.io.digest import sha256_file
from tools.io.evidence_io import EvidenceError
from tools.rf import candidate_replay, native_mobile, probe, verify_native_mobile
from tools.rf import native_dual as dual
from tools.tests.support.apple_gatt import digest
from tools.tests.support.dual_probe import native_receipt, pair_receipt
from tools.tests.support.ios_session_evidence import (
    SESSION_ID,
    write_ios_release,
    write_json,
)


class NativeDualTests(unittest.TestCase):
    def test_dual_probes_require_two_separate_admissions(self):
        common = [
            "--device",
            "phone",
            "--apk",
            "host.apk",
            "--apk-sha256",
            "a" * 64,
            "--output",
            "result",
            "--authorize-install",
            "--authorize-fixture-start",
            "--authorize-bluetooth-permissions",
            "--use-root",
            "--dk-a-identity",
            "jlink:1",
            "--native",
            "cli",
            "1" * 64,
            "--frozen-host",
            "host",
            "2" * 64,
            "--image",
            "image",
            "3" * 64,
            "--snapshot",
            "4" * 64,
        ]
        second = ["--dk-b-identity", "jlink:2"]
        host = ["--b-frozen-host", "host-b", "5" * 64]
        image = ["--b-image", "build-b", "6" * 64]
        snapshot = ["--b-snapshot", "7" * 64]
        for name in ("native-pair", "native-overlap"):
            argv = [*common, "--probe", name]
            args = probe._arguments("rn", "android", argv + second)
            self.assertEqual(args.scene, name.removeprefix("native-"))
            self.assertIsNone(args.b_image)
            rust = probe._arguments(
                "rn", "android", argv + second + host + image + snapshot
            )
            self.assertEqual(
                (rust.b_frozen_host, rust.b_image, rust.b_snapshot),
                (host[1:], image[1:], snapshot[1]),
            )
            for extra in (
                second + host + image,
                second + host + snapshot,
                second + image + snapshot,
                second + ["--b-snapshot", ""],
                [],
                ["--dk-b-identity", "jlink:1"],
                [*second, "--scene", "io"],
                [*second, "--authorize-revoke-connect"],
            ):
                with (
                    self.subTest(name=name, extra=extra),
                    redirect_stderr(StringIO()),
                    self.assertRaises(SystemExit),
                ):
                    probe._arguments("rn", "android", argv + extra)
        with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
            probe._arguments(
                "rn",
                "android",
                common
                + ["--probe", "native", "--scene", "io"]
                + host
                + image
                + snapshot,
            )

    def test_offline_b_options_must_match_the_verification_mode(self):
        base = [
            "verify",
            "root",
            "--source",
            "a",
            "--image",
            "image",
            "--pin",
            "pin",
            "--binary",
            "cli",
            "--binding",
            "run",
            "pin",
        ]
        second = [
            "--b-source",
            "b",
            "--b-image",
            "image-b",
            "--b-binding",
            "other",
            "pin",
        ]
        index = ["--index", "matrix"]
        swd = ["--swd", "a0", "pin", "a1", "pin", "worker"]
        b_swd = ["--b-swd", "b0", "pin", "b1", "pin", "worker"]
        for extra in (
            index + second[:-3],
            index + second + b_swd,
            swd + second,
            swd + b_swd,
            index + second + ["--zephyr", "ref", "pin"],
        ):
            with (
                self.subTest(extra=extra),
                patch("sys.argv", base + extra),
                patch.object(verify_native_mobile, "rf_runtime") as runtime,
                redirect_stderr(StringIO()),
                self.assertRaises(SystemExit),
            ):
                verify_native_mobile.main()
            runtime.assert_not_called()
        for mode, name in ((index, "verify_matrix"), (swd + b_swd, "verify")):
            with (
                patch("sys.argv", base + mode + second),
                patch.object(verify_native_mobile, "rf_runtime", nullcontext),
                patch.object(native_mobile, name, return_value={}) as verify,
                redirect_stdout(StringIO()),
            ):
                verify_native_mobile.main()
            self.assertEqual(verify.call_args.args[0].b_source, Path("b"))

    def test_distinct_physical_identity_and_sessions(self):
        a = {"resource_identity": "jlink:1", "boot": "01" * 16, "session_id": "a"}
        b = {"resource_identity": "jlink:2", "boot": "02" * 16, "session_id": "b"}
        dual.check_binding({"reference": b}, a)
        for key, value in a.items():
            with self.subTest(key=key), self.assertRaises(EvidenceError):
                dual.check_binding({"reference": b | {key: value}}, a)

    def plan(self, scene, platform="android", surface="rn", scope=dual.SCOPE):
        return dual.DualPlan(
            {
                "scope": scope,
                "scene": scene,
                "platform": platform,
                "surface": surface,
                "run_id": "run",
            },
            multifunction_profile("a"),
            multifunction_profile("b"),
        )

    def test_existing_app_plans_and_receipts_for_both_stacks(self):
        self.assertNotIn("pair", native_mobile.SCENES)
        self.assertEqual(native_mobile.MATRICES[dual.MATRIX], ("pair", "overlap"))
        for surface in probe.HOSTS:
            for platform in ("ios", "android"):
                for scene in ("pair", "overlap"):
                    with self.subTest(surface=surface, platform=platform, scene=scene):
                        plan = self.plan(scene, platform, surface)
                        receipt = (
                            pair_receipt(plan.document)
                            if surface == "tauri"
                            else native_receipt(plan.document, plan.executor)
                        )
                        trace, evidence = plan.verify_app(receipt)
                        self.assertEqual(len(trace), len(plan.document["steps"]))
                        held = scene == "overlap"
                        self.assertEqual(
                            evidence, {"reference_verified": True, "held_read": held}
                        )
                        rust = self.plan(scene, platform, surface, dual.RUST_SCOPE)
                        self.assertEqual(rust.document, plan.document)
                        self.assertEqual(
                            rust.verify_app(receipt),
                            (trace, {"native_b_verified": True, "held_read": held}),
                        )
                        receipt["run_id"] = "other"
                        for candidate in (plan, rust):
                            with self.assertRaises((ValueError, RuntimeError)):
                                candidate.verify_app(receipt)

    def matrix(self, scope):
        cases = [
            {"platform": platform, "surface": surface, "scene": scene}
            for platform in ("android", "ios")
            for surface in probe.HOSTS
            for scene in native_mobile.MATRICES[scope]
        ]
        index = {
            "scope": scope,
            "worker_sha256": "a" * 64,
            "runs": [
                case | {"directory": str(i), "manifest_sha256": f"{i + 100:064x}"}
                for i, case in enumerate(cases)
            ],
            "boundaries": [
                {"file": f"edge-{i}", "sha256": f"{i + 200:064x}"}
                for i in range(len(cases) + 1)
            ],
        }
        return cases, index

    def test_matrix_rejects_reference_replacement_and_session_reuse(self):
        cases, index = self.matrix(dual.MATRIX)
        refs = [
            {"session_id": f"b-{i}", "resource_identity": "jlink:2", "boot": "01" * 16}
            for i in range(len(cases))
        ]

        def probe_result(item):
            i = int(item.directory.name)
            return (
                cases[i] | {"generation": 2 * i + 1, "closed": 2 * i + 3},
                {
                    "app_id": cases[i]["surface"],
                    "device": cases[i]["platform"],
                    "run_id": f"run-{i}",
                    "session_id": f"phone-{i}",
                    "apk_sha256": "a" * 64,
                    "app_tree_sha256": "b" * 64,
                    "reference": refs[i],
                },
                [],
            )

        args = SimpleNamespace(
            directory=Path("matrix"), index=Path("index"), pin="1" * 64
        )
        self.enterContext(
            patch.object(
                native_mobile, "_checked", return_value=json.dumps(index).encode()
            )
        )
        self.enterContext(
            patch.object(native_mobile, "_verified", side_effect=probe_result)
        )
        self.assertTrue(native_mobile.verify_matrix(args)["reference_verified"])
        for change in (
            {"resource_identity": "jlink:3"},
            {"boot": "02" * 16},
            {"session_id": "b-0"},
            {"session_id": "phone-2"},
        ):
            with (
                self.subTest(change=change),
                patch.dict(refs[1], change),
                self.assertRaises(EvidenceError),
            ):
                native_mobile.verify_matrix(args)

    def test_native_matrix_uses_distinct_adjacent_boundaries_and_b_history(self):
        cases, index = self.matrix(dual.RUST_MATRIX)
        self.assertEqual(len(cases), 12)
        index["b_boundaries"] = [
            {"file": f"other-{i}", "sha256": f"{i + 300:064x}"} for i in range(13)
        ]
        args = SimpleNamespace(
            directory=Path("matrix"),
            index=Path("index"),
            pin="1" * 64,
            b_source=Path("b"),
            b_image=Path("image-b"),
            b_binding=("other", "pin"),
        )
        results = [
            case
            | {
                "scope": dual.RUST_SCOPE,
                "generation": 2 * i + 1,
                "closed": 2 * i + 3,
                "b_generation": 2 * i + 13,
                "b_closed": 2 * i + 15,
                "snapshot_sha256": f"{i + 401:064x}",
                "b_snapshot_sha256": f"{i + 501:064x}",
            }
            for i, case in enumerate(cases)
        ]
        history = [{"ticket_sha256": f"{i + 600:064x}"} for i in range(6)]

        def replay(item, *, matrix_scope, on_probe):
            self.assertEqual(matrix_scope, index["scope"])
            i = int(item.directory.name)
            for swd, name in ((item.swd, "boundaries"), (item.b_swd, "b_boundaries")):
                before, after = index[name][i : i + 2]
                self.assertEqual(
                    swd,
                    [
                        args.directory / before["file"],
                        before["sha256"],
                        args.directory / after["file"],
                        after["sha256"],
                        index["worker_sha256"],
                    ],
                )
            return (
                results[i],
                {
                    "device": cases[i]["platform"],
                    "app_id": cases[i]["surface"],
                    "app_tree_sha256": "e" * 64,
                    "apk_sha256": "f" * 64,
                    "run_id": f"run-{i}",
                    "session_id": f"phone-{i}",
                    "opening_snapshot_sha256": f"{i + 400:064x}",
                    "native_b": {"opening_snapshot_sha256": f"{i + 500:064x}"},
                },
                [history[i // 2]] if i % 2 else [],
            )

        self.enterContext(
            patch.object(
                native_mobile,
                "_checked",
                side_effect=lambda *args: json.dumps(index).encode(),
            )
        )
        self.enterContext(patch.object(native_mobile, "_verified", side_effect=replay))
        result = native_mobile.verify_matrix(args)
        self.assertEqual(
            (result["boundaries"], result["b_boundaries"], result["b_closed"]),
            (13, 13, 37),
        )
        self.assertTrue(result["native_b_verified"])
        self.assertTrue(result["close_context_verified"])
        self.assertNotIn("reference_verified", result)
        with patch.dict(index, scope=dual.LEGACY_RUST_MATRIX):
            with self.assertRaises(EvidenceError):
                native_mobile.verify_matrix(args)
            for row in results:
                row["scope"] = dual.LEGACY_RUST_SCOPE
            self.assertFalse(
                native_mobile.verify_matrix(args)["close_context_verified"]
            )
            for row in results:
                row["scope"] = dual.RUST_SCOPE
        for target, change in (
            (results[1], {"scope": dual.LEGACY_RUST_SCOPE}),
            (index, {"b_boundaries": index["b_boundaries"][:-1]}),
            (index, {"scope": dual.MATRIX}),
            (index["b_boundaries"][0], {"file": "edge-0"}),
            (index["b_boundaries"][0], {"sha256": index["boundaries"][0]["sha256"]}),
            (vars(args), {"b_binding": None}),
            (results[2], {"b_generation": 19}),
            (results[1], {"b_snapshot_sha256": results[0]["snapshot_sha256"]}),
            (history[2], history[1]),
        ):
            with (
                self.subTest(change=change),
                patch.dict(target, change),
                self.assertRaises(EvidenceError),
            ):
                native_mobile.verify_matrix(args)

    def test_failed_open_and_missing_handoffs_never_wait_for_connection(self):
        for scene, verdict in (("pair", "failed"), ("overlap", "passed")):
            with self.subTest(scene=scene), ExitStack() as stack:
                plan = self.plan(scene)
                child = Mock()
                child.poll.return_value = None
                stack.enter_context(
                    patch.object(dual.probe_fixture, "start_peer", return_value=Mock())
                )
                stack.enter_context(
                    patch.object(
                        dual.native, "_native", return_value=nullcontext(child)
                    )
                )
                peer = stack.enter_context(
                    patch.object(dual.native, "NativePeer")
                ).return_value
                with self.assertRaises(EvidenceError):
                    dual.run(
                        stack,
                        (Mock(), Mock()),
                        SimpleNamespace(output=Path("run"), snapshot="snapshot"),
                        Mock(),
                        Mock(),
                        Mock(),
                        {"candidate_manifest_sha256": "pin", "run_id": "run"},
                        plan,
                        Mock(),
                        Mock(),
                        time.monotonic() + 1,
                        Mock(return_value={"verdict": verdict}),
                    )
                peer._receive.assert_not_called()
                peer.finish_session.assert_not_called()


def _owner(slot, generation):
    pins = {
        key + "_sha256": digest(f"{slot}-{key}".encode())
        for key in (
            "candidate_manifest",
            "image",
            "profile",
            "profile_bin",
            "opening_snapshot",
        )
    }
    return SimpleNamespace(
        board=SimpleNamespace(
            name=f"dk_{slot}", port=slot, probe_serial=str(generation)
        ),
        program=Path(slot) / "nrfix",
        manifest=Path(slot) / "candidate.json",
        inputs={"slot": slot, "run_id": "run", **pins},
    )


def _child(owner, generation):
    inputs = owner.inputs
    child = MagicMock()
    child.poll.return_value = None
    child.wait.return_value = 0
    child.slot = inputs["slot"]
    child.events = [
        {"event": "connected"},
        {"event": "finished"},
        {
            "generation": generation + 2,
            "disconnects": 7,
            "records": 0,
            "evictions": 0,
            "idle": True,
            "observation_enabled": False,
            "manifest_sha256": inputs["candidate_manifest_sha256"],
            "image_sha256": inputs["image_sha256"],
            "profile_sha256": inputs["profile_sha256"],
            "profile_bin_sha256": inputs["profile_bin_sha256"],
            "snapshot_sha256": digest(child.slot.encode()),
            "advertising": {
                "opening_generation": generation,
                "requested_ms": 60000,
                "observed_ms": 2300,
                "restarts": 1,
                "opening_snapshot_sha256": inputs["opening_snapshot_sha256"],
                "connection": {
                    "generation": generation,
                    "database_epoch": generation,
                    "mtu": 23,
                    "binding_sha256": child.slot * 64,
                },
            },
        },
    ]
    return child


def _store(path, value):
    write_json(path, value)
    return sha256_file(path)


def _artifacts(root, owner, child):
    """Build independent pinned inputs and SWD records from one scripted CLI close."""
    pins = owner.inputs
    slot = pins["slot"]
    host, image, ref = (root / slot / name for name in ("host", "image", "binding"))
    for folder in (host, image, ref):
        folder.mkdir(parents=True)
    profile = candidate_replay._PROFILES / f"multifunction-rf-v2-{slot}.json"
    owner.board.profile = profile
    pins["profile_sha256"] = sha256_file(profile)
    wheel, _, _ = pinned_wheel()
    files = {}
    for name in candidate_replay._PAYLOAD | {
        wheel.name,
        "dk_access.py",
        "candidate_wire.py",
    }:
        raw = b"synthetic"
        if name == wheel.name:
            raw = wheel.read_bytes()
        elif name == "profile.bin":
            raw = bytes.fromhex(pins["profile_sha256"])
        (host / name).write_bytes(raw)
        files[name] = digest(raw)
    pins["profile_bin_sha256"] = files["profile.bin"]
    (image / "profile.bin").write_bytes((host / "profile.bin").read_bytes())
    for name in ("image.bin", "image.elf"):
        (image / name).write_bytes((slot + name).encode())
    manifest = {
        key: pins[key]
        for key in ("image_sha256", "profile_sha256", "profile_bin_sha256")
    }
    manifest.update(
        snapshot_sha256="c" * 64,
        inputs={"rustflags": []},
        bin_sha256=sha256_file(image / "image.bin"),
        elf_sha256=sha256_file(image / "image.elf"),
    )
    dk = _store(image / "manifest.json", manifest)
    archive = _store(
        host / "manifest.json",
        {
            "schema_version": 8,
            "files": files,
            "image_sha256": pins["image_sha256"],
            "artifact_sha256": dk,
        },
    )
    session = str(uuid.uuid4())
    binding = {
        "resource_identity": "jlink:" + owner.board.probe_serial,
        "boot": slot * 32,
        "session_id": session,
    }
    attempt = {
        "scope": "nrfix-apple-comparison",
        "protocol": "candidate",
        "scene": "cancellation",
        "slot": slot,
        "host_manifest_sha256": archive,
    }
    write_json(ref / "attempt.json", attempt)
    for name in ("armed", "discovered", "held", "cancelled", "disposed"):
        (ref / name).write_text(session)
    log = b"test cancels_only_the_queued_read ... ok\ntest result: ok. 1 passed\n"
    (ref / "host.log").write_bytes(log)
    prior = {"session_id": session, "generation": 3, "idle": True, "restarts": 1}
    value = (
        multifunction_profile(slot)
        .characteristic_for_role("read-only")
        .initial_value.hex()
    )
    passed = _store(
        ref / "passed.json",
        attempt
        | {
            "session_id": session,
            "profile_sha256": pins["profile_sha256"],
            "image_sha256": pins["image_sha256"],
            "sdk": runtime_identity(),
            "resume": {"before": 0, "after": 1},
            "log_sha256": digest(log),
            "binding_sha256": _store(ref / "binding.json", binding),
            "close_sha256": _store(ref / "close.json", prior),
            "facts": {
                "discovered": {
                    "role": "read-only",
                    "before": value,
                    "request": "",
                    "ticket_sha256": digest(session.encode()),
                }
            },
        },
    )
    close = child.events[-1]
    close.update(
        manifest_sha256=dk,
        profile_sha256=pins["profile_sha256"],
        profile_bin_sha256=pins["profile_bin_sha256"],
    )
    after = {key: value for key, value in close.items() if key != "advertising"}
    before = after | {
        "generation": after["generation"] - 2,
        "disconnects": after["disconnects"] - 1,
        "snapshot_sha256": pins["opening_snapshot_sha256"],
    }
    worker = "f" * 64
    swd = []
    for label, state in (("before", before), ("after", after)):
        pin = digest(
            b"nrfix:gatt:v1\0"
            + binding["resource_identity"].encode()
            + b"\0"
            + bytes.fromhex(binding["boot"])
            + state["generation"].to_bytes(4, "little")
        )
        if label == "before":
            close["advertising"]["connection"]["binding_sha256"] = pin
        path = root / slot / label
        swd.extend(
            (
                path,
                _store(
                    path,
                    {
                        "scope": "nrfix-native-dk-v1",
                        "action": "verify",
                        "worker_sha256": worker,
                        "original_bin_sha256": manifest["bin_sha256"],
                        "readback_sha256": manifest["bin_sha256"],
                        "checked_flash_bytes": (image / "image.bin").stat().st_size,
                        "checkpoints": 1,
                        "before_binding_sha256": pin,
                        "after_binding_sha256": pin,
                        "before": state,
                        "after": state,
                    },
                ),
            )
        )
    return SimpleNamespace(
        host=(host, archive),
        image=(image, dk),
        binding=(ref, passed),
        swd=[*swd, worker],
    )


class RustDualTests(unittest.TestCase):
    def setUp(self):
        self.a, self.b = _owner("a", 13), _owner("b", 17)
        self.first, self.second = _child(self.a, 13), _child(self.b, 17)
        self.spawn = self.enterContext(
            patch.object(
                dual.native.subprocess, "Popen", side_effect=[self.first, self.second]
            )
        )
        self.guard, self.checkpoint = Mock(), Mock()
        self.clock = 100.0
        self.end = self.clock + 51
        self.events = []
        self.commands = []
        self.enterContext(
            patch.object(time, "monotonic", side_effect=lambda: self.clock)
        )
        self.enterContext(patch.object(dual.native.os, "set_blocking"))
        self.enterContext(
            patch.object(
                dual.native.NativePeer, "_read", autospec=True, side_effect=self.read
            )
        )
        self.enterContext(
            patch.object(
                dual.native.NativePeer, "_send", autospec=True, side_effect=self.send
            )
        )

    def read(self, peer, deadline):
        if not peer.child.events:
            return b""
        event = peer.child.events.pop(0)
        if isinstance(event, Exception):
            raise event
        self.clock += 0.25
        self.events.append((peer.child.slot, event.get("event", "inspection")))
        return json.dumps(event).encode() + b"\n"

    def send(self, peer, command, deadline):
        if command["op"] != "finish":
            self.assertEqual(deadline, self.end)
        self.commands.append((peer.child.slot, command))

    def prepare(self, scene="overlap"):
        self.a.inputs.update(
            scope=dual.RUST_SCOPE,
            scene=scene,
            platform="ios",
            surface="rn",
            session_id=SESSION_ID,
        )
        self.b.inputs["session_id"] = SESSION_ID
        self.plan = dual.DualPlan(
            self.a.inputs, multifunction_profile("a"), multifunction_profile("b")
        )
        self.receipt = native_receipt(self.plan.document, self.plan.executor)
        if self.plan.overlap:
            self.value = (
                self.plan.profiles["b"]
                .characteristic_for_role("read-only")
                .initial_value.hex()
            )
            self.ticket = {
                "sequence": 1,
                "operation": "read",
                "role": "read-only",
                "after": self.value,
                "ticket_sha256": "7" * 64,
            }
            self.second.events[1:1] = [
                {"event": "armed", "sequence": 1},
                {"event": "held", "sequence": 1, "ticket_sha256": "7" * 64},
                {
                    "event": "terminal",
                    "receipt": self.ticket
                    | {
                        "generation": 17,
                        "database_epoch": 17,
                        "outcome": "read-completed",
                        "att_code": 0,
                        "status_sha256": "8" * 64,
                    },
                },
            ]

    def drive(self, execute=None):
        def complete(handoff):
            for action in self.plan.actions:
                handoff(action)
            return self.receipt

        with ExitStack() as stack:
            result = dual.run_rust(
                stack,
                self.a,
                self.b,
                self.plan,
                self.guard,
                self.checkpoint,
                self.end,
                execute or complete,
            )
            for child in (self.first, self.second):
                child.stdout.__exit__.assert_not_called()
                child.wait.assert_called_once()
        for child in (self.first, self.second):
            child.stdout.__exit__.assert_called_once()
        return result

    def test_pair_uses_separate_pins_and_one_connection_per_cli_without_operations(
        self,
    ):
        self.prepare("pair")
        receipt, a, b = self.drive()
        self.assertIs(receipt, self.receipt)
        for call, owner, facts in zip(
            self.spawn.call_args_list, (self.a, self.b), (a, b), strict=True
        ):
            argv = call.args[0]
            self.assertEqual(argv[0], str(owner.program))
            for flag, value in (
                ("--port", owner.board.port),
                ("--manifest", str(owner.manifest)),
                ("--pin", owner.inputs["candidate_manifest_sha256"]),
                ("--expect-snapshot", owner.inputs["opening_snapshot_sha256"]),
                ("--seconds", "60"),
            ):
                self.assertEqual(argv[argv.index(flag) + 1], value)
            self.assertEqual(facts["handoffs"], [])
            self.assertIsNone(facts["ticket"])
            self.assertEqual(facts["terminals"], [])
            self.assertEqual(facts["publications"], [])
            self.assertEqual(self.events.count((owner.inputs["slot"], "connected")), 1)
        self.assertEqual(
            self.commands, [("a", {"op": "finish"}), ("b", {"op": "finish"})]
        )
        self.assertEqual(
            native_mobile.verify_fixture(self.plan, self.a.inputs, a)["generation"], 13
        )
        self.assertEqual(
            dual.verify_rust_b(self.plan, self.b.inputs, b)["generation"], 17
        )
        for extra in ({"ticket": {}}, {"terminals": [{}]}, {"handoffs": ["hold-arm"]}):
            with self.subTest(extra=extra), self.assertRaises(EvidenceError):
                dual.verify_rust_b(self.plan, self.b.inputs, b | extra)

    def test_overlap_retains_one_held_ticket_and_the_actual_terminal(self):
        self.prepare()
        _, a, b = self.drive()
        self.assertEqual(
            native_mobile.verify_fixture(self.plan, self.a.inputs, a)["generation"], 13
        )
        self.assertEqual(
            dual.verify_rust_b(self.plan, self.b.inputs, b)["generation"], 17
        )
        self.assertEqual(
            self.events[:5],
            [
                ("a", "connected"),
                ("b", "connected"),
                ("b", "armed"),
                ("b", "held"),
                ("b", "terminal"),
            ],
        )
        self.assertEqual(
            self.commands,
            [
                (
                    "b",
                    {
                        "op": "fault",
                        "operation": "read",
                        "role": "read-only",
                        "decision": "commit",
                        "before": self.value,
                        "requested": "",
                        "arm_ms": 5000,
                        "hold_ms": 15000,
                        "defer": True,
                    },
                ),
                ("b", {"op": "release", "ticket_sha256": "7" * 64}),
                ("a", {"op": "finish"}),
                ("b", {"op": "finish"}),
            ],
        )
        self.assertEqual(b["ticket"], self.ticket)
        self.assertEqual(
            b["handoffs"],
            [
                {"action": "hold-arm", "monotonic": 100.75},
                {
                    "action": "hold-verify",
                    "monotonic": 101.0,
                    "ticket_sha256": "7" * 64,
                },
                {
                    "action": "hold-release",
                    "monotonic": 101.25,
                    "ticket_sha256": "7" * 64,
                },
            ],
        )

    def mobile(self):
        from tests.peripherals.nrf52840 import multi_fixture

        self.prepare()
        root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        a = _artifacts(root, self.a, self.first)
        b = _artifacts(root, self.b, self.second)
        binary = root / "cli"
        binary.write_bytes(b"synthetic CLI")
        args = SimpleNamespace(
            surface="rn",
            platform="ios",
            scene="overlap",
            output=root / "result",
            native=(binary, sha256_file(binary)),
            device="00008110-001234567890ABCD",
            frozen_host=a.host,
            image=a.image,
            snapshot=self.a.inputs["opening_snapshot_sha256"],
            b_frozen_host=b.host,
            b_image=b.image,
            b_snapshot=self.b.inputs["opening_snapshot_sha256"],
            dk_a_identity="jlink:13",
            dk_b_identity="jlink:17",
        )
        self.verify = SimpleNamespace(
            directory=args.output,
            source=a.host[0],
            image=a.image[0],
            binary=binary,
            binding=a.binding,
            swd=a.swd,
            b_source=b.host[0],
            b_image=b.image[0],
            b_binding=b.binding,
            b_swd=b.swd,
        )
        devices = {p.board.name: p.board for p in (self.a, self.b)}
        self.enterContext(
            patch.object(
                multi_fixture,
                "load_devices",
                side_effect=lambda *, names: tuple(devices[n] for n in names),
            )
        )
        self.enterContext(patch.object(multi_fixture, "validate_device_mappings"))
        self.enterContext(
            patch.object(
                native_mobile.resource_lease,
                "identity_for_port",
                side_effect=lambda port: "jlink:" + devices["dk_" + port].probe_serial,
            )
        )
        session = SimpleNamespace(
            session_id=SESSION_ID,
            deadline=self.end,
            app_id="dev.test.host",
            candidate=Mock(),
        )

        def open_phone(args, host):
            path = args.output / "session" / SESSION_ID
            app = path / "candidate.app"
            app.mkdir(parents=True)
            (app / "Info.plist").write_bytes(b"<plist/>")
            args.app_tree_sha256 = write_ios_release(path, args.device, session.app_id)[
                "app_tree_sha256"
            ]
            return session

        def ipc(args, session, document, handoff, **kwargs):
            for step in document["steps"]:
                if step["op"] == "handoff":
                    handoff(step["action"])
            return native_receipt(document, self.plan.executor)

        self.open_phone = self.enterContext(
            patch.object(probe, "_open", side_effect=open_phone)
        )
        self.enterContext(patch.object(probe, "_close"))
        self.enterContext(
            patch.object(
                probe, "bind_session", return_value=(self.guard, self.checkpoint)
            )
        )
        self.enterContext(patch.object(probe, "_ipc", side_effect=ipc))
        return args

    def test_double_native_admission_precedes_phone(self):
        args = self.mobile()
        for changes in (
            {"b_frozen_host": args.frozen_host},
            {"b_image": args.image},
            {"b_snapshot": args.snapshot},
            {"dk_b_identity": args.dk_a_identity},
        ):
            with (
                self.subTest(changes=changes),
                patch.dict(vars(args), changes),
                self.assertRaises(ValueError),
            ):
                native_mobile._execute(args, {"scope": dual.RUST_SCOPE})
        manifest = args.b_image[0] / "manifest.json"
        host = args.b_frozen_host[0] / "manifest.json"
        original = json.loads(manifest.read_bytes())
        for change in (
            {"snapshot_sha256": "4" * 64},
            {"inputs": {"rustflags": ["other"]}},
        ):
            dk = _store(manifest, original | change)
            archive = _store(
                host, json.loads(host.read_bytes()) | {"artifact_sha256": dk}
            )
            args.b_image, args.b_frozen_host = (
                (manifest.parent, dk),
                (host.parent, archive),
            )
            with self.subTest(change=change), self.assertRaises(EvidenceError):
                native_mobile._execute(args, {"scope": dual.RUST_SCOPE})
        self.open_phone.assert_not_called()
        self.spawn.assert_not_called()

    def test_mixed_pair_still_uses_the_reference_profile_and_v1_evidence(self):
        args = self.mobile()
        args.scene = "pair"
        args.b_frozen_host = args.b_image = args.b_snapshot = None
        self.verify.b_source = self.verify.b_image = None
        self.verify.b_binding = self.verify.b_swd = None
        target = SimpleNamespace(
            profile_plan=multifunction_profile("b"),
            resource_identity="jlink:17",
            session_id=str(uuid.uuid4()),
        )
        peer = Mock(target=target)
        peer.fixture.require_attested_boot.return_value = bytes.fromhex("bb" * 16)

        def close(path):
            (path.parent / "b").mkdir()
            write_json(path, {"boot_nonce": "bb" * 16})

        peer.close.side_effect = close
        with (
            patch.object(dual, "prepare", return_value=(target, Mock())),
            patch.object(dual.probe_fixture, "start_peer", return_value=peer),
            patch.object(dual, "reference", return_value=target) as reference,
            redirect_stdout(StringIO()) as stdout,
        ):
            self.assertEqual(native_mobile.run_cli(args), 0)
            public = json.loads(stdout.getvalue())
            self.assertNotIn("b_snapshot_sha256", public)
            self.verify.pin = public["manifest_sha256"]
            result = native_mobile.verify(self.verify)
        self.spawn.assert_called_once()
        self.assertEqual(reference.call_count, 2)
        self.assertEqual(result["scope"], dual.SCOPE)
        self.assertTrue(result["reference_verified"])
        self.assertNotIn("native_b_verified", result)

    def sealed_run(self):
        args = self.mobile()
        with redirect_stdout(StringIO()) as stdout:
            self.assertEqual(native_mobile.run_cli(args), 0)
        self.verify.pin = json.loads(stdout.getvalue())["manifest_sha256"]
        return args.output

    def reseal(self, root):
        self.verify.pin = _store(root / "manifest.json", probe.inventory(root))

    def test_resealed_foreign_close_and_mixed_a_are_rejected(self):
        older = self.sealed_run()
        self.first, self.second = _child(self.a, 13), _child(self.b, 17)
        self.spawn.side_effect = [self.first, self.second]
        self.first.events[-1]["advertising"]["observed_ms"] += 1
        root = self.sealed_run()
        self.assertNotEqual(
            json.loads((older / "result.json").read_bytes())["run_id"],
            json.loads((root / "result.json").read_bytes())["run_id"],
        )
        native_mobile.verify(self.verify)
        for slot in ("a", "b"):
            path = root / f"{slot}-close.json"
            original = path.read_bytes()
            path.write_bytes((older / path.name).read_bytes())
            self.reseal(root)
            with self.subTest(slot=slot), self.assertRaises(EvidenceError):
                native_mobile.verify(self.verify)
            path.write_bytes(original)
        path = root / "a-close.json"
        mixed = json.loads(path.read_bytes())
        mixed.pop("context", None)
        write_json(path, mixed)
        self.reseal(root)
        with self.assertRaises(EvidenceError):
            native_mobile.verify(self.verify)

    def test_both_contexts_are_required_even_after_resealing(self):
        root = self.sealed_run()
        result = json.loads((root / "result.json").read_bytes())
        self.assertEqual(result["scope"], "nrfix-native-dual-probe-v3")
        self.assertEqual(dual.RUST_MATRIX, "nrfix-native-dual-matrix-v3")
        openings = {
            "a": result["opening_snapshot_sha256"],
            "b": result["native_b"]["opening_snapshot_sha256"],
        }
        for slot in ("a", "b"):
            path = root / f"{slot}-close.json"
            raw = path.read_bytes()
            facts = json.loads(raw)
            context = facts.pop("context")
            self.assertEqual(
                context,
                {
                    "scope": dual.RUST_SCOPE,
                    "slot": slot,
                    "run_id": result["run_id"],
                    "session_id": SESSION_ID,
                    "opening_snapshot_sha256": openings,
                },
            )
            for change in (
                None,
                {"slot": "a" if slot == "b" else "b"},
                {"scope": dual.LEGACY_RUST_SCOPE},
                {"run_id": str(uuid.uuid4())},
                {"session_id": str(uuid.uuid4())},
                {"opening_snapshot_sha256": openings | {"a": "1" * 64}},
                {"opening_snapshot_sha256": openings | {"b": "2" * 64}},
            ):
                write_json(
                    path,
                    facts if change is None else facts | {"context": context | change},
                )
                self.reseal(root)
                with (
                    self.subTest(slot=slot, change=change),
                    self.assertRaises(EvidenceError),
                ):
                    native_mobile.verify(self.verify)
            path.unlink()
            self.reseal(root)
            with self.assertRaises(EvidenceError):
                native_mobile.verify(self.verify)
            path.write_bytes(raw)

    def test_only_explicit_v2_matrix_can_replay_unbound_v2_closes(self):
        root = self.sealed_run()
        result = json.loads((root / "result.json").read_bytes())
        self.assertTrue(native_mobile.verify(self.verify)["close_context_verified"])
        with self.assertRaises(EvidenceError):
            native_mobile._verified(self.verify, matrix_scope=dual.LEGACY_RUST_MATRIX)
        for slot in ("a", "b"):
            path = root / f"{slot}-close.json"
            facts = json.loads(path.read_bytes())
            del facts["context"]
            write_json(path, facts)
        self.reseal(root)
        with self.assertRaises(EvidenceError):
            native_mobile._verified(self.verify, matrix_scope=dual.RUST_MATRIX)
        write_json(
            root / "result.json", result | {"scope": "nrfix-native-dual-probe-v2"}
        )
        self.reseal(root)
        with self.assertRaises(EvidenceError):
            native_mobile.verify(self.verify)
        with self.assertRaises(EvidenceError):
            native_mobile._verified(self.verify, matrix_scope=dual.RUST_MATRIX)
        legacy, _, _ = native_mobile._verified(
            self.verify, matrix_scope="nrfix-native-dual-matrix-v2"
        )
        self.assertFalse(legacy["close_context_verified"])
        self.assertTrue(legacy["native_b_verified"] and legacy["binding_verified"])
        write_json(path, facts | {"context": {"scope": dual.RUST_SCOPE}})
        self.reseal(root)
        with self.assertRaises(EvidenceError):
            native_mobile._verified(self.verify, matrix_scope=dual.LEGACY_RUST_MATRIX)

    def test_invalid_a_close_stops_before_b_finish_and_keeps_read_evidence(self):
        args = self.mobile()
        self.first.events[-1]["snapshot_sha256"] = args.snapshot
        with redirect_stderr(StringIO()):
            self.assertEqual(native_mobile.run_cli(args), 1)
        self.assertEqual(
            [s for s, cmd in self.commands if cmd["op"] == "finish"], ["a"]
        )
        self.assertFalse((args.output / "a-close.json").exists())
        result = json.loads((args.output / "result.json").read_bytes())
        self.assertEqual(result["pending_stage"], "close-a")
        b = json.loads((args.output / "b-close.json").read_bytes())
        self.assertIsNone(b["close"])
        self.assertEqual(b["ticket"], self.ticket)
        self.assertEqual(len(b["terminals"]), 1)

    def test_release_failure_keeps_both_closed_files(self):
        args = self.mobile()
        probe._close.side_effect = RuntimeError("release failed")
        with redirect_stderr(StringIO()):
            self.assertEqual(native_mobile.run_cli(args), 1)
        result = json.loads((args.output / "result.json").read_bytes())
        self.assertEqual(result["pending_stage"], "release-phone")
        self.assertEqual(result["status"], "failed")
        for slot in ("a", "b"):
            row = json.loads((args.output / f"{slot}-close.json").read_bytes())
            self.assertTrue(row["close"]["idle"])

    def test_b_close_timeout_preserves_a_and_completed_read_without_retry(self):
        args = self.mobile()
        self.second.events[-1] = TimeoutError("lost B inspection")
        a_saved = []

        def observe(peer, command, deadline):
            if peer.child is self.second and command["op"] == "finish":
                a_saved.append((args.output / "a-close.json").is_file())
            self.send(peer, command, deadline)

        dual.native.NativePeer._send.side_effect = observe
        with redirect_stderr(StringIO()):
            self.assertEqual(native_mobile.run_cli(args), 1)
        self.assertEqual(
            [cmd["op"] for _, cmd in self.commands],
            ["fault", "release", "finish", "finish"],
        )
        self.assertEqual(a_saved, [True])
        result = json.loads((args.output / "result.json").read_bytes())
        self.assertEqual(result["status"], "failed")
        self.assertEqual(result["pending_stage"], "close-b")
        a = json.loads((args.output / "a-close.json").read_bytes())
        b = json.loads((args.output / "b-close.json").read_bytes())
        self.assertEqual(a["close"]["generation"], 15)
        self.assertIsNone(b["close"])
        for slot, row in (("a", a), ("b", b)):
            self.assertEqual(row["context"]["slot"], slot)
            self.assertEqual(row["context"]["run_id"], result["run_id"])
        self.assertEqual(b["ticket"], self.ticket)
        self.assertEqual(
            b["terminals"][0]["ticket_sha256"], self.ticket["ticket_sha256"]
        )
        self.assertEqual([e["action"] for e in b["handoffs"]], self.plan.actions)
        self.assertEqual(
            json.loads((args.output / "manifest.json").read_bytes()),
            probe.inventory(args.output),
        )
        self.verify.pin = sha256_file(args.output / "manifest.json")
        with self.assertRaises(EvidenceError):
            native_mobile.verify(self.verify)

    def test_live_to_offline_with_independent_hosts_bindings_and_swd(self):
        args = self.mobile()
        with redirect_stdout(StringIO()) as stdout:
            self.assertEqual(native_mobile.run_cli(args), 0)
        public = json.loads(stdout.getvalue())
        self.verify.pin = public["manifest_sha256"]
        self.assertEqual(
            public,
            {
                "manifest_sha256": self.verify.pin,
                "binding_verified": False,
                "snapshot_sha256": digest(b"a"),
                "b_snapshot_sha256": digest(b"b"),
            },
        )
        result = native_mobile.verify(self.verify)
        self.assertEqual(result["scope"], dual.RUST_SCOPE)
        self.assertTrue(result["native_b_verified"] and result["binding_verified"])
        self.assertNotIn("reference_verified", result)
        self.assertEqual((result["closed"], result["b_closed"]), (15, 19))
        for change in (
            {"b_swd": self.verify.swd},
            {"b_binding": self.verify.binding},
            {"b_source": self.verify.source},
            {"b_image": self.verify.image},
            {"b_swd": None},
        ):
            with (
                self.subTest(keys=list(change)),
                patch.dict(vars(self.verify), change),
                self.assertRaises(ValueError),
            ):
                native_mobile.verify(self.verify)

        def replay():
            self.verify.pin = _store(
                args.output / "manifest.json", probe.inventory(args.output)
            )
            with self.assertRaises(ValueError):
                native_mobile.verify(self.verify)

        extra = args.output / "hold-release.json"
        write_json(extra, {})
        replay()
        extra.unlink()
        for filename, key, value in (
            ("result.json", "scope", dual.SCOPE),
            ("result.json", "native_b.run_id", str(uuid.uuid4())),
            ("result.json", "native_b.session_id", str(uuid.uuid4())),
            ("b-close.json", "close.disconnects", 9),
            ("b-close.json", "ticket.ticket_sha256", "e" * 64),
            (f"session/{SESSION_ID}/session.json", "status", "active"),
        ):
            with self.subTest(key=key):
                path = args.output / filename
                original = path.read_bytes()
                doc = json.loads(original)
                parent, _, field = key.rpartition(".")
                (doc[parent] if parent else doc)[field] = value
                write_json(path, doc)
                replay()
                path.write_bytes(original)

    def test_app_receipt_cannot_replace_handoffs(self):
        self.prepare()
        with self.assertRaisesRegex(EvidenceError, "incomplete dual"):
            self.drive(lambda handoff: self.receipt)
        self.assertEqual(self.events, [])
        self.assertEqual(self.commands, [])

    def test_failed_pair_never_waits_for_connections(self):
        self.prepare("pair")
        self.receipt["verdict"] = "failed"
        with self.assertRaisesRegex(EvidenceError, "App probe failed"):
            self.drive()
        self.assertEqual(self.events, [])
        for child in (self.first, self.second):
            child.stdin.close.assert_called_once()
            child.wait.assert_called_once()

    def test_b_start_failure_unwinds_a_on_the_callers_stack(self):
        self.prepare()
        self.spawn.side_effect = [self.first, OSError("cannot start B")]
        execute = Mock()
        with self.assertRaisesRegex(OSError, "cannot start B"):
            self.drive(execute)
        execute.assert_not_called()
        self.first.stdin.close.assert_called_once()
        self.first.wait.assert_called_once()

    def test_foreign_terminal_stops_after_one_commit(self):
        self.prepare()
        self.second.events[3]["receipt"]["ticket_sha256"] = "4" * 64
        with self.assertRaises(EvidenceError):
            self.drive()
        self.assertEqual([cmd["op"] for _, cmd in self.commands], ["fault", "release"])

    def test_a_lost_commit_reply_cannot_be_retried_or_masked(self):
        self.prepare()
        self.second.events[3] = TimeoutError()

        def execute(handoff):
            handoff("hold-arm")
            handoff("hold-verify")
            with self.assertRaises(TimeoutError):
                handoff("hold-release")
            with self.assertRaises(EvidenceError):
                handoff("hold-release")
            return self.receipt

        with self.assertRaisesRegex(EvidenceError, "incomplete dual"):
            self.drive(execute)
        self.assertEqual([cmd["op"] for _, cmd in self.commands], ["fault", "release"])

    def test_reordered_handoff_consumes_the_attempt(self):
        self.prepare()

        def execute(handoff):
            for action in ("hold-verify", "hold-arm"):
                with self.assertRaises(EvidenceError):
                    handoff(action)
            return self.receipt

        with self.assertRaises(EvidenceError):
            self.drive(execute)
        self.assertEqual(self.events, [])
        self.assertEqual(self.commands, [])

    def test_identity_loss_after_held_blocks_commit(self):
        self.prepare()

        def execute(handoff):
            handoff("hold-arm")
            handoff("hold-verify")
            self.checkpoint.side_effect = RuntimeError("retired phone")
            handoff("hold-release")

        with self.assertRaisesRegex(RuntimeError, "retired phone"):
            self.drive(execute)
        self.assertEqual([cmd["op"] for _, cmd in self.commands], ["fault"])

    def test_both_cli_owners_must_still_be_running(self):
        self.prepare()

        def execute(handoff):
            handoff("hold-arm")
            self.first.poll.return_value = 0
            handoff("hold-verify")

        with self.assertRaisesRegex(EvidenceError, "owner exited"):
            self.drive(execute)
        self.assertEqual(self.events[-1], ("b", "armed"))

    def test_shorter_outer_deadline_stops_release(self):
        self.prepare()

        def execute(handoff):
            handoff("hold-arm")
            handoff("hold-verify")
            self.clock = self.end
            handoff("hold-release")

        with self.assertRaises(TimeoutError):
            self.drive(execute)
        self.assertEqual([cmd["op"] for _, cmd in self.commands], ["fault"])

    def test_foreign_or_duplicate_peer_fails_before_start(self):
        self.prepare()
        for obj, change in (
            (self.b.inputs, {"slot": "a"}),
            (self.b.inputs, {"run_id": "other"}),
            (vars(self.b.board), {"port": self.a.board.port}),
            (vars(self.b.board), {"probe_serial": self.a.board.probe_serial}),
        ):
            with patch.dict(obj, change), self.assertRaises(EvidenceError):
                self.drive()
        self.spawn.assert_not_called()

    def test_replay_rejects_ticket_timing_and_close_drift(self):
        self.prepare()
        _, _, facts = self.drive()
        arm, held, release = facts["handoffs"]
        (terminal,) = facts["terminals"]
        close = facts["close"]
        adv = close["advertising"]
        for obj, change in (
            (arm, {"action": "hold-verify"}),
            (held, {"monotonic": arm["monotonic"]}),
            (held, {"monotonic": True}),
            (release, {"monotonic": float("inf")}),
            (release, {"monotonic": arm["monotonic"] + 60}),
            (held, {"ticket_sha256": "1" * 64}),
            (release, {"ticket_sha256": "2" * 64}),
            (release, {"phase": "HELD"}),
            (facts["ticket"], {"ticket_sha256": "3" * 64}),
            (facts["ticket"], {"role": "read-write"}),
            (terminal, {"operation": "write"}),
            (terminal, {"after": "00"}),
            (terminal, {"sequence": True}),
            (terminal, {"outcome": "rejected"}),
            (terminal, {"att_code": 14}),
            (terminal, {"generation": 13}),
            (terminal, {"database_epoch": 18}),
            (terminal, {"ticket_sha256": "4" * 64}),
            (terminal, {"status_sha256": terminal["ticket_sha256"]}),
            (facts, {"handoffs": self.plan.actions}),
            (facts, {"handoffs": [arm, held]}),
            (facts, {"terminals": [terminal, terminal]}),
            (facts, {"publications": [{}]}),
            (facts, {"extra": True}),
            (
                facts,
                {
                    "close": {
                        k: v for k, v in close.items() if k != "profile_bin_sha256"
                    }
                },
            ),
            (close, {"snapshot_sha256": self.b.inputs["opening_snapshot_sha256"]}),
            (close, {"profile_bin_sha256": self.a.inputs["profile_bin_sha256"]}),
            (close, {"manifest_sha256": self.a.inputs["candidate_manifest_sha256"]}),
            (close, {"idle": False}),
            (close, {"generation": 20}),
            (close, {"extra": False}),
            (adv, {"requested_ms": 51000}),
            (adv, {"observed_ms": 60000}),
            (
                adv,
                {"opening_snapshot_sha256": self.a.inputs["opening_snapshot_sha256"]},
            ),
            (adv["connection"], {"database_epoch": 18}),
        ):
            with (
                self.subTest(change=change),
                patch.dict(obj, change),
                self.assertRaises(EvidenceError),
            ):
                dual.verify_rust_b(self.plan, self.b.inputs, facts)
