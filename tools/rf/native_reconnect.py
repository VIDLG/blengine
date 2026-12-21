"""Two non-overlapping DK A windows within a single managed mobile App session."""

from __future__ import annotations

import time
from contextlib import ExitStack
from pathlib import Path

from tools.io.evidence_io import check_deadline, read_small, require, strict_json
from tools.rf import native_advertising as advertising
from tools.rf import native_apple as native
from tools.rf import native_retirement as retirement
from tools.rf.candidate_compare import _checked
from tools.rf.candidate_replay import _hex, _match

BUDGET = 145
# Each flag states whether a complete, witnessed connection is required.
WINDOWS = {
    "cancel-connect": (False, False),
    "auto-connect": (False, True),
    "inventory-adopt": (True, True),
}


def actions(scene):
    return ["resume"] if WINDOWS[scene][0] else ["withdraw", "resume"]


def _closed(before, closed, owner, connected):
    generation = before["generation"]
    binding = _hex(owner["binding_sha256"], "window binding")
    _match(
        owner,
        {
            "generation": generation,
            "connected": connected,
            "binding_sha256": binding,
            "witness_sha256": _hex(owner["witness_sha256"], "window witness"),
        },
    )
    if not connected:
        return advertising._closure(before, closed)
    inputs = {
        "candidate_manifest_sha256": before["manifest_sha256"],
        "opening_snapshot_sha256": before["snapshot_sha256"],
        "profile_sha256": before["profile_sha256"],
        "image_sha256": before["image_sha256"],
    }
    _match(
        closed,
        native._inspection(closed, inputs, generation, [], seconds=retirement.SERVE),
    )
    _match(closed["advertising"]["connection"]["binding_sha256"], binding)
    after = before | {
        "snapshot_sha256": closed["snapshot_sha256"],
        "generation": generation + 2,
        "disconnects": before["disconnects"] + 1,
    }
    _match({k: v for k, v in closed.items() if k != "advertising"}, after)
    return after


def validate(inputs, row):
    scene = inputs["scene"]
    before = row["before"]
    generation = retirement._opening(before, inputs)
    windows = row["windows"]
    require(type(windows) is list and len(windows) == 2, "two windows required")
    expected = WINDOWS[scene]
    native._uint(generation, 1, 0xFFFFFFFF - 2 - sum(expected))
    native._uint(before["disconnects"], 0, 0xFFFFFFFF - sum(expected))
    snapshots = {before["snapshot_sha256"]}
    previous = 0
    for window, connected in zip(windows, expected, strict=True):
        owner = window["owner"]
        closed = window["close"]
        after = _closed(before, closed, owner, connected)
        require(after["snapshot_sha256"] not in snapshots, "reused idle snapshot")
        snapshots.add(after["snapshot_sha256"])
        times = window["timing_ms"]
        start = native._uint(times["start"], previous, BUDGET * 1000)
        ready = native._uint(times["ready"], start, BUDGET * 1000)
        boundary = native._uint(times["boundary"], ready, BUDGET * 1000)
        if not connected:
            require(
                boundary - start < advertising.SECONDS * 1000,
                "handoff outside advertising window",
            )
        elapsed = closed["advertising"]["observed_ms"]
        previous = native._uint(
            times["retired"], max(boundary, start + elapsed), BUDGET * 1000
        )
        _match(
            window,
            {
                "before": before,
                "owner": owner,
                "close": closed,
                "retirement": advertising._proof(
                    before, after, owner["witness_sha256"], connected=connected
                ),
                "timing_ms": {
                    "start": start,
                    "ready": ready,
                    "boundary": boundary,
                    "retired": previous,
                },
            },
        )
        before = after
    native._distinct([window["owner"] for window in windows])
    _match(
        row,
        {
            "before": row["before"],
            "handoffs": actions(scene),
            "windows": windows,
            "after": before,
        },
    )
    return windows[0]["owner"]


