"""Standalone, opt-in Tauri iOS restoration experiment. Never a scene or release gate."""

from __future__ import annotations

import argparse
import plistlib
import signal
import sys
import time
import uuid
from collections.abc import Sequence
from contextlib import ExitStack
from copy import deepcopy
from dataclasses import asdict
from pathlib import Path
from typing import Any

from tests.peripherals.nrftest_fixture import fixture_session
from tests.peripherals.nrftest_fixture import profile as nrf_profile

from tools.io import evidence_io
from tools.io.capture import publish_new_json
from tools.platform.ios import app_ipc, sdk
from tools.platform.ios.app_artifact import fingerprint
from tools.rf import ios_runner, probe, probe_tauri
from tools.rf.probe_fixture import Peer, prepare_peers, start_peer

Document = dict[str, Any]
ARM = "Documents/bleng-restoration-arm.json"


def _arguments(argv: Sequence[str] | None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="python -m tools.rf.probe_ios_restore", allow_abbrev=False
    )
    for option, value in (
        ("surface", "tauri"),
        ("platform", "ios"),
        ("probe", "restore"),
    ):
        parser.add_argument(f"--{option}", choices=[value], required=True)
    parser.add_argument("--device", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--timeout", type=float, default=360.0)
    parser.add_argument("--dk-a-identity", required=True)
    parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--app-tree-sha256", required=True)
    for action in ("install", "fixture-start", "owned-crash"):
        parser.add_argument(f"--authorize-{action}", action="store_true", required=True)
    args = parser.parse_args(argv)
    if not 0 < args.timeout <= 2400:
        parser.error("timeout must be positive and at most 2400 seconds")
    args.output = args.output.absolute()
    return args


def _plan(run_id: str, profile: nrf_profile.ProfilePlan | None = None) -> Document:
    if profile is None:
        profile = nrf_profile.multifunction_profile("a")
    plan = probe_tauri.build_plan("permission", run_id, {"a": profile})
    steps = plan["steps"]
    connect = next(s for s in steps if s.get("text") == "Connect")
    prefix = steps[: steps.index(connect)]
    if (
        connect.get("within_text") != profile.local_name
        or prefix[-1].get("contains") != connect["within_text"]
    ):
        raise ValueError("expected DK-A scan and connect selectors")
    pending = {"id": "pending-operation", "count": 1, "contains": "connecting"}
    plan.update(
        scene="ios-pending-connect-restore",
        steps=[
            # The crash interrupts deletion by the formal plan watcher. A later
            # launch must stop before scanning without this run's fresh ack.
            {"op": "handoff", "action": "hold-arm", "timeout_ms": 10000},
            *prefix,
            {"op": "wait", "id": "connection", "count": 0},
            {"op": "wait", "id": "pending-operation", "count": 0},
            {"op": "handoff", "action": "withdraw", "timeout_ms": 30000},
            connect,
            {"op": "wait", **pending, "timeout_ms": 2000},
            {"op": "still", **pending, "for": 0.4},
            {"op": "background", "for": 0.2, "timeout_ms": 30000},
        ],
    )
    return plan


def _process(rows: Any, original: sdk.IosAppIdentity) -> int | None:
    """A second copy, changed container, or reused PID invalidates the experiment."""
    if type(rows) is not list or not rows:
        raise RuntimeError("missing iOS process inventory")
    expected = Path(sdk._identity_executable_path(original.executable, file_url=True))
    seen = set()
    found = None
    for row in rows:
        pid = row.get("processIdentifier") if type(row) is dict else None
        if type(pid) is not int or pid <= 0 or pid in seen:
            raise RuntimeError("invalid or duplicate iOS process identity")
        seen.add(pid)
        path = Path(sdk._identity_executable_path(row.get("executable"), file_url=True))
        bundle = row.get("bundleIdentifier")
        if path == expected:
            if found is not None or bundle not in (None, original.bundle_id):
                raise RuntimeError("ambiguous iOS App identity")
            found = pid
        elif (
            pid == original.pid
            or bundle == original.bundle_id
            or path.name == expected.name
            or expected.parent in path.parents
        ):
            raise RuntimeError("conflicting iOS App process or reused PID")
    return found


def _validate(
    record: Document, run_id: str, original: sdk.IosAppIdentity, boot: Document | None
) -> None:
    if (
        set(record) != {"pid", "boot_id", "run_id", "retained_peer_count"}
        or record["run_id"] != run_id
        or not sdk._identity_uuid(record["boot_id"])
        or record["boot_id"] == original.boot_id
        or type(record["pid"]) is not int
        or record["pid"] <= 0
        or record["pid"] == original.pid
        or type(record["retained_peer_count"]) is not int
        or record["retained_peer_count"] != (0 if boot is None else 1)
        or (
            boot is not None
            and any(record[k] != boot[k] for k in ("pid", "boot_id", "run_id"))
        )
    ):
        raise RuntimeError(
            "foreign or malformed restoration boot/callback or unexpected retained peer count"
        )


class _Pending(Exception):
    """Stop attached IPC without acknowledging the final handoff (scene exit closes BLE)."""


class _Experiment:
    def __init__(self, session: ios_runner.IosSceneSession, result: Document):
        self.session = session
        self.result = result
        self.run_id = result["run_id"]
        self.directory = session.attempt / "restoration"
        self.deadline = session.deadline
        self.original: sdk.IosAppIdentity | None = None
        self.replacement: Document | None = None
        self.signal_attempted = False
        self.session_conflict = False
        self.cleaning = False
        self.sequence = 0

    def guard(self) -> None:
        s = self.session
        ios_runner._remaining(self.deadline)
        s.phone.require_owner()
        if (
            s.scenes_run != 0
            or s.phone.run_id != s.session_id
            or s.candidate.identity != self.original
        ):
            raise RuntimeError("iOS lease, session or pinned identity changed")
        if self.cleaning:
            # The original candidate is retired. Only this experiment's frozen receipts
            # and lease can justify checking an autonomous boot under the cleanup budget.
            old = self.original
            for path, command, digest in (
                (
                    s.candidate.install_receipt,
                    "install.app",
                    old.install_receipt_sha256,
                ),
                (
                    s.candidate.launch_receipt,
                    "process.launch",
                    old.launch_receipt_sha256,
                ),
            ):
                _, current = sdk._identity_official(
                    path, f"devicectl.device.{command}", old.device
                )
                if current != digest:
                    raise RuntimeError("changed install or launch receipt")
        else:
            s.candidate.require_scan_authority()
            s.candidate.read_candidate_sha256()

    def _command(self, command: list[str], *, polling: bool = False) -> Document | None:
        self.guard()
        receipt = Path(command[command.index("--json-output") + 1])
        if receipt.exists() or receipt.is_symlink():
            raise RuntimeError("existing restoration command receipt")
        response = sdk.run_logged(
            command,
            cwd=ios_runner.PROJECT_ROOT,
            log=receipt.with_suffix(".log"),
            timeout=min(5.0, ios_runner._remaining(self.deadline)),
            check=not polling,
        )
        self.guard()
        if response.returncode:
            if polling:
                return None
            raise RuntimeError("iOS restoration command failed")
        value, _ = sdk._identity_official(
            receipt, ".".join(command[1:5]), self.original.device, command[1:]
        )
        if value["deviceIdentifier"] != self.original.device_identifier:
            raise RuntimeError("foreign CoreDevice receipt")
        return value

    def _path(self, name: str) -> Path:
        self.sequence += 1
        return self.directory / f"{self.sequence:03}-{name}.json"

    def process(self) -> int | None:
        inventory = self._command(
            sdk.devicectl_processes(self.original.device, self._path("processes"))
        )
        return _process(inventory.get("runningProcesses"), self.original)

    def _pull(self, phase: str) -> Document | None:
        path = self._path(phase)
        source = {"arm": ARM, "plan": app_ipc.PLAN_NAME}.get(
            phase, f"Documents/bleng-restoration-{self.run_id}-{phase}.json"
        )
        if (
            self._command(
                sdk.devicectl_copy_from(
                    self.original.device,
                    source,
                    self.original.bundle_id,
                    path,
                    self._path(f"{phase}-copy"),
                    timeout=5,
                ),
                polling=True,
            )
            is None
        ):
            return None
        return sdk._identity_json(path, 4096)[0]

    def _marker(self, expires: int) -> None:
        marker = {"run_id": self.run_id, "expires_unix_ms": expires}
        path = self._path("arm")
        publish_new_json(path, marker)
        self._command(
            sdk.devicectl_copy_to(
                self.original.device,
                path,
                ARM,
                self.original.bundle_id,
                self._path("arm-copy"),
                timeout=5,
            )
        )
        if expires:
            self.result["marker"] = marker
        else:
            self.result["marker_expired"] = True

    def _expire_marker(self) -> None:
        if "marker" not in self.result or "boot_verified" in self.result:
            return
        marker = self._pull("arm")
        if marker is None:
            return  # Claimed or unavailable. The original expiry remains binding.
        if marker != self.result["marker"] or self.process() is not None:
            raise RuntimeError("refusing to overwrite an unowned marker")
        self._marker(0)

    def _withdrawn(self, peer: Peer) -> None:
        self.guard()
        peer.check()
        if (
            peer.fixture.advertising_state().advertising is not False
            or peer.fixture.peer_present(deadline=self.deadline)
        ):
            raise RuntimeError("DK-A is advertising or connected")

    def _pending(self, peer: Peer, plan: Document) -> None:
        expected = ["hold-arm", "withdraw"]

        def handoff(action: str) -> None:
            if not expected or action != expected.pop(0):
                raise RuntimeError(f"unexpected handoff {action}")
            self.guard()
            peer.check()
            if action == "hold-arm":
                return
            peer.fixture.withdraw_advertising(deadline=self.deadline)
            self._withdrawn(peer)
            self.result["withdrawn"] = time.monotonic()

        def pending(seconds: float) -> None:
            if seconds != 0.2 or "withdrawn" not in self.result:
                raise RuntimeError("unexpected background request")
            self.result["pending"] = time.monotonic()
            raise _Pending

        def reject_activation() -> None:
            raise RuntimeError("unexpected activation request")

        self.guard()
        try:
            receipt = app_ipc.run_harness_plan(
                device=self.original.device,
                bundle_id=self.session.app_id,
                plan=plan,
                launch=False,
                timeout=min(160, ios_runner._remaining(self.deadline)),
                on_handoff=handoff,
                on_background=pending,
                on_activate=reject_activation,
            )
        except _Pending:
            return
        self.result["early_receipt"] = receipt
        raise RuntimeError("scene ended before controlled crash")

    def run(
        self, args: argparse.Namespace, target: tuple, stack: ExitStack, plan: Document
    ) -> None:
        s = self.session
        self.directory.mkdir(mode=0o700)
        self.result.update(
            session_id=s.session_id, fixtures={"a": target[0].session_id}
        )
        s.candidate.require_scan_handoff(
            phone=s.phone, run_id=self.run_id, app_id=s.app_id, deadline=s.deadline
        )
        checkpoint = s.candidate.bind_native(
            require_owner=s.phone.require_owner, deadline=s.deadline
        )
        old = s.candidate.identity
        if (
            old is None
            or old.device != args.device
            or old.run_id != s.session_id
            or old.bundle_id != s.app_id
            or s.app_id != probe_tauri.ios_app_id()
            or not sdk._identity_uuid(old.boot_id)
            or type(old.pid) is not int
            or old.pid <= 0
        ):
            raise RuntimeError("wrong managed iOS launch")
        self.original = old
        self.result["original"] = asdict(old)
        modes = plistlib.loads((s.frozen / "Info.plist").read_bytes()).get(
            "UIBackgroundModes"
        )
        if type(modes) is not list or "bluetooth-central" not in modes:
            raise ValueError("candidate lacks bluetooth-central background mode")
        checkpoint()
        peer = start_peer(*target, s.deadline, self.guard)
        stack.callback(self._close_peer, peer, args.output / "a-close.json")
        peer.check()
        self._pending(peer, deepcopy(plan))
        # Dashboard wait_connect defaults to 10s. Start the clock before the
        # withdrawal ack can let the Dashboard submit, and leave a signal margin.
        self.deadline = min(s.deadline, self.result["withdrawn"] + 9)
        self._withdrawn(peer)
        self._marker(int(time.time() * 1000) + 90000)
        app_ipc.background_app(
            old.device, 0.2, timeout=min(5, ios_runner._remaining(self.deadline))
        )
        self.result["backgrounded"] = time.monotonic()
        # CoreDevice needs a five-second command budget even for the last
        # inspection. The guard below still rejects a late identity proof.
        checkpoint(deadline=min(s.deadline, self.deadline + 5))
        if self._pull("plan") != plan:
            self.session_conflict = True
            raise RuntimeError("active iOS plan missing or replaced by another session")
        self._withdrawn(peer)
        if (
            args.authorize_owned_crash is not True
            or self.signal_attempted
            or self.process() != old.pid
        ):
            raise RuntimeError("refusing unowned or repeated crash")
        self.signal_attempted = True
        self.result["signal_attempted_pid"] = old.pid
        self._command(
            [
                sdk.XCRUN,
                "devicectl",
                "device",
                "process",
                "signal",
                "--device",
                old.device,
                "--pid",
                str(old.pid),
                "--signal",
                str(int(signal.SIGABRT)),
                "--timeout",
                "5",
                "--json-output",
                str(self._path("signal")),
            ]
        )
        self.result["signal_accepted"] = True
        self.deadline = min(s.deadline, time.monotonic() + 10)
        while (pid := self.process()) is not None:
            if pid != old.pid:
                raise RuntimeError("replacement before verified absence")
            time.sleep(0.2)
        self.result["absent"] = time.monotonic()
        self._withdrawn(peer)
        self.deadline = min(s.deadline, time.monotonic() + 60)
        peer.fixture.resume_advertising(expect_adoption=True, deadline=self.deadline)
        self.result["resumed"] = time.monotonic()
        self.observe()
        self.guard()
        self.deadline = min(s.deadline, time.monotonic() + 20)
        self._drop_restored_peer(peer, args.dk_a_identity)

    def _drop_restored_peer(self, peer: Peer, identity: str) -> None:
        fixture = peer.fixture

        def single_peer() -> bytes:
            self.guard()
            peer.check()
            if (
                peer.target.session_id != self.result["fixtures"]["a"]
                or peer.target.resource_identity != identity
                or peer.target.advertising_policy != "one-shot"
                or fixture.advertising_state().advertising is not False
            ):
                raise RuntimeError("unexpected DK-A fixture or advertising state")
            # A restored link can precede ATT adoption. Use the fixture's drained
            # GAP observation and the same wire identity its drop command returns.
            return fixture._single_observed_peer()

        expected = single_peer()
        self._require_restored_process(self.replacement["pid"])
        if single_peer() != expected:
            raise RuntimeError("DK-A peer changed before disconnect")
        self.guard()
        self.result["peer_drop_attempted"] = time.monotonic()
        if fixture.drop_peer(deadline=self.deadline) != expected:
            raise RuntimeError("DK-A dropped a different peer")
        fixture.settle_no_peer(deadline=self.deadline)
        peer.check()
        self.guard()
        self.result["peer_disconnected"] = time.monotonic()

    def observe(self) -> None:
        boot = None
        for phase in ("boot", "callback"):
            while (record := self._pull(phase)) is None:
                time.sleep(min(0.4, ios_runner._remaining(self.deadline)))
            self.result[phase] = record
            _validate(record, self.run_id, self.original, boot)
            if self.process() != record["pid"]:
                raise RuntimeError("restoration receipt lacks exact live App process")
            self.result[f"{phase}_verified"] = time.monotonic()
            boot = record
        self.replacement = boot

    def _finalize(self, primary: BaseException | None) -> None:
        s = self.session
        self.deadline = time.monotonic() + ios_runner.MAX_CLEANUP_SECONDS
        s.phone.require_owner()
        if not self.signal_attempted:
            if (
                self.session_conflict
                or s.candidate.identity != self.original
                or s.scenes_run != 0
                or s.phone.run_id != s.session_id
            ):
                s.candidate.retire()
                raise RuntimeError("refusing cleanup of a changed iOS session")
            # Before binding, only the candidate can prove its launch from frozen
            # receipts. It also refuses cleanup if a failed proof poisoned authority.
            s.candidate.finalize(primary, deadline=self.deadline, release_retained=True)
            if self.original is None:
                return
            self.cleaning = True
            self._expire_marker()
            return
        s.candidate.retire()
        self.cleaning = True
        self.guard()
        if (
            fingerprint(s.frozen, require_current=s.phone.require_owner)
            != s.app_tree_sha256
        ):
            raise RuntimeError("changed frozen candidate")
        pid = self.process()
        if pid is None:
            self._expire_marker()
            self.result["app_cleanup"] = "absent"
            return
        self._require_restored_process(pid)
        self._command(
            sdk.devicectl_terminate_process(
                self.original.device, pid, self._path("terminate"), timeout=5
            )
        )
        if self.process() is not None:
            raise RuntimeError("App present or replaced after cleanup")
        self.result["app_cleanup"] = "restored-process-terminated"

    def _require_restored_process(self, pid: int) -> None:
        # An ordinary user launch can also consume the marker. Only the matching
        # restoration callback and an unbroken live PID proof confer cleanup rights.
        if self.replacement is None or self.replacement["pid"] != pid:
            raise RuntimeError("refusing cleanup of unproved process")
        boot = self._pull("boot")
        callback = self._pull("callback")
        if boot is None or callback is None:
            raise RuntimeError("missing restoration cleanup evidence")
        _validate(boot, self.run_id, self.original, None)
        _validate(callback, self.run_id, self.original, boot)
        if (
            boot != self.result["boot"]
            or callback != self.replacement
            or self.process() != pid
        ):
            raise RuntimeError("restored App changed before cleanup")

    def close(self, primary: BaseException | None) -> None:
        phone = self.session.phone
        errors = phone.finish_observation(
            primary, finalize_owned=lambda: self._finalize(primary)
        )
        self.result["phone"] = phone.document["status"]
        if errors or self.result["phone"] != "released":
            self.result["cleanup_errors"].extend(
                errors or ["iOS phone lease not released"]
            )

    def _close_peer(self, peer: Peer, path: Path) -> None:
        try:
            peer.close(path)
            self.result["passive_close_verified"] = time.monotonic()
        except BaseException as error:  # noqa: BLE001 -- preserve primary failure and release the DK lease
            self.result["cleanup_errors"].append(f"DK-A: {error!r}")


def main(argv: Sequence[str] | None = None) -> int:
    args = _arguments(argv)
    evidence_io.no_links(args.output)
    args.output.mkdir(mode=0o700, parents=True, exist_ok=False)
    result = {
        "schema_version": 1,
        "scope": "ios-restoration-experiment",
        "host_gate_status": "pending",
        "surface": args.surface,
        "platform": args.platform,
        "probe": args.probe,
        "run_id": str(uuid.uuid4()),
        "status": "failed",
        "cleanup_errors": [],
    }
    try:
        with ExitStack() as stack:
            target = prepare_peers(stack, args.output, {"a": args.dk_a_identity})["a"]
            fixture = target[0]
            profile = fixture_session.load_session_profile(
                fixture.contract, fixture.profile_path
            )
            plan = _plan(result["run_id"], profile)
            publish_new_json(args.output / "plan.json", plan)
            experiment = _Experiment(probe._open(args, probe.HOSTS["tauri"]), result)
            try:
                experiment.run(args, target, stack, plan)
            finally:
                experiment.close(sys.exc_info()[1])
        if (
            experiment.replacement is not None
            and "peer_disconnected" in result
            and "passive_close_verified" in result
            and not result["cleanup_errors"]
        ):
            result["status"] = "passed"
    except BaseException as error:
        result["error"] = ios_runner._error(error)
        if not isinstance(error, Exception):
            raise
    finally:
        probe._seal(args.output, result)
    print("probe=" + result["status"], "output=" + str(args.output))
    if result["status"] != "passed":
        print(result.get("error", ""), *result["cleanup_errors"], file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
