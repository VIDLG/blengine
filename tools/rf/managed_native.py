"""A managed mobile session backed by one explicitly selected Rust DK A."""

from __future__ import annotations

import argparse
import json
import sys
import time
import traceback
import uuid
from builtins import BaseExceptionGroup
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace

from tools.io.capture import publish_new_json
from tools.io.evidence_io import check_deadline, no_links, require
from tools.rf import (
    android_runner,
    ios_runner,
    managed_evidence,
    native_binding,
    native_mobile,
    probe,
    runner,
)
from tools.rf import native_apple as native
from tools.rf import sequence as seq
from tools.rf.candidate_replay import _hex
from tools.rf.native_boundary import BoundaryVerifier


def _arguments(surface, platform, mode, argv):
    parser = argparse.ArgumentParser(
        prog=f"python -m tools.rf {mode} --fixture-backend native", allow_abbrev=False
    )
    probe.add_mobile_inputs(parser, platform)
    for name in ("native", "frozen-host", "image", "worker", "binding"):
        parser.add_argument(
            "--" + name, nargs=2, required=True, metavar=("PATH", "SHA256")
        )
    native_binding.add_option(parser)
    parser.add_argument("--snapshot", required=True)
    parser.add_argument("--authorize-verify-flash", action="store_true", required=True)
    if mode == "scene":
        parser.add_argument("--scene", choices=seq.ORDER, required=True)
    else:
        parser.add_argument("--tier", choices=seq.TIERS)
        parser.add_argument("--only")
    # An ambiguous selector or pin must never choose a different device by last-wins parsing.
    names = [arg.split("=", 1)[0] for arg in argv if arg.startswith("--")]
    if len(names) != len(set(names)):
        parser.error("repeated native argument")
    args = parser.parse_args(argv)
    if not 0 < args.timeout <= runner.MAX_SCENE_SECONDS:
        parser.error("invalid native scene timeout")
    args.output = args.output.absolute()
    args.surface, args.platform, args.mode = surface, platform, mode
    args.selection = {
        name: getattr(args, name, None) for name in ("scene", "tier", "only")
    }
    args.order = (
        (args.scene,)
        if mode == "scene"
        else seq.select_order(seq.select_tier(seq.ORDER, args.tier), args.only)
    )
    if not args.order or not set(args.order).issubset(native_mobile.SCENES):
        parser.error("selection is not covered by the native fixture")
    return args


