"""Offline stream receipts and rejection boundaries. Never open a physical DK."""

import hashlib
import json
import tempfile
import unittest
import uuid
from collections import Counter
from enum import IntFlag
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock

from tests.peripherals.nrf52840.candidate_peer import CandidatePeer
from tools.io.digest import sha256_file
from tools.io.evidence_io import EvidenceError, canonical
from tools.rf import candidate_stream as stream
from tools.rf import native_stream


class CandidateOwnerTests(unittest.TestCase):
    def setUp(self):
        self.session = uuid.UUID("abcd1234-cdef-4abc-8000-112233445566")
        self.owner = (37).to_bytes(4, "little") + self.session.bytes[4:]
        self.host = Mock()
        self.host.capabilities = SimpleNamespace(boot=b"a" * 16, generation_owner=True)
        self.host.state.return_value = SimpleNamespace(
            mode=3,
            boot=self.host.capabilities.boot,
            generation=37,
            peer=b"p",
            handles=SimpleNamespace(updates=10),
        )
        self.peer = CandidatePeer(
            SimpleNamespace(Mode=SimpleNamespace(CONNECTED=3)),
            self.host,
            Mock(),
            str(self.session),
        )

    def test_generation_capability_requires_fresh_open_without_fallback(self):
        with self.assertRaisesRegex(EvidenceError, "open_fresh"):
            self.peer.start()
        for invalid in (
            None,
            bytes(16),
            b"short",
            self.owner.hex(),
            bytearray(self.owner),
            bytes(4) + self.owner[4:],
            bytes([255]) * 4 + self.owner[4:],
            self.owner[:4] + bytes(12),
            self.owner[:4] + bytes([1]) * 12,
        ):
            self.host.open_fresh.return_value = invalid
            with self.assertRaisesRegex(EvidenceError, "OPEN owner"):
                self.peer.start()
        self.host.open_fresh.side_effect = TimeoutError
        with self.assertRaises(TimeoutError):
            self.peer.start()
        self.host.open.assert_not_called()

    def test_owner_generation_must_match_the_frozen_predecessor(self):
        self.host.open_fresh.return_value = (38).to_bytes(4, "little") + self.owner[4:]
        with self.assertRaisesRegex(EvidenceError, "OPEN owner"):
            self.peer.start(
                expected_boot=self.host.capabilities.boot.hex(), expected_generation=37
            )
        self.host.open.assert_not_called()

    def test_owner_prefix_matches_first_advertisement_and_survives_resume(self):
        self.host.open_fresh.return_value = self.owner
        self.peer.start()
        self.peer.api.Mode.ADVERTISING = 2
        state = self.host.state.return_value
        state.mode = 2
        state.generation = 38
        with self.assertRaisesRegex(EvidenceError, "first advertisement"):
            self.peer.advertising(opening=True)
        state.generation = 37
        state.boot = b"b" * 16
        with self.assertRaisesRegex(EvidenceError, "first advertisement"):
            self.peer.advertising(opening=True)
        state.boot = self.host.capabilities.boot
        self.assertEqual(self.peer.advertising(opening=True).generation, 37)
        state.generation = 38
        self.assertEqual(self.peer.advertising().generation, 38)

    def test_fresh_host_also_selects_the_owner_on_legacy_gap(self):
        self.host.capabilities.generation_owner = False
        self.host.open_fresh.return_value = self.session.bytes
        self.peer.start()
        self.host.open_fresh.assert_called_once_with(
            self.session.bytes, persistent=True
        )
        self.host.open.assert_not_called()

    def observation(self, owner, enabled):
        return SimpleNamespace(
            enabled=enabled,
            owner=owner.hex(),
            owner_generation=1,
            newest_sequence=0 if enabled else 1,
            counters=Counter()
            if enabled
            else Counter(["records", "updates", "calls", "api_ok", "bindings", "pdus"]),
        )

    def record(self, owner):
        flags = IntFlag("Flags", "UPDATED API_CALLED API_RETURNED BOUND PDU_SEEN")
        return SimpleNamespace(
            boot=self.host.capabilities.boot,
            owner=owner,
            connection_epoch=self.host.state.return_value.generation,
            bearer_epoch=self.host.state.return_value.generation,
            database_epoch=41,
            peer=b"p",
            selected_peer=b"p",
            handle=10,
            sequence=1,
            value=self.session.bytes + bytes.fromhex("00000005"),
            flags=flags(31),
            api_errno=0,
            ccc=1,
            aggregate_ccc=1,
            per_peer_ccc=1,
            subscriber_count=1,
            pdu_opcode=0x1B,
            pdu_sequence=1,
            times=SimpleNamespace(pdu=10),
        )

    def test_stream_keeps_session_values_and_markers_with_a_private_owner(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        for marker in ("enabled", "received-0", "disabled", "quiet", "disposed"):
            (root / marker).write_text(str(self.session))
        self.host.open_fresh.return_value = self.owner
        self.peer.start()
        self.host.open_fresh.assert_called_once_with(
            self.session.bytes, persistent=True
        )
        self.host.open.assert_not_called()
        self.host.observation_snapshot.return_value = SimpleNamespace(
            enabled=False, owner_generation=0
        )
        self.host.configure_observation.side_effect = [
            self.observation(self.owner, True),
            self.observation(self.owner, False),
        ]
        record = self.record(self.owner)
        self.host.notification_trace.return_value = record, 11
        self.peer.publish = Mock(side_effect=[[1, 2, 42], [0, 1, 43]])
        stream._drive(
            self.peer,
            root,
            Mock(),
            stream.time.monotonic() + 2,
            mode="notification",
            values=stream._values(self.peer.session_id, 5, 1),
            publisher=stream._FrozenPublisher,
        )
        first, stored = self.peer.publish.call_args_list
        self.assertEqual(first.kwargs["value"], record.value)
        self.assertEqual(stored.kwargs["value"], self.session.bytes + b"\xff" * 4)
        self.assertTrue(stored.kwargs["store_only"])
        row = json.loads((root / "board.jsonl").read_bytes())
        self.assertEqual(row["trace"], [1, 1, 10, 11])
        self.assertEqual(row["value"], record.value.hex())
        self.assertNotIn(self.owner.hex(), json.dumps(row))
        for marker in ("published-all", "stored"):
            self.assertEqual((root / marker).read_text(), str(self.session))

    def check_owner(self, expected, foreign):
        self.peer.connected()
        record = self.record(expected)
        self.host.notification_trace.return_value = record, 11
        self.peer.notification_proof(1, record.value, 41)
        record.owner = foreign
        with self.assertRaisesRegex(EvidenceError, "foreign notification"):
            self.peer.notification_proof(1, record.value, 41)
        self.host.observation_snapshot.return_value = SimpleNamespace(
            enabled=False, owner_generation=0
        )
        self.host.configure_observation.return_value = self.observation(foreign, True)
        with self.assertRaisesRegex(EvidenceError, "foreign candidate observation"):
            self.peer.begin_observation()
        for before, after in (
            (expected, foreign),
            (foreign, expected),
            (foreign, foreign),
        ):
            self.host.configure_observation.return_value = self.observation(
                after, False
            )
            with self.assertRaisesRegex(EvidenceError, "observation history"):
                self.peer.finish_observation(self.observation(before, True), 1)
        self.host.configure_observation.return_value = self.observation(expected, False)
        self.peer.finish_observation(self.observation(expected, True), 1)

    def test_fresh_host_rejects_session_uuid_as_control_owner(self):
        self.host.open_fresh.return_value = self.owner
        self.peer.start(
            expected_boot=self.host.capabilities.boot.hex(), expected_generation=37
        )
        # A persistent session can reconnect without replacing its OPEN owner.
        self.host.state.return_value.generation += 1
        self.check_owner(self.owner, self.session.bytes)

    def test_legacy_host_requires_the_original_uuid_for_all_proofs(self):
        del self.host.capabilities.generation_owner
        self.peer.start()
        self.host.open.assert_called_once_with(self.session.bytes, persistent=True)
        self.check_owner(self.session.bytes, self.owner)


class StreamEvidenceTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.manifest = {"schema_version": 8, "image_sha256": "a" * 64}
        self.session = [str(uuid.uuid4()) for _ in range(2)]
        self.build("notification")

    def build(self, mode):
        plan = stream._plan(mode, "a", 2, 2) | {"host_manifest_sha256": "c" * 64}
        _, version, pin = stream.pinned_wheel()
        self.manifest["files"] = {f"nrfix-{version}-py3-none-any.whl": pin}
        self.report = plan | {
            "central_sha256": "b" * 64,
            "profile_sha256": sha256_file(
                stream._PROFILES / "multifunction-rf-v2-a.json"
            ),
            "image_sha256": self.manifest["image_sha256"],
            "sdk": {"version": version, "sha256": pin},
            "run_id": str(uuid.uuid4()),
        }
        (self.root / "attempt.json").write_bytes(canonical(self.report))
        self.report["attempt_sha256"] = sha256_file(self.root / "attempt.json")
        self.report["receipts"] = [None, None]
        profile = json.loads(
            (stream._PROFILES / "multifunction-rf-v2-a.json").read_bytes()
        )
        (expected_read,) = (
            bytes.fromhex(c["initial_value_hex"])
            for c in profile["services"][0]["characteristics"]
            if c["role"] == "read-only"
        )
        self.facts = []
        for index, session in enumerate(self.session):
            directory = self.root / str(index)
            directory.mkdir(exist_ok=True)
            generation = 3 + 2 * index
            values = stream._values(session, index * 2, 2)
            rows = []
            app = bytearray()
            for j, value in enumerate(values):
                sequence = 2 * index + j + 1
                rows.append(
                    {
                        "value": value.hex(),
                        "status": [2, 4, generation + j + 1]
                        if mode == "indication"
                        else [1, 2, generation + j + 1],
                        "trace": None
                        if mode == "indication"
                        else [sequence + 5, sequence, sequence * 10, sequence * 10 + 1],
                        "started": sequence * 20,
                        "confirmed": sequence * 20 + 10,
                    }
                )
                app.extend(
                    value + ((b"N" if j else b"R") if mode.endswith("first") else b"-")
                )
                for marker in ("received", "reading", "published"):
                    (directory / f"{marker}-{j}").write_text(session)
            (directory / "expected-read").write_bytes(expected_read)
            (directory / "expected.bin").write_bytes(b"".join(values))
            (directory / "received.bin").write_bytes(app)
            (directory / "board.jsonl").write_bytes(
                b"".join(canonical(row) + b"\n" for row in rows)
            )
            (directory / "host.log").write_bytes(
                b"test drives_the_multifunction_fixture ... ok\ntest result: ok. 1 passed\n"
            )
            for marker in (
                "enabled",
                "published-all",
                "disabled",
                "stored",
                "quiet",
                "disposed",
            ):
                (directory / marker).write_text(session)
            (directory / "binding.json").write_bytes(
                canonical(
                    {
                        "resource_identity": "jlink:123",
                        "boot": "1" * 32,
                        "session_id": session,
                    }
                )
            )
            (directory / "close.json").write_bytes(
                canonical(
                    {
                        "generation": generation + 2,
                        "restarts": 1,
                        "idle": True,
                        "session_id": session,
                    }
                )
            )
            self.facts.append(
                {
                    "attempt_sha256": self.report["attempt_sha256"],
                    "generation": generation,
                    "stored": [0, 1, generation + 3],
                    "session_id": session,
                }
            )
            self.repin(index)

    def repin(self, index):
        directory = self.root / str(index)
        names = (
            native_stream._FILES
            if self.report["scope"] == native_stream.SCOPE
            else stream._FILES
        )
        files = {name: sha256_file(directory / name) for name in names}
        target = directory / "batch.json"
        target.write_bytes(canonical(self.facts[index] | {"files": files}))
        self.report["receipts"][index] = sha256_file(target)

    def verify(self):
        return stream.validate(self.root, self.report, self.manifest)

    def test_all_modes_include_the_last_batch_and_report_callback_order(self):
        for mode in stream.MODES:
            with self.subTest(mode=mode):
                self.build(mode)
                result = self.verify()
                self.assertEqual(result["values"], 4)
                for key in ("read_arrived_first", "notification_arrived_first"):
                    self.assertEqual(result[key], 2 if mode.endswith("first") else 0)

    def native_run(self, mode):
        self.build(mode)
        self.manifest["artifact_sha256"] = "d" * 64
        self.manifest["files"]["profile.bin"] = "e" * 64
        self.report.update(
            scope=native_stream.SCOPE,
            opening_snapshot_sha256="1" * 64,
            profile_bin_sha256="e" * 64,
            candidate_manifest_sha256="d" * 64,
            native_sha256="f" * 64,
        )
        attempt = {
            k: v
            for k, v in self.report.items()
            if k not in ("attempt_sha256", "receipts")
        }
        (self.root / "attempt.json").write_bytes(canonical(attempt))
        self.report["attempt_sha256"] = sha256_file(self.root / "attempt.json")
        for i, batch in enumerate(self.facts):
            directory = self.root / str(i)
            generation = batch["generation"]
            batch["attempt_sha256"] = self.report["attempt_sha256"]
            indication = mode == "indication"

            def receipt(
                index, value, *, generation=generation, indication=indication, i=i
            ):
                return {
                    "role": "indications" if indication else "updates",
                    "generation": generation,
                    "sequence": index + 1,
                    "database_before": generation + index,
                    "database_after": generation + index + 1,
                    "value": value,
                    "status_sha256": str(3 * i + index + 1) * 64,
                    "delivery": "indicate" if indication else "notify",
                }

            board = directory / "board.jsonl"
            rows = list(map(json.loads, board.read_bytes().splitlines()))
            for j, row in enumerate(rows):
                item = receipt(j, row["value"])
                trace = row.pop("trace")
                if trace:
                    item["transmission"] = dict(
                        zip(
                            ("observation", "pdu_sequence", "pdu_ms", "completed_ms"),
                            trace,
                            strict=True,
                        )
                    )
                row.pop("status")
                row["receipt"] = item
                if mode == "publish-first":
                    row["submitted"] = row["started"] + 1
            board.write_bytes(b"\n".join(map(canonical, rows)))
            batch["stored"] = receipt(
                2, uuid.UUID(batch["session_id"]).hex + "ffffffff"
            ) | {"delivery": "store-only"}
            records = 0 if indication else 7 + 2 * i
            close = {
                "manifest_sha256": "d" * 64,
                "profile_sha256": self.report["profile_sha256"],
                "profile_bin_sha256": "e" * 64,
                "image_sha256": "a" * 64,
                "generation": generation + 2,
                "records": records,
                "disconnects": i + 1,
                "idle": True,
                "evictions": max(0, records - 8),
                "observation_enabled": False,
                "snapshot_sha256": str(i + 2) * 64,
                "advertising": {
                    "opening_generation": generation,
                    "opening_snapshot_sha256": str(i + 1) * 64,
                    "observed_ms": 10,
                    "requested_ms": 60000,
                    "restarts": 1,
                    "connection": {
                        "generation": generation,
                        "database_epoch": generation + 3,
                        "mtu": 185,
                        "binding_sha256": hashlib.sha256(
                            b"nrfix:gatt:v1\x00jlink:123\x00"
                            + bytes.fromhex("11" * 16)
                            + generation.to_bytes(4, "little")
                        ).hexdigest(),
                    },
                },
            }
            (directory / "close.json").write_bytes(canonical(close))
            self.repin(i)

    def native_verify(self, binding=None):
        return native_stream.validate(
            self.root,
            self.report,
            self.manifest,
            {"profile_bin_sha256": "e" * 64},
            binding=binding,
        )

    def test_optional_binding_requires_the_same_physical_device_and_boot(self):
        self.native_run("notification")
        binding = {
            "boot": "11" * 16,
            "resource_identity": "jlink:123",
            "session_id": str(uuid.uuid4()),
        }
        self.assertFalse(self.native_verify()["binding_verified"])
        self.assertTrue(self.native_verify(binding)["binding_verified"])
        for change in (
            {"boot": "a" * 32},
            {"resource_identity": "jlink:124"},
            {"session_id": self.session[1]},
        ):
            with self.subTest(change=change), self.assertRaises(EvidenceError):
                self.native_verify(binding | change)

    def test_native_batches_bind_the_opening_snapshot_and_match_both_receivers(self):
        for mode in stream.MODES:
            with self.subTest(mode=mode):
                self.native_run(mode)
                self.assertEqual(self.native_verify()["values"], 4)
                with self.assertRaises(EvidenceError):
                    self.verify()
        path = self.root / "1" / "close.json"
        for field, value in (
            ("opening_snapshot_sha256", "a" * 64),
            ("profile_bin_sha256", "d" * 64),
            ("disconnects", 5),
            ("records", 8),
        ):
            self.native_run("notification")
            close = json.loads(path.read_bytes())
            target = close["advertising"] if field.startswith("opening") else close
            target[field] = value
            path.write_bytes(canonical(close))
            self.repin(1)
            with self.subTest(field=field), self.assertRaises(EvidenceError):
                self.native_verify()

    def test_native_replay_rejects_missing_progress_and_reused_status_across_batches(
        self,
    ):
        for field, value in (
            ("submitted", 0),
            ("status_sha256", "1" * 64),
            ("sequence", True),
            ("delivery", "indicate"),
        ):
            self.native_run("publish-first")
            board = self.root / "1" / "board.jsonl"
            rows = list(map(json.loads, board.read_bytes().splitlines()))
            target = rows[0] if field == "submitted" else rows[0]["receipt"]
            target[field] = value
            board.write_bytes(b"\n".join(map(canonical, rows)))
            self.repin(1)
            with self.subTest(field=field), self.assertRaises(EvidenceError):
                self.native_verify()

    def test_invalid_sizes_are_rejected_before_any_device_access(self):
        for size, batches in ((0, 1), (101, 1), (1, 0), (1, 11), (True, 1), (1, False)):
            with (
                self.subTest(size=size, batches=batches),
                self.assertRaises(EvidenceError),
            ):
                stream._plan("notification", "a", size, batches)

    def test_missing_or_duplicate_value_cannot_be_repaired_by_new_pins(self):
        path = self.root / "1" / "received.bin"
        raw = path.read_bytes()
        for changed in (
            raw[:-21],
            raw + raw,
            raw[21:] + raw[:21],
            raw[:21] * 2,
            raw[:-1] + b"N",
        ):
            path.write_bytes(changed)
            self.repin(1)
            with self.assertRaises(EvidenceError):
                self.verify()

    def test_failed_confirmation_stale_epoch_and_fabricated_credit_are_rejected(self):
        for mode, field, value in (
            ("indication", "status", [2, 3, 6]),
            ("indication", "trace", [8, 3, 30, 31]),
            ("notification", "status", [True, 2, 6]),
            ("notification", "status", [1, 2, 5]),
            ("notification", "trace", [8, 3, 30, None]),
            ("notification", "trace", [8, 3, 30, 29]),
            ("notification", "trace", [8, 2, 30, 31]),
            ("notification", "trace", [7, 3, 30, 31]),
            ("notification", "trace", [8, 3, 18, 31]),
        ):
            with self.subTest(mode=mode, field=field, value=value):
                self.build(mode)
                path = self.root / "1" / "board.jsonl"
                rows = list(map(json.loads, path.read_bytes().splitlines()))
                rows[0][field] = value
                path.write_bytes(b"\n".join(map(canonical, rows)))
                self.repin(1)
                with self.assertRaises(EvidenceError):
                    self.verify()

    def test_identity_and_close_drift_fail_even_after_repinning(self):
        for name, change in (
            ("binding", {"resource_identity": "jlink:124"}),
            ("binding", {"boot": "2" * 32}),
            ("binding", {"session_id": self.session[0]}),
            ("close", {"idle": 1}),
            ("close", {"generation": 8}),
            ("close", {"restarts": True}),
        ):
            with self.subTest(name=name, change=change):
                self.build("notification")
                path = self.root / "1" / f"{name}.json"
                path.write_bytes(canonical(json.loads(path.read_bytes()) | change))
                self.repin(1)
                with self.assertRaises(EvidenceError):
                    self.verify()

    def test_wrong_handoff_reused_session_and_wrong_store_only_result(self):
        self.build("read-first")
        (self.root / "1" / "reading-1").write_text(self.session[0])
        with self.assertRaises(EvidenceError):
            self.verify()
        self.build("publish-first")
        self.facts[1]["stored"] = [1, 2, 8]
        self.repin(1)
        with self.assertRaises(EvidenceError):
            self.verify()
        self.session[1] = self.session[0]
        self.build("indication")
        with self.assertRaises(EvidenceError):
            self.verify()

    def test_foreign_batch_and_wrong_read_value_fail_even_with_new_pins(self):
        self.facts[1]["attempt_sha256"] = "d" * 64
        self.repin(1)
        with self.assertRaisesRegex(EvidenceError, "foreign batch"):
            self.verify()
        self.build("read-first")
        (self.root / "1" / "expected-read").write_bytes(b"wrong")
        self.repin(1)
        with self.assertRaisesRegex(EvidenceError, "read-only"):
            self.verify()

    def test_new_boot_or_generation_blocks_open(self):
        host = Mock()
        host.capabilities.boot = bytes.fromhex("12" * 16)
        host.state.return_value.generation = 9
        peer = CandidatePeer(Mock(), host, Mock(), self.session[0])
        for boot, generation in (("11" * 16, 9), ("12" * 16, 8)):
            with self.assertRaisesRegex(EvidenceError, "before OPEN"):
                peer.start(expected_boot=boot, expected_generation=generation)
        host.open.assert_not_called()
        host.open_fresh.assert_not_called()

    def test_quarantine_preserves_the_observed_terminal_without_a_second_request(self):
        for stage in (5, 6):
            with self.subTest(stage=stage):
                root = self.root / f"quarantine-{stage}"
                root.mkdir()
                host = Mock()
                host.state.return_value = SimpleNamespace(
                    mode=3,
                    boot=b"a",
                    generation=31,
                    peer=b"p",
                    database_epoch=41,
                    handles=SimpleNamespace(indications=18),
                )
                status = Mock(stage=stage, successful=False)
                status.__iter__ = Mock(return_value=iter([2, stage, 41]))
                host.publication_status.return_value = status
                peer = CandidatePeer(
                    SimpleNamespace(Mode=SimpleNamespace(CONNECTED=3)),
                    host,
                    Mock(),
                    self.session[0],
                    evidence=root,
                )
                with self.assertRaisesRegex(RuntimeError, f"stage {stage}"):
                    peer.publish(
                        "indications", stream.time.monotonic() + 1, value=b"abc"
                    )
                failed = json.loads((root / "failed-publication.json").read_bytes())
                self.assertEqual(
                    failed,
                    {
                        "session_id": self.session[0],
                        "generation": 31,
                        "database_before": 41,
                        "role": "indications",
                        "handle": 18,
                        "value": "616263",
                        "status": [2, stage, 41],
                    },
                )
                host.publish.assert_called_once()
                host.publication_status.assert_called_once()
                self.assertFalse((root / "passed.json").exists())

    def test_failure_after_submit_never_republishes(self):
        host = Mock()
        host.state.return_value = SimpleNamespace(
            mode=3,
            boot=b"a",
            generation=1,
            peer=b"p",
            handles=SimpleNamespace(updates=10),
        )
        peer = CandidatePeer(
            SimpleNamespace(Mode=SimpleNamespace(CONNECTED=3)),
            host,
            Mock(),
            self.session[0],
        )
        with self.assertRaises(TimeoutError):
            peer.publish(
                "updates",
                stream.time.monotonic() + 1,
                value=b"abc",
                submitted=Mock(side_effect=TimeoutError),
            )
        host.publish.assert_called_once()
        host.publication_status.assert_not_called()
