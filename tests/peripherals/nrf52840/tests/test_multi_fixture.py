from __future__ import annotations

import json
import os
import signal
import subprocess
import sys
import tempfile
import unittest
from builtins import BaseExceptionGroup
from pathlib import Path
from types import SimpleNamespace
from typing import TextIO, cast
from unittest.mock import Mock, call, patch

from nrfix import resource_lease
from nrfix.btp.commands import AdvertisingState
from nrfix.fixture import session as fixture_session
from nrfix.fixture.attestation import parse_attestation
from nrfix.fixture.direct import AdvertisingCloseReceipt
from nrfix.profile import multifunction_profile

from tests.peripherals.nrf52840 import (
    desktop_session,
    direct_fixture,
    multi_fixture,
    multi_fixture_peer_loss,
    provider,
)


@patch.dict(os.environ, {}, clear=True)
class MultiFixtureConfigTests(unittest.TestCase):
    def test_live_device_requires_explicit_profile_and_port(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            config = Path(temporary) / "blengine.local.toml"
            for missing, field in (
                ("profile", 'port = "/dev/cu.a"'),
                ("port", 'profile = "a.json"'),
            ):
                config.write_text(
                    f'[peripheral_nrf52840.devices.dk_a]\nprobe_serial = "00123"\n{field}\n',
                    encoding="utf-8",
                )
                with (
                    self.subTest(missing=missing),
                    patch.object(multi_fixture, "LOCAL_CONFIG_PATH", config),
                    self.assertRaisesRegex(
                        multi_fixture.MultiFixtureError, rf"dk_a\.{missing}"
                    ),
                ):
                    multi_fixture.load_devices(names=("dk_a",))

    def test_load_devices_requires_distinct_explicit_mappings(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            profile_a = root / "a.json"
            profile_b = root / "b.json"
            profile_a.write_text("{}", encoding="utf-8")
            profile_b.write_text("{}", encoding="utf-8")
            config = root / "blengine.local.toml"
            config.write_text(
                """
[peripheral_nrf52840.devices.dk_a]
probe_serial = "001000000101"
port = "/dev/cu.a"
profile = "a.json"

[peripheral_nrf52840.devices.dk_b]
probe_serial = "001000000100"
port = "/dev/cu.b"
profile = "b.json"
""",
                encoding="utf-8",
            )
            with (
                patch.object(multi_fixture, "LOCAL_CONFIG_PATH", config),
                patch.object(multi_fixture, "PROJECT_ROOT", root),
            ):
                devices = multi_fixture.load_devices()
                with (
                    patch.dict(
                        os.environ, {"BLENG_NRF52840_DK_B_PROBE_SERIAL": "1000000101"}
                    ),
                    self.assertRaisesRegex(
                        multi_fixture.MultiFixtureError, "probe_serial"
                    ),
                ):
                    multi_fixture.load_devices()
                with (
                    patch.dict(os.environ, {"BLENG_NRF52840_DK_A_PORT": ""}),
                    self.assertRaisesRegex(
                        multi_fixture.MultiFixtureError, "DK_A_PORT"
                    ),
                ):
                    multi_fixture.load_devices()
        self.assertEqual([device.name for device in devices], ["dk_a", "dk_b"])
        self.assertEqual(
            [device.probe_serial for device in devices],
            [
                "001000000101",
                "001000000100",
            ],
        )
        self.assertEqual(
            [device.port for device in devices], ["/dev/cu.a", "/dev/cu.b"]
        )
        self.assertEqual(
            [device.profile.name for device in devices], ["a.json", "b.json"]
        )

    def test_load_devices_can_select_one_explicit_device_for_profile_diagnosis(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            profile = root / "b.json"
            profile.write_text("{}", encoding="utf-8")
            config = root / "blengine.local.toml"
            config.write_text(
                """
[peripheral_nrf52840.devices.dk_b]
probe_serial = "001000000100"
port = "/dev/cu.b"
profile = "b.json"
""",
                encoding="utf-8",
            )
            with (
                patch.object(multi_fixture, "LOCAL_CONFIG_PATH", config),
                patch.object(multi_fixture, "PROJECT_ROOT", root),
            ):
                devices = multi_fixture.load_devices(names=("dk_b",))
        self.assertEqual([device.name for device in devices], ["dk_b"])

    def test_load_devices_rejects_duplicate_ports(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for name in ("a.json", "b.json"):
                (root / name).write_text("{}", encoding="utf-8")
            config = root / "blengine.local.toml"
            config.write_text(
                """
[peripheral_nrf52840.devices.dk_a]
probe_serial = "00123"
port = "/dev/cu.same"
profile = "a.json"

[peripheral_nrf52840.devices.dk_b]
probe_serial = "00456"
port = "/dev/cu.same"
profile = "b.json"
""",
                encoding="utf-8",
            )
            with (
                patch.object(multi_fixture, "LOCAL_CONFIG_PATH", config),
                patch.object(multi_fixture, "PROJECT_ROOT", root),
                self.assertRaisesRegex(
                    multi_fixture.MultiFixtureError, "ports must be distinct"
                ),
            ):
                multi_fixture.load_devices()


class MultiFixtureControllerTests(unittest.TestCase):
    def test_single_device_requires_explicit_opt_in(self) -> None:
        device = multi_fixture.DeviceConfig("dk_b", "b", "/dev/b", Path("b.json"))
        with self.assertRaisesRegex(multi_fixture.MultiFixtureError, "at least two"):
            multi_fixture.MultiFixtureController((device,))
        controller = multi_fixture.MultiFixtureController(
            (device,), allow_single_device=True
        )
        self.assertEqual(controller.devices, (device,))

    def test_usb_serial_must_match_configured_padding_exactly(self) -> None:
        device = multi_fixture.DeviceConfig("dk_a", "00123", "/dev/a", Path("a.json"))
        with self.assertRaisesRegex(
            multi_fixture.MultiFixtureError, "mapping mismatch"
        ):
            multi_fixture._validate_discovered_mappings((device,), {"/dev/a": "123"})

    def test_port_serial_mismatch_fails_closed(self) -> None:
        devices = (
            multi_fixture.DeviceConfig("dk_a", "serial-a", "/dev/a", Path("a.json")),
            multi_fixture.DeviceConfig("dk_b", "serial-b", "/dev/b", Path("b.json")),
        )
        with self.assertRaisesRegex(
            multi_fixture.MultiFixtureError, "mapping mismatch"
        ):
            multi_fixture._validate_discovered_mappings(
                devices, {"/dev/a": "serial-a", "/dev/b": "wrong"}
            )

    def test_controller_keeps_failed_stop_owned_for_retry(self) -> None:
        devices = (
            multi_fixture.DeviceConfig("dk_a", "a", "/dev/a", Path("a.json")),
            multi_fixture.DeviceConfig("dk_b", "b", "/dev/b", Path("b.json")),
        )
        first = SimpleNamespace(config=devices[0])
        second = SimpleNamespace(config=devices[1])
        controller = multi_fixture.MultiFixtureController(devices)
        controller._owned.extend((first, second))
        with (
            patch.object(
                multi_fixture,
                "_stop_process",
                side_effect=[multi_fixture.MultiFixtureError("still alive"), None],
            ) as stop,
            self.assertRaisesRegex(multi_fixture.MultiFixtureError, "still alive"),
        ):
            controller.stop()
        self.assertEqual(stop.call_args_list, [call(second), call(first)])
        self.assertEqual(controller.owned, (second,))

    def test_check_health_reports_child_failure_with_log_tail(self) -> None:
        device = multi_fixture.DeviceConfig("dk_b", "b", "/dev/b", Path("b.json"))
        with tempfile.TemporaryDirectory() as temporary:
            log_path = Path(temporary) / "dk_b.log"
            log_path.write_text("subscription timeout\n", encoding="utf-8")
            process = cast(
                subprocess.Popen[str], cast(object, SimpleNamespace(poll=lambda: 2))
            )
            owned = multi_fixture._OwnedProcess(
                config=device,
                log_path=log_path,
                process=process,
                pid=1,
                pgid=1,
            )
            controller = multi_fixture.MultiFixtureController(
                (device,), allow_single_device=True
            )
            controller._owned.append(owned)
            with self.assertRaisesRegex(
                multi_fixture.MultiFixtureError,
                r"(?s)dk_b fixture exited with status 2:.*subscription timeout",
            ):
                controller.check_health()

    def test_stop_device_releases_only_the_selected_fixture(self) -> None:
        devices = (
            multi_fixture.DeviceConfig("dk_a", "a", "/dev/a", Path("a.json")),
            multi_fixture.DeviceConfig("dk_b", "b", "/dev/b", Path("b.json")),
        )
        first = SimpleNamespace(config=devices[0])
        second = SimpleNamespace(config=devices[1])
        controller = multi_fixture.MultiFixtureController(devices)
        controller._owned.extend((first, second))
        with patch.object(multi_fixture, "_stop_process") as stop_process:
            controller.stop_device("dk_a")
        stop_process.assert_called_once_with(first)
        self.assertEqual(controller.owned, (second,))


class MultiFixtureSessionTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        config = self.root / "blengine.local.toml"
        config.write_text(
            "".join(
                f'[peripheral_nrf52840.devices.dk_{slot}]\nprobe_serial = "00{serial}"\n'
                f'port = "/dev/fake-{slot}"\n'
                f'profile = "tests/peripherals/nrf52840/firmware/profiles/multifunction-rf-v2-{slot}.json"\n'
                for slot, serial in (("a", 123), ("b", 456))
            ),
            encoding="utf-8",
        )
        self.enterContext(patch.dict(os.environ, {}, clear=True))
        self.enterContext(patch.object(multi_fixture, "LOCAL_CONFIG_PATH", config))
        self.devices = multi_fixture.load_devices()
        self.identities = {"/dev/fake-a": "jlink:123", "/dev/fake-b": "jlink:456"}
        self.enterContext(
            patch.object(
                fixture_session,
                "identity_for_port",
                side_effect=self.identities.__getitem__,
            )
        )
        self.usb = self.enterContext(
            patch.object(
                resource_lease,
                "identity_for_port",
                side_effect=self.identities.__getitem__,
            )
        )
        self.mapping = self.enterContext(
            patch.object(multi_fixture, "validate_device_mappings")
        )
        self.spawn = self.enterContext(
            patch.object(subprocess, "Popen", side_effect=self.launch)
        )
        self.enterContext(
            patch.object(
                provider, "_fixture_state", return_value=provider._PROCESS_RUNNING
            )
        )
        self.stop = self.enterContext(
            patch.object(provider, "stop_fixture_group", side_effect=self.stop_child)
        )
        self.started: list[fixture_session.FixtureSession] = []
        self.exit_status = 0
        self.foreign_receipt = False

    def requests(self) -> dict[str, Path]:
        return {
            f"dk_{slot}": desktop_session.mint(
                desktop_session.resolve_inputs(multi_fixture.LOCAL_CONFIG_PATH, slot),
                root=self.root,
                advertising_policy="persistent",
            ).request_path
            for slot in ("a", "b")
        }

    def stop_child(self, *args: object, process: Mock) -> None:
        process.returncode = self.exit_status

    def launch(self, command: list[str], *, stdout: TextIO, **kwargs: object) -> Mock:
        plan = fixture_session.load_session(
            Path(command[command.index("--fixture-request") + 1])
        )
        self.assertEqual(command[command.index("--port") + 1], plan.port)
        self.started.append(plan)
        pid = 43000 + len(self.started)
        receipt_pid = (
            pid + 10 if self.foreign_receipt and plan.port == "/dev/fake-b" else pid
        )
        installed = json.loads((plan.root / fixture_session.CONTRACT_NAME).read_bytes())
        installed.pop("fixture_role")
        # Produce a real receipt from a fake vendor reply, without a transport or lease.
        with (
            patch.object(
                fixture_session.VendorCommands,
                "read_image_attestation",
                return_value=parse_attestation(installed),
            ),
            patch.object(os, "getpid", return_value=receipt_pid),
            patch.object(os, "getpgid", return_value=receipt_pid),
        ):
            fixture_session.attest_session(
                plan,
                Mock(),
                lease=Mock(identity=plan.resource_identity),
                port=plan.port,
            )
        stdout.write(provider.READY_MARKER + "\n")
        stdout.flush()
        process = Mock(pid=pid, returncode=None)
        process.poll.side_effect = lambda: process.returncode
        return process

    def assert_rejected_before_usb(
        self, requests: dict[str, Path] | None, message: str
    ) -> None:
        controller = multi_fixture.MultiFixtureController(work_root=self.root)
        with self.assertRaisesRegex(multi_fixture.MultiFixtureError, message):
            controller.start(fixture_requests=requests)
        with self.assertRaisesRegex(multi_fixture.MultiFixtureError, message):
            multi_fixture.start_detached(work_root=self.root, fixture_requests=requests)
        self.mapping.assert_not_called()
        self.spawn.assert_not_called()
        self.assertFalse(multi_fixture._state_path(self.root).exists())

    def test_every_device_needs_its_own_request_before_usb(self) -> None:
        requests = self.requests()
        for invalid in (
            None,
            {},
            {"dk_a": requests["dk_a"]},
            {**requests, "dk_c": self.root},
        ):
            with self.subTest(requests=invalid):
                self.assert_rejected_before_usb(invalid, "fixture request")
        self.assert_rejected_before_usb(
            {**requests, "dk_b": requests["dk_a"]}, "dk_b.*port"
        )
        self.assert_rejected_before_usb(
            {**requests, "dk_b": self.root / "missing"}, "dk_b.*invalid"
        )

    def test_single_device_opt_in_still_needs_its_own_request(self) -> None:
        controller = multi_fixture.MultiFixtureController(
            self.devices[:1], work_root=self.root, allow_single_device=True
        )
        with self.assertRaisesRegex(multi_fixture.MultiFixtureError, "fixture request"):
            controller.start()
        self.mapping.assert_not_called()
        self.spawn.assert_not_called()
        controller.start(fixture_requests={"dk_a": self.requests()["dk_a"]})
        controller.stop()
        self.assertEqual([plan.port for plan in self.started], [self.devices[0].port])

    def test_cli_requires_requests_for_start_and_serve(self) -> None:
        for args in (
            ["start"],
            ["serve", "--port", "/dev/fake-a", "--profile", "a.json"],
        ):
            with (
                self.subTest(args=args),
                patch.object(sys, "argv", ["multi_fixture", *args]),
                self.assertRaises(SystemExit) as caught,
            ):
                multi_fixture.parse_args()
            self.assertEqual(caught.exception.code, 2)

    def test_second_device_physical_identity_and_profile_are_checked_before_launch(
        self,
    ) -> None:
        self.identities["/dev/fake-b"] = "jlink:789"
        requests = self.requests()
        self.assert_rejected_before_usb(requests, "dk_b.*identity")
        profile = self.root / "other.json"
        profile.write_bytes(self.devices[0].profile.read_bytes())
        with patch.dict(
            os.environ,
            {
                "BLENG_NRF52840_DK_B_PROBE_SERIAL": "00789",
                "BLENG_NRF52840_DK_B_PROFILE": str(profile),
            },
        ):
            self.assert_rejected_before_usb(requests, "dk_b.*different profile")

    def test_existing_proof_blocks_the_entire_pair_and_is_preserved(self) -> None:
        requests = self.requests()
        receipt = fixture_session.load_session(requests["dk_b"]).receipt_path
        receipt.write_bytes(b"previous proof")
        self.assert_rejected_before_usb(requests, "dk_b.*receipt")
        self.assertEqual(receipt.read_bytes(), b"previous proof")

    def test_only_selected_peer_waits_for_fault_handoff(self) -> None:
        controller = multi_fixture.MultiFixtureController(work_root=self.root)
        with self.assertRaisesRegex(multi_fixture.MultiFixtureError, "unknown"):
            controller.start(coordination_root=self.root, coordination_device="dk_c")
        with self.assertRaisesRegex(multi_fixture.MultiFixtureError, "requires"):
            controller.start(coordination_device="dk_a")
        with self.assertRaisesRegex(multi_fixture.MultiFixtureError, "requires"):
            controller.start(coordination_mode="persistent-peer-loss")
        with self.assertRaisesRegex(multi_fixture.MultiFixtureError, "unsupported"):
            controller.start(
                coordination_mode="unknown-mode", coordination_root=self.root
            )
        requests = self.requests()
        controller.start(
            fixture_requests=requests,
            coordination_root=self.root,
            coordination_device="dk_a",
            coordination_mode="passive-disconnect",
        )
        controller.stop()
        first, second = [entry.args[0] for entry in self.spawn.call_args_list]
        self.assertIn(str(self.root / "dk_a"), first)
        self.assertIn("passive-disconnect", first)
        self.assertNotIn("--coordination-path", second)
        self.assertEqual(
            [plan.request_path for plan in self.started], list(requests.values())
        )

    def test_start_is_failure_atomic_when_second_device_is_not_ready(self) -> None:
        controller = multi_fixture.MultiFixtureController(work_root=self.root)
        with (
            patch.object(
                multi_fixture,
                "_wait_ready",
                side_effect=[None, multi_fixture.MultiFixtureError("dk_b not ready")],
            ),
            self.assertRaisesRegex(multi_fixture.MultiFixtureError, "dk_b not ready"),
        ):
            controller.start(fixture_requests=self.requests())
        self.assertEqual(controller.owned, ())
        self.assertEqual(
            [entry.args[0] for entry in self.stop.call_args_list], [43002, 43001]
        )

    def test_readiness_uses_fresh_one_shot_sessions_and_removes_only_its_run(
        self,
    ) -> None:
        previous = self.root / "readiness-previous"
        previous.mkdir()
        for _ in range(2):
            multi_fixture.readiness(work_root=self.root)
        self.assertEqual(
            [plan.port for plan in self.started], list(self.identities) * 2
        )
        self.assertEqual(
            {plan.advertising_policy for plan in self.started}, {"one-shot"}
        )
        self.assertEqual(len({plan.session_id for plan in self.started}), 4)
        self.assertEqual(self.stop.call_count, 4)
        self.assertEqual(list(self.root.glob("readiness-*")), [previous])

    def test_readiness_rolls_back_both_devices_on_foreign_second_receipt(self) -> None:
        self.foreign_receipt = True
        with self.assertRaisesRegex(multi_fixture.MultiFixtureError, "dk_b.*receipt"):
            multi_fixture.readiness(work_root=self.root)
        self.assertEqual(
            [entry.args[0] for entry in self.stop.call_args_list], [43002, 43001]
        )
        self.assertTrue(all(plan.receipt_path.exists() for plan in self.started))

    def test_readiness_preserves_logs_on_bad_exit(self) -> None:
        self.exit_status = 2
        with self.assertRaisesRegex(multi_fixture.MultiFixtureError, "exit failed"):
            multi_fixture.readiness(work_root=self.root)
        self.assertEqual(self.stop.call_count, 2)
        self.assertEqual(len(list(self.root.glob("readiness-*/*.log"))), 2)

    def test_detached_pair_requires_live_proof_before_publishing_state(self) -> None:
        self.foreign_receipt = True
        with self.assertRaisesRegex(multi_fixture.MultiFixtureError, "dk_b.*receipt"):
            multi_fixture.start_detached(
                work_root=self.root, fixture_requests=self.requests()
            )
        self.assertEqual(self.stop.call_count, 2)
        self.assertFalse(multi_fixture._state_path(self.root).exists())

    def test_detached_rollback_retains_only_unverified_peers_and_both_failures(
        self,
    ) -> None:
        failure = multi_fixture.MultiFixtureError("dk_b readiness failed")
        cleanup = multi_fixture.MultiFixtureError("dk_b did not exit")
        self.stop.side_effect = [cleanup, None]
        with (
            patch.object(multi_fixture, "_wait_ready", side_effect=[None, failure]),
            self.assertRaises(BaseExceptionGroup) as caught,
        ):
            multi_fixture.start_detached(
                work_root=self.root, fixture_requests=self.requests()
            )
        self.assertEqual(caught.exception.exceptions, (failure, cleanup))
        self.assertEqual(
            [entry.args[0] for entry in self.stop.call_args_list], [43002, 43001]
        )
        self.assertEqual(
            [entry["name"] for entry in multi_fixture._read_state(self.root)], ["dk_b"]
        )

    def test_serve_requires_matching_request_before_direct_start(self) -> None:
        first, second = self.devices
        path = self.requests()[first.name]
        with patch.object(direct_fixture, "serve") as serve:
            with self.assertRaisesRegex(
                multi_fixture.MultiFixtureError, "fixture-request"
            ):
                multi_fixture.serve(first.port, first.profile)
            with self.assertRaisesRegex(multi_fixture.MultiFixtureError, "port"):
                multi_fixture.serve(second.port, first.profile, path)
            with self.assertRaisesRegex(multi_fixture.MultiFixtureError, "profile"):
                multi_fixture.serve(first.port, second.profile, path)
            self.usb.assert_not_called()
            with (
                patch.dict(self.identities, {first.port: "jlink:999"}),
                self.assertRaisesRegex(multi_fixture.MultiFixtureError, "identity"),
            ):
                multi_fixture.serve(first.port, first.profile, path)
            serve.assert_not_called()
            command = multi_fixture._fixture_command(first, path)
            with patch.object(sys, "argv", command[2:]):
                self.assertEqual(multi_fixture.main(), 0)
            session = fixture_session.load_session(path)
            serve.assert_called_once_with(
                first.port,
                session.profile_path,
                None,
                "notification",
                fixture_session=session,
            )


class PersistentPeerLossTests(unittest.TestCase):
    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.fixture = Mock()
        self.peer = bytes.fromhex("01010203040506")
        self.fixture.observed_peers.return_value = {("060504030201", 1)}
        self.fixture.single_observed_peer.return_value = self.peer
        self.fixture.drop_peer.return_value = self.peer
        self.before = AdvertisingState(1, "persistent", True, False, 523, 0, 0)

    def serve(self, signum: int | None = None) -> None:
        session = SimpleNamespace(
            advertising_policy="persistent",
            port="test",
            profile_path=self.root / "profile",
            profile_plan=multifunction_profile("a"),
            session_id="session",
        )
        handlers = {}
        with (
            patch.object(
                multi_fixture_peer_loss, "DirectFixture", return_value=self.fixture
            ),
            patch.object(signal, "signal", side_effect=handlers.__setitem__),
            patch.object(multi_fixture_peer_loss.time, "sleep"),
            patch.object(multi_fixture_peer_loss.time, "monotonic", return_value=100.0),
        ):
            if signum is not None:
                self.fixture.drain_events.side_effect = lambda: handlers[signum](
                    signum, None
                )
            multi_fixture_peer_loss.serve(session, self.root / "coordination", "ready")

    def test_interruption_settles_disconnect_before_passive_close(self) -> None:
        self.fixture.stop_advertising_and_close.return_value = AdvertisingCloseReceipt(
            "session", "jlink:1", "nonce", 1024, 0
        )
        with self.assertRaisesRegex(TimeoutError, "waiting for"):
            self.serve(signal.SIGTERM)
        self.fixture.assert_has_calls(
            [
                call.settle_no_peer(deadline=110.0),
                call.stop_advertising_and_close(deadline=110.0),
            ]
        )
        self.assertTrue((self.root / "coordination/close.json").is_file())
        self.fixture.stop.assert_not_called()

    def test_interrupted_settle_preserves_primary_and_local_release_failures(
        self,
    ) -> None:
        settle = KeyboardInterrupt()
        release = RuntimeError("lease release")
        self.fixture.settle_no_peer.side_effect = settle
        self.fixture.close_resources.side_effect = release
        with self.assertRaises(BaseExceptionGroup) as caught:
            self.serve(signal.SIGINT)
        primary, *cleanup = caught.exception.exceptions
        self.assertIsInstance(primary, TimeoutError)
        self.assertEqual(cleanup, [settle, release])
        self.fixture.stop_advertising_and_close.assert_not_called()
        self.fixture.close_resources.assert_called_once_with()
        self.fixture.stop.assert_not_called()
        self.assertFalse((self.root / "coordination/close.json").exists())

    def test_passive_close_failure_preserves_interrupted_handoff(self) -> None:
        close = RuntimeError("passive close refused")
        self.fixture.stop_advertising_and_close.side_effect = close
        with self.assertRaises(BaseExceptionGroup) as caught:
            self.serve(signal.SIGTERM)
        primary, cleanup = caught.exception.exceptions
        self.assertIsInstance(primary, TimeoutError)
        self.assertIs(cleanup, close)
        self.fixture.close_resources.assert_called_once_with()
        self.assertFalse((self.root / "coordination/close.json").exists())

    def test_replacement_after_subscription_is_never_disconnected(self) -> None:
        directory = self.root / "coordination"

        def ready(**kwargs):
            (directory / "subscription-enabled").touch()
            (directory / "connected").touch()

        self.fixture.start.side_effect = ready
        self.fixture.single_observed_peer.side_effect = [self.peer, bytes(7)]
        self.fixture.advertising_state.return_value = self.before
        self.fixture.stop_advertising_and_close.return_value = AdvertisingCloseReceipt(
            "session", "jlink:1", "nonce", 1024, 0
        )
        with self.assertRaisesRegex(RuntimeError, "changed since subscription"):
            self.serve()
        self.fixture.publish_notification.assert_called_once_with("updates")
        self.fixture.drop_peer.assert_not_called()
        self.assertFalse((directory / "fault-triggered").exists())
        self.assertTrue((directory / "close.json").is_file())

    def test_different_drop_receipt_cannot_publish_fault_or_recovery(self) -> None:
        self.fixture.advertising_state.return_value = self.before
        self.fixture.drop_peer.return_value = bytes(7)
        with self.assertRaisesRegex(RuntimeError, "dropped a different"):
            multi_fixture_peer_loss.drop_and_confirm_resume(
                self.fixture, self.root, expected_peer=self.peer
            )
        self.fixture.drop_peer.assert_called_once_with(expected_peer=self.peer)
        for name in ("fault-triggered", "resume.json", "recovery-ready"):
            self.assertFalse((self.root / name).exists())

    def test_waits_for_firmware_only_resume_after_disconnect(self) -> None:
        self.fixture.advertising_state.side_effect = [
            self.before,
            self.before,
            AdvertisingState(1, "persistent", True, True, 524, 0, 0),
        ]
        multi_fixture_peer_loss.drop_and_confirm_resume(
            self.fixture, self.root, expected_peer=self.peer
        )
        self.fixture.drop_peer.assert_called_once_with(expected_peer=self.peer)
        self.fixture.resume_advertising.assert_not_called()
        self.fixture._start_advertising.assert_not_called()
        self.fixture.settle_no_peer.assert_called_once()
        self.assertTrue((self.root / "recovery-ready").is_file())

    def test_dk_a_resume_error_never_publishes_ready_or_retries(self) -> None:
        # DK-A, peer-loss-0ddb658d: an accepted host start masked firmware -ENOMEM.
        self.fixture.advertising_state.side_effect = [
            self.before,
            AdvertisingState(1, "persistent", True, False, 523, 1, -12),
        ]
        with self.assertRaisesRegex(RuntimeError, "-12"):
            multi_fixture_peer_loss.drop_and_confirm_resume(
                self.fixture, self.root, expected_peer=self.peer
            )
        self.fixture.drop_peer.assert_called_once_with(expected_peer=self.peer)
        self.fixture.resume_advertising.assert_not_called()
        self.assertFalse((self.root / "recovery-ready").exists())

    def test_advertising_bit_without_fresh_restart_is_insufficient(self) -> None:
        self.fixture.advertising_state.side_effect = [
            self.before,
            AdvertisingState(1, "persistent", True, True, 523, 0, 0),
        ]
        with (
            patch.object(multi_fixture_peer_loss.time, "monotonic", side_effect=[1, 5]),
            self.assertRaisesRegex(RuntimeError, "unconfirmed"),
        ):
            multi_fixture_peer_loss.drop_and_confirm_resume(
                self.fixture, self.root, expected_peer=self.peer
            )
        self.assertFalse((self.root / "recovery-ready").exists())

    def test_absent_peer_does_not_trigger_gap_drop(self) -> None:
        self.fixture.observed_peers.return_value = set()
        self.fixture.advertising_state.return_value = self.before
        with self.assertRaisesRegex(RuntimeError, "connected persistent peer"):
            multi_fixture_peer_loss.drop_and_confirm_resume(
                self.fixture, self.root, expected_peer=self.peer
            )
        self.fixture.drop_peer.assert_not_called()


class MultiFixturePairStateTests(unittest.TestCase):
    """The detached pair's state file: parse, report, refuse, never signal a stranger."""

    def test_fixture_request_names_are_explicit_and_unique(self) -> None:
        parsed = multi_fixture.parse_fixture_requests(
            ["dk_a=/tmp/a.json", "dk_b=/tmp/b.json"]
        )
        self.assertEqual(
            parsed, {"dk_a": Path("/tmp/a.json"), "dk_b": Path("/tmp/b.json")}
        )
        for bad in (["dk_c=/tmp/c.json"], ["/tmp/a.json"], ["dk_a="], ["dk_a = x"]):
            with (
                self.subTest(value=bad),
                self.assertRaises(multi_fixture.MultiFixtureError),
            ):
                multi_fixture.parse_fixture_requests(bad)
        with self.assertRaisesRegex(multi_fixture.MultiFixtureError, "duplicate"):
            multi_fixture.parse_fixture_requests(
                ["dk_a=/tmp/a.json", "dk_a=/tmp/b.json"]
            )

    def test_state_round_trip_and_malformed_documents_fail_closed(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            device = multi_fixture.DeviceConfig("dk_a", "a", "/dev/a", Path("a.json"))
            owned = multi_fixture._OwnedProcess(
                device,
                root / "dk_a.log",
                cast(subprocess.Popen[str], Mock()),
                os.getpid(),
                os.getpgid(0),
            )
            multi_fixture._write_state(root, (owned,))
            entries = multi_fixture._read_state(root)
            self.assertEqual(entries[0]["name"], "dk_a")
            self.assertEqual(entries[0]["pid"], os.getpid())
            state = multi_fixture._state_path(root)
            state.write_text('{"schema_version": 99, "devices": []}', encoding="utf-8")
            with self.assertRaisesRegex(multi_fixture.MultiFixtureError, "malformed"):
                multi_fixture._read_state(root)

    def test_status_reports_a_dead_peer_without_signalling_anything(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            device = multi_fixture.DeviceConfig("dk_a", "a", "/dev/a", Path("a.json"))
            owned = multi_fixture._OwnedProcess(
                device,
                root / "dk_a.log",
                cast(subprocess.Popen[str], Mock()),
                2**22 + 12345,
                2**22 + 12345,
            )
            multi_fixture._write_state(root, (owned,))
            self.assertEqual(multi_fixture.status_detached(work_root=root), 1)

    def test_stop_forgets_a_dead_pair_and_refuses_a_changed_process_group(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            device = multi_fixture.DeviceConfig("dk_a", "a", "/dev/a", Path("a.json"))
            gone = multi_fixture._OwnedProcess(
                device,
                root / "dk_a.log",
                cast(subprocess.Popen[str], Mock()),
                2**22 + 12345,
                2**22 + 12345,
            )
            multi_fixture._write_state(root, (gone,))
            multi_fixture.stop_detached(work_root=root)
            self.assertFalse(multi_fixture._state_path(root).exists())
            self.assertIn(
                "absent",
                self._capture(lambda: multi_fixture.stop_detached(work_root=root)),
            )
            # Our own pid is alive but in a different group than the record claims.
            stranger = multi_fixture._OwnedProcess(
                device,
                root / "dk_a.log",
                cast(subprocess.Popen[str], Mock()),
                os.getpid(),
                os.getpgid(0) + 1,
            )
            multi_fixture._write_state(root, (stranger,))
            with self.assertRaisesRegex(
                multi_fixture.MultiFixtureError, "process group"
            ):
                multi_fixture.stop_detached(work_root=root)
            self.assertTrue(multi_fixture._state_path(root).exists())

    def test_detached_stop_rechecks_group_and_confirms_exit_after_kill(self) -> None:
        pid = 43210
        for reason, groups, expected_signals in (
            ("changed group", [pid, pid + 1], [signal.SIGTERM]),
            ("changed before kill", [pid, pid, pid + 1], [signal.SIGTERM]),
            ("survived kill", [pid] * 4, [signal.SIGTERM, signal.SIGKILL]),
            ("unknown owner", [PermissionError()], []),
            ("leader gone but group alive", [ProcessLookupError()], []),
        ):
            with (
                self.subTest(reason=reason),
                tempfile.TemporaryDirectory() as temporary,
                patch.object(os, "getpgid", side_effect=groups),
                patch.object(provider, "_verify_launch"),
                patch.object(os, "killpg") as killpg,
                patch.object(os, "kill") as kill,
            ):
                root = Path(temporary)
                self._record_pair(root, pid)
                state = multi_fixture._state_path(root)
                original = state.read_bytes()
                with self.assertRaisesRegex(multi_fixture.MultiFixtureError, "dk_a"):
                    multi_fixture.stop_detached(work_root=root, stop_timeout=0)
                self.assertEqual(state.read_bytes(), original)
                self.assertEqual(
                    [c for c in killpg.call_args_list if c.args[1]],
                    [call(pid, sig) for sig in expected_signals],
                )
                kill.assert_not_called()

    @staticmethod
    def _record_pair(root: Path, *pids: int) -> None:
        owned = []
        for name, pid in zip(("dk_a", "dk_b"), pids, strict=False):
            device = multi_fixture.DeviceConfig(name, name, name, root / f"{name}.json")
            owned.append(
                multi_fixture._OwnedProcess(
                    device, root / f"{name}.log", Mock(), pid, pid, "abcd" * 8
                )
            )
        multi_fixture._write_state(root, owned)

    def test_detached_stop_checks_launch_again_and_waits_for_group_exit(self) -> None:
        pid = 43210
        matching = (
            b"python -m tests.peripherals.nrf52840.multi_fixture serve --fixture-launch="
            + b"abcd" * 8
        )
        for changed in (False, True):
            with (
                self.subTest(changed=changed),
                tempfile.TemporaryDirectory() as temporary,
                patch.object(
                    os, "getpgid", side_effect=[pid] * 5 + [ProcessLookupError()]
                ),
                patch.object(
                    os, "killpg", side_effect=[None, None, ProcessLookupError()]
                ) as killpg,
                patch.object(
                    provider.subprocess,
                    "run",
                    side_effect=[
                        SimpleNamespace(returncode=0, stdout=matching),
                        SimpleNamespace(
                            returncode=0, stdout=b"stranger" if changed else matching
                        ),
                    ],
                ) as inspect,
            ):
                root = Path(temporary)
                self._record_pair(root, pid)
                if changed:
                    with self.assertRaisesRegex(
                        multi_fixture.MultiFixtureError, "launch identity mismatch"
                    ):
                        multi_fixture.stop_detached(work_root=root, stop_timeout=0)
                    killpg.assert_called_once_with(pid, signal.SIGTERM)
                else:
                    multi_fixture.stop_detached(work_root=root, stop_timeout=0)
                    self.assertEqual(
                        killpg.call_args_list,
                        [
                            call(pid, signal.SIGTERM),
                            call(pid, signal.SIGKILL),
                            call(pid, 0),
                        ],
                    )
                self.assertEqual(inspect.call_count, 2)
                self.assertEqual(multi_fixture._state_path(root).exists(), changed)

    def test_detached_stop_preserves_replacement_record(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self._record_pair(root, 43210)
            state = multi_fixture._state_path(root)

            def replace_state(*args: object, **kwargs: object) -> None:
                state.unlink()
                self._record_pair(root, 43211)

            with (
                patch.object(provider, "stop_fixture_group", side_effect=replace_state),
                self.assertRaisesRegex(
                    multi_fixture.MultiFixtureError, "identity changed"
                ),
            ):
                multi_fixture.stop_detached(work_root=root)
            self.assertEqual(multi_fixture._read_state(root)[0]["pid"], 43211)

    def test_detached_stop_reports_all_failed_peers_and_keeps_state(self) -> None:
        with (
            tempfile.TemporaryDirectory() as temporary,
            patch.object(
                provider,
                "stop_fixture_group",
                side_effect=[
                    PermissionError("denied"),
                    provider.Nrf52840Error("still running"),
                ],
            ) as stop,
        ):
            root = Path(temporary)
            self._record_pair(root, 43210, 43211)
            with self.assertRaisesRegex(
                multi_fixture.MultiFixtureError, "dk_a: denied.*dk_b: still running"
            ):
                multi_fixture.stop_detached(work_root=root)
            self.assertEqual(stop.call_count, 2)
            self.assertTrue(multi_fixture._state_path(root).exists())

    def test_invalid_pair_ids_cannot_address_the_current_process_group(self) -> None:
        for pid in (-1, 0, 1, os.getpgrp()):
            with (
                self.subTest(pid=pid),
                tempfile.TemporaryDirectory() as temporary,
                patch.object(os, "killpg") as signal_group,
            ):
                root = Path(temporary)
                self._record_pair(root, pid)
                with self.assertRaises(multi_fixture.MultiFixtureError):
                    multi_fixture.stop_detached(work_root=root, stop_timeout=0)
                signal_group.assert_not_called()
                self.assertTrue(multi_fixture._state_path(root).exists())

    def test_start_refuses_when_a_pair_is_already_recorded(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            multi_fixture._state_path(root).write_text("{}", encoding="utf-8")
            with self.assertRaisesRegex(
                multi_fixture.MultiFixtureError, "already recorded"
            ):
                multi_fixture.start_detached(work_root=root)

    @staticmethod
    def _capture(call: object) -> str:
        import contextlib
        import io

        buffer = io.StringIO()
        with contextlib.redirect_stdout(buffer):
            cast(object, call)()
        return buffer.getvalue()


if __name__ == "__main__":
    unittest.main()