class _Batch:
    def __init__(self, args, private):
        self.args = args
        self.root = args.output
        self.private = self.root.with_name(self.root.name + ".private")
        self.private.mkdir(mode=0o700)
        self.session = None
        self.bound = None
        self.child_failure = None
        self.stage = "admission"
        self._last_ns = time.monotonic_ns()
        self.runs = []
        self.edges = []
        self.snapshot = _hex(args.snapshot, "opening snapshot")
        self.digest = "app_tree_sha256" if args.platform == "ios" else "apk_sha256"
        self.app_pin = _hex(getattr(args, self.digest), "App")
        self.peer, _ = native_mobile._peers(
            private, args.native, (args.frozen_host, args.image, self.snapshot)
        )
        self.profile = native_mobile._admit(self.peer, args.dk_a_identity)
        worker_dir = private / "worker"
        worker_dir.mkdir(mode=0o700)
        self.verifier = BoundaryVerifier(
            self.peer,
            Path(args.image[0]),
            args.worker,
            args.binding,
            worker_dir,
            **native_binding.options(args),
        )
        self.preparation = (
            ios_runner.MINIMUM_SCENARIO_SECONDS + ios_runner.CLEANUP_SECONDS
            if args.platform == "ios"
            else android_runner.MINIMUM_SCENARIO_SECONDS
        )

    def _phase(self, name, *, scene=None):
        # Diagnostics only. Keep time out of the sealed per-scene and boundary schemas.
        now = time.monotonic_ns()
        seq.journal_line(
            self.root / seq.JOURNAL_NAME,
            event="phase",
            phase=name,
            scene=scene,
            duration_ms=(now - self._last_ns) // 1_000_000,
        )
        self._last_ns = now

    def edge(self, snapshot, deadline):
        path = self.root / "boundaries" / f"{len(self.edges):02d}.json"
        _, pin = self.verifier.check(snapshot, path, deadline)
        self.edges.append(pin)
        self.snapshot = snapshot

    def _owner(self, run_id, deadline):
        session = self.session
        runner.require_scene_owner(
            session.phone,
            session=session,
            platform=self.args.platform,
            device=self.args.device,
            run_id=run_id,
            app_id=session.app_id,
            sha256=self.app_pin,
            deadline=deadline,
        )
        if self.bound is None:
            self.bound = session.candidate.bind_native(
                require_owner=session.phone.require_owner, deadline=deadline
            )

        def guard():
            check_deadline(deadline)
            session.phone.require_owner()
            session.candidate.require_scan_authority()

        owner_deadline = deadline

        def checkpoint(*, deadline=owner_deadline):
            end = min(owner_deadline, deadline)
            guard()
            check_deadline(end)
            self.bound(deadline=end)
            check_deadline(end)
            guard()

        checkpoint()
        return guard, checkpoint

    def child(self, argv):
        self._last_ns = time.monotonic_ns()
        scene = seq.flag_value(argv, seq.SCENE_FLAG)
        require(scene == self.args.order[len(self.runs)], "out-of-order managed scene")
        self.stage = f"{scene}/admission"
        run_id = str(uuid.uuid4())
        folder = self.root / scene / run_id
        folder.mkdir(mode=0o700)
        args = argparse.Namespace(
            **(
                vars(self.args)
                | {"scene": scene, "snapshot": self.snapshot, "output": folder}
            )
        )
        inputs = self.peer.inputs | {
            "scope": native_mobile.MANAGED_SCOPE,
            **native_binding.result(args),
            "status": "failed",
            "host_gate_status": "pending",
            "surface": args.surface,
            "platform": args.platform,
            "scene": scene,
            "run_id": run_id,
            "session_id": self.session.session_id,
            "app_id": self.session.app_id,
            "device": args.device,
            self.digest: self.app_pin,
            "opening_snapshot_sha256": self.snapshot,
        }
        try:
            if native_binding.options(args):
                self.verifier.require_fresh(self.session.session_id, run_id)
            budget = seq.scene_budget(
                seq.SCENES[scene], args.timeout, preparation_seconds=self.preparation
            )
            end = runner.borrowed_scene_deadline(
                time.monotonic() + budget, self.session.deadline
            )
            guard, checkpoint = self._owner(run_id, end)
            self._phase("admission", scene=scene)
            self.stage = f"{scene}/execution"
            args.witness_dir = self.private / run_id
            trace, snapshot = native_mobile.execute_managed_child(
                args,
                inputs,
                self.peer,
                self.profile,
                self.session,
                guard,
                checkpoint,
                end,
            )
            inputs["trace"] = trace
            self._phase("execution", scene=scene)
            self.stage = f"{scene}/readback"
            guard()
            self.edge(snapshot, end)
            guard()
            self._phase("readback", scene=scene)
            inputs["status"] = "passed"
        except BaseException as error:
            inputs["pending_stage"] = self.stage
            inputs["errors"] = native._errors(error)
            # Retain only source locations. Exception messages may contain device selectors.
            inputs["failure_sites"] = [
                {"module": Path(frame.filename).stem, "line": frame.lineno}
                for frame in traceback.extract_tb(error.__traceback__)
                if Path(frame.filename).parent == Path(__file__).parent
            ][-6:]
            if not isinstance(error, Exception):
                raise
            self.child_failure = error
        finally:
            pin = probe._seal(folder, inputs)
            self.runs.append({"scene": scene, "run_id": run_id, "manifest_sha256": pin})
        if inputs["status"] != "passed":
            print("native scene failed", self.stage, inputs["errors"])
            return 1
        self.session.scenes_run += 1
        return 0

    def run(self):
        args = self.args
        self._phase("staging")
        self.stage = "initial-readback"
        (self.root / "boundaries").mkdir(mode=0o700)
        self.edge(self.snapshot, time.monotonic() + min(args.timeout, 210))
        self._phase(self.stage)
        self.stage = "open-phone"
        session_timeout = seq.session_budget(
            args.order,
            args.timeout,
            preparation_seconds=self.preparation,
            max_total=ios_runner.MAX_TOTAL_SECONDS
            if args.platform == "ios"
            else android_runner.MAX_TOTAL_SECONDS,
        )
        phone_args = argparse.Namespace(**(vars(args) | {"timeout": session_timeout}))
        self.session = probe._open(phone_args, probe.HOSTS[args.surface])
        try:
            self._phase(self.stage)
            outcomes = seq.run_sequence(
                output=self.root,
                arguments=(),
                order=args.order,
                run=self.child,
                preparation_seconds=self.preparation,
            )
            if self.child_failure is not None:
                raise self.child_failure
            if tuple(item.scene for item in outcomes) != args.order:
                skipped = [
                    s for s in args.order if s not in {o.scene for o in outcomes}
                ]
                print(
                    "scene_sequence=stopped skipped=" + ",".join(skipped),
                    file=sys.stderr,
                )
                raise RuntimeError("incomplete managed session")
            require(all(item.code == 0 for item in outcomes), "failed managed scene")
        except BaseException as primary:
            try:
                probe._close(self.session, None)
            except BaseException as cleanup:  # noqa: BLE001 - preserve the scene interruption too
                raise BaseExceptionGroup(
                    "scene and phone cleanup failed", [primary, cleanup]
                ) from None
            raise
        self.stage = "release-phone"
        self._last_ns = time.monotonic_ns()
        probe._close(self.session, None)
        self._phase(self.stage)
        self.stage = "verify-session"
        index = {
            **managed_evidence.session_header(args),
            "status": "passed",
            "host_gate_status": "pending",
            "mode": args.mode,
            "surface": args.surface,
            "platform": args.platform,
            "selection": args.selection,
            "session_id": self.session.session_id,
            "session_sha256": managed_evidence.session_pin(
                self.root, self.session.session_id
            ),
            "worker_sha256": args.worker[1],
            "binding_sha256": args.binding[1],
            "runs": self.runs,
            "boundaries": self.edges,
        }
        replay = SimpleNamespace(
            directory=self.root,
            binary=Path(args.native[0]),
            image=Path(args.image[0]),
            source=Path(args.frozen_host[0]),
            binding=args.binding,
            **native_binding.options(args),
        )
        summary = managed_evidence.validate(index, replay)
        self._phase(self.stage)
        pin = publish_new_json(self.root / "index.json", index)
        return summary | {"index_sha256": pin}, outcomes


