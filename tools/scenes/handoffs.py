"""The fixture coordination markers a scene `handoff` step may write.

`tests/scenes/spec/handoffs.json` is the one declaration. This module is the Python door to it,
and the Tauri driver (`tests/consumers/tauri-bleng/src/scene.rs`) embeds the same file at compile
time. The RN and Flutter runners carry the mobile subset, checked name-for-name and flag-for-flag
against the spec by `tools/tests/scenes/test_handoff_vocabulary.py`.

Python consumers name a marker through `Marker.<NAME>`, never a literal, and
`tools/tests/scenes/test_handoff_vocabulary.py` refuses a literal in any module that imports this one. That is the rule
that keeps the vocabulary from forking again: it did once, when the driver's table and the
validator's frozen set each listed `peer-withdrawn`/`peer-returned` and the validator rejected two
steps the driver executed.

Two kinds, and the `acked` flag in the spec is that distinction mechanically:

* a **gate** names a state the App has reached, which the peer waits for before acting
  (`subscription-enabled`, `connected`). Nothing has happened on the peer's side yet, so no ack.
* an **acked action** is an imperative to the peer (`peer-withdraw`), which answers by writing
  `<name>-applied`; the plan may only continue once that ack exists, because the fact it is about
  to assert (the peer is really gone) would otherwise be a race with the radio.

Usage::

    from tools.scenes import handoffs
    (directory / handoffs.Marker.PEER_WITHDRAW).write_text("ready\\n", encoding="ascii")
    ack = directory / handoffs.applied(handoffs.Marker.PEER_WITHDRAW)
"""

from __future__ import annotations

import json
from dataclasses import dataclass
from enum import StrEnum
from pathlib import Path

#: The checked-in declaration every consumer derives from.
SPEC_PATH = (
    Path(__file__).resolve().parents[2] / "tests" / "scenes" / "spec" / "handoffs.json"
)

#: What a peer appends to an acked action's name to report that it did the thing.
ACK_SUFFIX = "-applied"


@dataclass(frozen=True)
class Entry:
    """One declared marker.

    `name` is the wire spelling (the file name a plan writes into the coordination directory);
    `acked` says whether the peer must answer with `applied(name)` before the plan continues.
    """

    name: str
    acked: bool


def _load() -> tuple[Entry, ...]:
    """The spec, refusing anything a consumer could not act on."""
    with SPEC_PATH.open(encoding="utf-8") as handle:
        document = json.load(handle)
    entries: list[Entry] = []
    for raw in document["actions"]:
        name = raw["name"]
        acked = raw["acked"]
        if not isinstance(name, str):
            raise TypeError(f"handoffs.json has a non-string name: {name!r}")
        if not name:
            raise ValueError("handoffs.json has an empty name")
        if not isinstance(acked, bool):
            raise TypeError(f"handoffs.json: {name} needs a boolean `acked`")
        entries.append(Entry(name, acked))
    if not entries:
        raise ValueError("handoffs.json declares no actions")
    names = [entry.name for entry in entries]
    if len(set(names)) != len(names):
        raise ValueError(f"handoffs.json repeats an action: {sorted(names)}")
    return tuple(entries)


#: Every declared marker, in spec order.
ENTRIES = _load()

#: The wire names, as the validator compares a plan's `action` against.
NAMES = frozenset(entry.name for entry in ENTRIES)

#: The names whose peer must acknowledge them.
ACKED = frozenset(entry.name for entry in ENTRIES if entry.acked)

#: One-way state announcements. A missing name is never an implicit gate.
GATES = NAMES - ACKED


def _member(name: str) -> str:
    return name.replace("-", "_").upper()


#: `Marker.SUBSCRIPTION_ENABLED == "subscription-enabled"` — a `str`, so it works as a path part,
#: an f-string fragment and a validator input without conversion.
Marker = StrEnum("Marker", {_member(entry.name): entry.name for entry in ENTRIES})


def applied(marker: str) -> str:
    """The name a peer writes to acknowledge an acked action (`peer-withdraw-applied`)."""
    if marker not in ACKED:
        raise ValueError(f"no acknowledgement for handoff {marker!r}")
    return f"{marker}{ACK_SUFFIX}"


__all__ = [
    "ACKED",
    "ACK_SUFFIX",
    "ENTRIES",
    "GATES",
    "NAMES",
    "SPEC_PATH",
    "Entry",
    "Marker",
    "applied",
]