class Window:
    def __init__(self, observer, private, connected, elapsed):
        self.observer = observer
        self.directory = private
        self.witness = private / "owner.private"
        self.connected = connected
        self.elapsed = elapsed
        self.seconds = retirement.SERVE if connected else advertising.SECONDS
        self.action = "serve-once" if connected else "advertise"

    def start(self, stack, before, *, standing=False):
        self.directory.mkdir(mode=0o700)
        self.before = before
        self.observer.guard()
        launch = self.observer.command(
            self.action,
            "--seconds",
            str(self.seconds),
            "--expect-snapshot",
            before["snapshot_sha256"],
            "--witness",
            str(self.witness),
        )
        self.times = {"start": self.elapsed()}
        self.end = min(self.observer.end, time.monotonic() + self.seconds)
        check_deadline(self.end)
        self.child = stack.enter_context(
            retirement._process(
                self.directory, launch, self.action, grace=self.seconds + 8
            )
        )
        self.owner = None
        if not self.connected or standing:
            # A standing auto-connect must link before the host acknowledges resume.
            self.owner = advertising.await_owner(
                self.child, self.witness, before, self.end, connected=self.connected
            )
        else:
            # Inventory connects only after the App is released. An empty reservation
            # signals admission only. Require its completed connected witness at close.
            while not self.witness.exists():
                require(self.child.poll() is None, "early serve-once exit")
                time.sleep(min(0.03, advertising._remaining(self.end)))
            require(
                read_small(self.witness, limit=1024) == b"",
                "connection before App request",
            )
        self.observer.guard()
        check_deadline(self.end)
        self.times["ready"] = self.elapsed()

    def finish(self):
        require("boundary" not in self.times, "window already closed")
        self.times["boundary"] = self.elapsed()
        if not self.connected:
            check_deadline(self.end)
            require(self.child.poll() is None, "advertising ended before handoff")
        require(
            self.child.wait(
                timeout=advertising._remaining(min(self.observer.end, self.end + 9))
            )
            == 0,
            "native window did not close",
        )
        closed = strict_json(read_small(self.directory / f"{self.action}.stdout"))
        owner = retirement._witness(
            read_small(self.witness, limit=1024), self.before, connected=self.connected
        )
        if self.owner is not None:
            _match(owner, self.owner)
        after = _closed(self.before, closed, owner, self.connected)
        proof = self.observer.retire(self.directory, self.before, after, owner)
        self.times["retired"] = self.elapsed()
        return {
            "before": self.before,
            "owner": owner,
            "close": closed,
            "retirement": proof,
            "timing_ms": self.times,
        }


def run(program, board, manifest, inputs, private: Path, guard, end, execute):
    private.mkdir(mode=0o700)
    observer = advertising.Observer(program, board, manifest, inputs, guard, end)
    scene = inputs["scene"]
    initial, resumed = WINDOWS[scene]
    before = observer.inspect(private, "before")
    retirement._opening(before, inputs)
    origin = time.monotonic_ns()

    def elapsed():
        return (time.monotonic_ns() - origin) // 1_000_000

    first = Window(observer, private / "first", initial, elapsed)
    last = Window(observer, private / "resumed", resumed, elapsed)
    windows = []
    completed = []
    ordered = actions(scene)
    with ExitStack() as stack:
        first.start(stack, before)

        def handoff(action):
            require(
                len(completed) < len(ordered) and ordered[len(completed)] == action,
                "unexpected reconnect handoff",
            )
            guard()
            if not windows:
                windows.append(first.finish())
            if action == "resume":
                # Reinspect at the handoff, even when the original window ended
                # before the App submitted its standing request.
                middle = observer.inspect(private, "middle")
                _match(middle, windows[0]["retirement"]["final_inspection"])
                last.start(stack, middle, standing=scene == "auto-connect")
            completed.append(action)

        receipt = execute(handoff)
        _match(completed, ordered)
        guard()
        windows.append(last.finish())
    row = {
        "before": before,
        "windows": windows,
        "handoffs": completed,
        "after": observer.inspect(private, "after"),
    }
    for window, record in zip((first, last), windows, strict=True):
        _checked(window.witness, record["owner"]["witness_sha256"])
    check_deadline(end)
    validate(inputs, row)
    return receipt, row