def run_cli(surface, platform, mode, argv):
    args = _arguments(surface, platform, mode, argv)
    root = args.output
    no_links(root)
    seq.create_root(root)
    started = time.monotonic_ns()
    batch = None
    passed = False
    try:
        with TemporaryDirectory() as tmp:
            batch = _Batch(args, Path(tmp).resolve())
            summary, outcomes = batch.run()
        passed = True
    except BaseException as error:
        failure = {
            **managed_evidence.session_header(args),
            "status": "failed",
            "host_gate_status": "pending",
            "pending_stage": batch.stage if batch else "admission",
            "errors": native._errors(error),
            "runs": batch.runs if batch else [],
            "boundaries": batch.edges if batch else [],
        }
        publish_new_json(root / "failed.json", failure)
        print(
            "native session failed",
            failure["pending_stage"],
            failure["errors"],
            file=sys.stderr,
        )
        if not isinstance(error, Exception):
            raise
        return 2
    finally:
        # The sequence's 'finished' event predates phone release and session replay.
        seq.journal_line(
            root / seq.JOURNAL_NAME,
            event="managed",
            status="passed" if passed else "failed",
            duration_ms=(time.monotonic_ns() - started) // 1_000_000,
        )
    seq.report(outcomes, args.order, root)
    print(json.dumps(summary, sort_keys=True))
    return 0
