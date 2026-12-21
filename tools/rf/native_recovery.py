"""One live mobile owner, one fresh nrfix end-link window per recovery read."""

from __future__ import annotations

import time
from contextlib import ExitStack

from tools.io.evidence_io import check_deadline, require
from tools.rf import native_apple as native
from tools.rf.candidate_replay import _hex, _match

BUDGET = 160


def _connected(notice, generation):
    link = notice["connection"]
    _match(
        notice,
        {
            "event": "connected",
            "connection": {
                "generation": generation,
                "database_epoch": generation,
                "binding_sha256": _hex(link["binding_sha256"], "end-link binding"),
                "mtu": native._uint(link["mtu"], 23, 517),
            },
        },
    )
    return link


def _cycle(inputs, opening, generation, notice, close):
    first = _connected(notice, generation)
    snapshot = _hex(close["snapshot_sha256"], "end-link snapshot")
    require(opening != snapshot, "unchanged end-link snapshot")
    records = native._uint(close["records"], 0, 0xFFFFFFFF)
    adv = close["advertising"]
    last = adv["connection"]
    _match(
        close,
        {
            "manifest_sha256": inputs["candidate_manifest_sha256"],
            "image_sha256": inputs["image_sha256"],
            "profile_sha256": inputs["profile_sha256"],
            "profile_bin_sha256": inputs["profile_bin_sha256"],
            "generation": generation + 1,
            "idle": True,
            "observation_enabled": False,
            "snapshot_sha256": snapshot,
            "records": records,
            "evictions": max(0, records - 8),
            "disconnects": native._uint(close["disconnects"], 1, 0xFFFFFFFF),
            "advertising": {
                "opening_generation": generation,
                "opening_snapshot_sha256": opening,
                "requested_ms": native._SECONDS * 1000,
                "observed_ms": native._uint(
                    adv["observed_ms"], 1, native._SECONDS * 1000 - 1
                ),
                "restarts": 0,
                "connection": first
                | {"mtu": native._uint(last["mtu"], first["mtu"], 517)},
            },
        },
    )
    return {key: value for key, value in close.items() if key != "advertising"}


class _History:
    """Apply the same transition checks before live handoffs and during replay."""

    def __init__(self, inputs, count):
        self.inputs = inputs
        self.count = count
        self.opening = _hex(inputs["opening_snapshot_sha256"], "opening snapshot")
        self.after = None
        self.seen = {self.opening}

    def approve(self, notice):
        generation = (
            native._uint(notice["connection"]["generation"], 1, 0xFFFFFFFF - self.count)
            if self.after is None
            else self.after["generation"]
        )
        pin = _connected(notice, generation)["binding_sha256"]
        require(pin not in self.seen, "reused recovery binding")
        self.seen.add(pin)
        return pin

    def retire(self, notice, close):
        generation = notice["connection"]["generation"]
        after = _cycle(self.inputs, self.opening, generation, notice, close)
        opening = after["snapshot_sha256"]
        require(opening not in self.seen, "reused recovery snapshot")
        if self.after is not None:
            _match(
                after,
                self.after
                | {
                    "snapshot_sha256": opening,
                    "generation": self.after["generation"] + 1,
                    "disconnects": self.after["disconnects"] + 1,
                },
            )
        else:
            native._uint(after["disconnects"], 1, 0xFFFFFFFF - self.count + 1)
        self.seen.add(opening)
        self.opening = opening
        self.after = after


def validate(plan, inputs, row):
    cycles = row["cycles"]
    require(
        type(cycles) is list and len(cycles) == plan.cycles,
        "wrong recovery cycle count",
    )
    history = _History(inputs, plan.cycles)
    for cycle in cycles:
        notice, close = cycle["connected"], cycle["close"]
        _match(
            cycle,
            {
                "connected": notice,
                "close": close,
                "approval_sha256": history.approve(notice),
            },
        )
        history.retire(notice, close)
    _match(row, {"cycles": cycles, "handoffs": plan.actions, "after": history.after})
    return cycles[0]["connected"]["connection"]


def run(program, board, manifest, inputs, plan, profile, guard, end, execute):
    cycles = []
    completed = []
    history = _History(inputs, plan.cycles)
    with ExitStack() as stack:

        def start():
            guard()
            check_deadline(end)
            snapshot = history.opening
            child = stack.enter_context(
                native._native(
                    program,
                    board,
                    manifest,
                    inputs["candidate_manifest_sha256"],
                    snapshot=snapshot,
                    end_link=True,
                )
            )
            require(child.poll() is None, "recovery owner exited before scan")
            return native.NativePeer(
                child, profile, inputs["run_id"], scene=inputs["scene"]
            )

        peer = start()

        def handoff(action):
            nonlocal peer
            index = len(completed)
            require(
                index < len(plan.actions) and action == plan.actions[index],
                "unexpected recovery handoff",
            )
            if action == "resume":
                require(
                    peer is None and history.after is not None,
                    "previous recovery window still active",
                )
                peer = start()
            else:
                require(
                    action == "drop" and peer is not None, "no live recovery window"
                )
                guard()
                deadline = min(end, time.monotonic() + 10)
                notice = peer._receive(deadline)
                pin = history.approve(notice)
                guard()
                check_deadline(deadline)
                require(
                    peer.child.poll() is None and not peer.pending,
                    "premature recovery completion",
                )
                # Consume the only authorization opportunity before writing to the pipe.
                current, peer = peer, None
                current._send({"op": "end-link", "binding_sha256": pin}, deadline)
                close = current._receive(deadline)
                current.require_exit(deadline)
                history.retire(notice, close)
                cycles.append(
                    {"connected": notice, "approval_sha256": pin, "close": close}
                )
            guard()
            check_deadline(end)
            completed.append(action)

        try:
            receipt = execute(handoff)
            _match(completed, plan.actions)
        except BaseException:
            inputs["completed_handoffs"] = completed
            inputs["closed_cycles"] = len(cycles)
            raise
    return receipt, {"cycles": cycles, "handoffs": completed, "after": history.after}
