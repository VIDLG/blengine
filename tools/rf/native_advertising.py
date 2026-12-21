"""Witnessed native CLI windows for mobile advertising and connection probes."""

from __future__ import annotations

import time
from pathlib import Path

from tools.io.evidence_io import check_deadline, read_small, require, strict_json
from tools.rf import native_apple as native
from tools.rf import native_retirement as retirement
from tools.rf.candidate_compare import _checked
from tools.rf.candidate_replay import _hex, _match

SECONDS = 10


def _remaining(end):
    left = end - time.monotonic()
    if left <= 0:
        raise TimeoutError("advertising probe deadline")
    return left


def _closure(before, closed):
    generation = before["generation"]
    snapshot = _hex(closed["snapshot_sha256"], "closed snapshot")
    require(snapshot != before["snapshot_sha256"], "advertising did not retire")
    after = before | {"snapshot_sha256": snapshot, "generation": generation + 1}
    cycle = {
        "opening_generation": generation,
        "opening_snapshot_sha256": before["snapshot_sha256"],
        "requested_ms": SECONDS * 1000,
        "observed_ms": native._uint(
            closed["advertising"]["observed_ms"], SECONDS * 1000
        ),
        "restarts": 0,
    }
    _match(closed, after | {"advertising": cycle})
    return after


def _proof(before, after, witness_pin, *, connected=False):
    return {
        "scope": "nrfix-connected-retirement-v1"
        if connected
        else "nrfix-advertising-retirement-v1",
        **({"restarts": 1} if connected else {}),
        "witness_sha256": witness_pin,
        "opening_generation": before["generation"],
        "opening_snapshot_sha256": before["snapshot_sha256"],
        "lease_expired": False,
        "final_inspection": after,
    }


def validate(inputs, row):
    before = row["before"]
    generation = retirement._opening(before, inputs)
    after = _closure(before, row["close"])
    owner = row["owner"]
    pin = _hex(owner["witness_sha256"], "witness")
    observed = row["timing_ms"]
    ready = native._uint(observed["ready"], 0, SECONDS * 1000 - 1)
    boundary = native._uint(observed["boundary"], ready, SECONDS * 1000 - 1)
    closed = native._uint(
        observed["closed"], row["close"]["advertising"]["observed_ms"]
    )
    withdraw = inputs["scene"] == "connect-failure"
    receipt = native._uint(observed["receipt"], closed if withdraw else boundary)
    require(withdraw or receipt == boundary, "scan receipt outside advertising window")
    _match(
        row,
        {
            "before": before,
            "owner": {
                "witness_sha256": pin,
                "generation": generation,
                "connected": False,
                "binding_sha256": _hex(owner["binding_sha256"], "advertising owner"),
            },
            "handoffs": ["withdraw"] if withdraw else [],
            "timing_ms": {
                "ready": ready,
                "boundary": boundary,
                "closed": closed,
                "receipt": receipt,
            },
            "close": row["close"],
            "retirement": _proof(before, after, pin),
            "after": after,
        },
    )
    return owner


class Observer:
    def __init__(self, program, board, manifest, inputs, guard, end):
        self.args = program, board, manifest, inputs
        self.guard = guard
        self.end = end

    def command(self, action, *options):
        return retirement.observation_command(*self.args, action, *options)

    def inspect(self, directory, name, *options):
        self.guard()
        action = "retirement" if options else "inspect"
        with retirement._process(
            directory, self.command(action, *options), name
        ) as child:
            require(
                child.wait(timeout=min(15, _remaining(self.end))) == 0,
                "advertising inspection failed",
            )
        return strict_json(read_small(directory / f"{name}.stdout"))

    def retire(self, directory, before, after, owner):
        witness = directory / "owner.private"
        pin = owner["witness_sha256"]
        _checked(witness, pin)
        proof = self.inspect(
            directory, "retirement", "--witness", str(witness), "--witness-pin", pin
        )
        _match(proof, _proof(before, after, pin, connected=owner["connected"]))
        _checked(witness, pin)
        self.guard()
        check_deadline(self.end)
        return proof


def await_owner(child, witness, before, deadline, *, connected=False):
    while True:
        check_deadline(deadline)
        require(child.poll() is None, "owner exited before observation")
        try:
            raw = read_small(witness, limit=1024)
        except FileNotFoundError:
            raw = b""
        if raw.endswith(b"}"):
            return retirement._witness(raw, before, connected=connected)
        time.sleep(min(0.03, _remaining(deadline)))


def run(program, board, manifest, inputs, private: Path, guard, end, execute):
    private.mkdir(mode=0o700)
    witness = private / "owner.private"
    observer = Observer(program, board, manifest, inputs, guard, end)
    before = observer.inspect(private, "before")
    retirement._opening(before, inputs)
    launch = observer.command(
        "advertise",
        "--seconds",
        str(SECONDS),
        "--expect-snapshot",
        inputs["opening_snapshot_sha256"],
        "--witness",
        str(witness),
    )
    start = time.monotonic()
    window = min(end, start + SECONDS)

    def elapsed():
        return int((time.monotonic() - start) * 1000)

    row = {"before": before, "handoffs": []}
    with retirement._process(private, launch, "advertise", grace=SECONDS + 8) as child:
        # The owner reserves an empty file before OPEN. Only its completed witness
        # proves that the controller entered Advertising on the expected boot.
        owner = await_owner(child, witness, before, window)
        pin = owner["witness_sha256"]
        guard()
        check_deadline(window)
        times = {"ready": elapsed()}
        row.update(owner=owner, timing_ms=times)

        def close_window():
            require("boundary" not in times, "duplicate withdrawal")
            times["boundary"] = elapsed()
            check_deadline(window)
            require(child.poll() is None, "owner already exited at scan boundary")
            require(
                child.wait(timeout=_remaining(min(end, start + SECONDS + 9))) == 0,
                "unexpected advertising exit",
            )
            times["closed"] = elapsed()
            row["close"] = strict_json(read_small(private / "advertise.stdout"))
            after = _closure(before, row["close"])
            row["retirement"] = observer.retire(private, before, after, owner)

        def handoff(action):
            require(
                inputs["scene"] == "connect-failure" and action == "withdraw",
                "unexpected advertising handoff",
            )
            guard()
            # IPC can acknowledge withdrawal only after the original owner has
            # closed and a fresh lease has confirmed that owner's retirement.
            close_window()
            row["handoffs"].append(action)

        receipt = execute(handoff)
        if inputs["scene"] == "scan":
            close_window()
            times["receipt"] = times["boundary"]
        else:
            times["receipt"] = elapsed()
            require(row["handoffs"] == ["withdraw"], "missing withdrawal")
    row["after"] = observer.inspect(private, "after")
    _checked(witness, pin)
    check_deadline(end)
    validate(inputs, row)
    return receipt, row
