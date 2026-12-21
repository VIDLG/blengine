"""Late stop requests must prevent further coordination writes and acknowledgements."""

import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

from nrfix.testing.direct_fixture_resources import resources, startup_mocks

from tools.scenes import handoffs

from .. import direct_fixture


class CoordinationStopTests(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.resources = self.enterContext(resources([]))
        self.fixture = direct_fixture.DirectFixture(
            "test-port", self.directory / "profile.json"
        )
        self.addCleanup(self.fixture.close_resources)
        self.fixture.withdraw_advertising = Mock()
        self.fixture.resume_advertising = Mock()
        self.fixture.publish_notification = Mock()

    def test_stop_racing_with_peer_return_does_not_restart_or_ack(self) -> None:
        (self.directory / handoffs.Marker.PEER_WITHDRAW).touch()

        def stop_and_return(_seconds: float) -> None:
            self.fixture.request_stop()
            (self.directory / handoffs.Marker.PEER_RETURN).touch()

        with (
            patch.object(direct_fixture.time, "sleep", side_effect=stop_and_return),
            self.assertRaises((RuntimeError, TimeoutError)),
        ):
            self.fixture.run_auto_connect_coordination(self.directory)
        self.fixture.withdraw_advertising.assert_called_once()
        self.fixture.resume_advertising.assert_not_called()
        self.assertFalse(
            (self.directory / handoffs.applied(handoffs.Marker.PEER_RETURN)).exists()
        )

    def test_stop_during_restart_does_not_ack_peer_return(self) -> None:
        for marker in (handoffs.Marker.PEER_WITHDRAW, handoffs.Marker.PEER_RETURN):
            (self.directory / marker).touch()
        self.fixture.resume_advertising.side_effect = lambda **_: (
            self.fixture.request_stop()
        )
        with self.assertRaises((RuntimeError, TimeoutError)):
            self.fixture.run_auto_connect_coordination(self.directory)
        self.fixture.resume_advertising.assert_called_once()
        self.assertFalse(
            (self.directory / handoffs.applied(handoffs.Marker.PEER_RETURN)).exists()
        )

    def _stop_during_idle_poll(self, error: Exception | None = None) -> None:
        handlers = {}

        def poll(_timeout: float) -> None:
            handlers[direct_fixture.signal.SIGTERM]()
            if error is not None:
                raise error

        self.resources.session.pop_event.return_value = None
        self.resources.session.poll_event.side_effect = poll
        with (
            startup_mocks(self.resources, {"updates": 7}),
            patch.object(
                direct_fixture.signal, "signal", side_effect=handlers.__setitem__
            ),
            patch.object(direct_fixture, "DirectFixture", return_value=self.fixture),
            patch("builtins.print"),
        ):
            direct_fixture.serve("test-port", self.directory / "profile.json")

    def test_signal_during_idle_poll_exits_normally(self) -> None:
        self._stop_during_idle_poll()
        self.resources.session.poll_event.assert_called_once_with(0.2)
        self.resources.serial.close.assert_called_once()

    def test_signal_during_idle_poll_preserves_transport_error(self) -> None:
        with self.assertRaisesRegex(OSError, "transport lost"):
            self._stop_during_idle_poll(OSError("transport lost"))
        self.resources.serial.close.assert_called_once()

    def test_shutdown_diagnostics_never_send_a_policy_command(self) -> None:
        fixture = Mock()
        fixture.stop_requested = False

        def request_stop(_timeout: float) -> None:
            fixture.stop_requested = True

        fixture.poll_event.side_effect = request_stop
        with (
            patch.object(direct_fixture, "DirectFixture", return_value=fixture),
            patch.object(direct_fixture.signal, "signal"),
            patch("builtins.print") as output,
        ):
            direct_fixture.serve("test-port", self.directory / "profile.json")
        fixture.advertising_state.assert_not_called()
        self.assertIn("cached=true", output.call_args.args[0])
        fixture.stop.assert_called_once()

    def test_ready_subscription_marker_cannot_override_stop(self) -> None:
        self.fixture.request_stop()
        (self.directory / handoffs.Marker.SUBSCRIPTION_ENABLED).touch()
        with self.assertRaises((RuntimeError, TimeoutError)):
            self.fixture.run_subscription_coordination(self.directory)
        self.fixture.publish_notification.assert_not_called()
        self.assertFalse((self.directory / "value-applied").exists())
