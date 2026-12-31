"""Scan, peer withdrawal, requested disconnect and repeated unrequested link ends."""

from __future__ import annotations

import re

from tools.rf.ledgers import (
    _RECOVERY_CYCLE_LEDGER,
    _RECOVERY_LAST_CYCLE_LEDGER,
    AUTO_CONNECT_LEDGER,
    CANCEL_CONNECT_LEDGERS,
    CONNECT_FAILURE_LEDGER,
    DISCONNECT_LEDGER,
    SCAN_LEDGER,
    is_not_supported,
)
from tools.rf.observations import ledger
from tools.rf.observations.facts import (
    PhaseResult,
    SceneReadings,
    Target,
    count,
    fact,
    reading,
    require_fact,
    session_start,
    status_value,
)
from tools.rf.plans import CONTROLS_REQUIRING_LINK, PASSIVE_SILENCE_SECONDS, STATUS_ID

# The two shapes `runStatus.ts` reads out of a failure sentence. Kept next to the reader
# below rather than beside the token reader a peer's end uses: that one answers "which
# status did the platform report", this one answers "what does the projection render".
_RECORDED_PLATFORM = re.compile(r"\[([^/\]\s:]+)/([^\]\s:]+)")
_RECORDED_DOMAIN = re.compile(r"^([a-z]+)/([a-z0-9_.]+)")


def _recorded_failure_identity(detail: str) -> str | None:
    """The `run-status.failure` token one recorded failure must render.

    The App's record keeps the whole sentence (`domain/code: message [platform/code …]`) and
    its projection keeps only the identity, rendered exactly as `failureIdentity()` in
    `src/runStatus.ts` does: the platform's own status when the platform reported one
    (`android/133`), else the App's domain code (`observation/bleng.timeout`). Reading it out
    of the record is what makes the two witnesses comparable without restating the rule in
    Python; a detail that names neither is `None`, so the scene refuses it instead of
    accepting an unreadable failure.
    """
    platform = _RECORDED_PLATFORM.search(detail)
    if platform is not None:
        return f"{platform[1].casefold()}/{platform[2]}"
    domain = _RECORDED_DOMAIN.match(detail)
    return f"{domain[1]}/{domain[2]}" if domain is not None else None


def _withdrawn_peer(reads: SceneReadings, opened: PhaseResult) -> list[str]:
    observed = reads.scan_facts(opened, require_clean_scan=True)
    # The driver already verified the host handoff; withdrawal is not an App claim.
    observed.append("peer:withdrawn")
    return observed


def scan(reads: SceneReadings) -> list[str]:
    result = reads.first
    projection = result["projection"]
    observed = reads.scan_facts(result, require_clean_scan=True)
    observed.append(fact(projection, "closed", "state", "closed", "closed"))
    ledger.require_success(result, SCAN_LEDGER)
    return observed


def auto_connect(reads: SceneReadings) -> list[str]:
    """A standing connect request answered by linking once the withdrawn peer returns.

    Both Android and Apple CoreBluetooth natively support standing auto-connect, so
    both platforms must link once advertising resumes; `unsupported` is no longer accepted.
    """
    opened = reads.phases["open"]
    armed = reads.phases["arm"]
    settled = reads.phases["settle"]
    observed = _withdrawn_peer(reads, opened)
    arm_proj = armed["projection"]
    require_fact(arm_proj, "submitted", "auto", "pending")
    require_fact(arm_proj, "submitted", "link", "connecting")
    require_fact(arm_proj, "submitted", "failure", "none")
    ledger.require_success(settled, AUTO_CONNECT_LEDGER)
    answer = status_value(settled["projection"], "auto", "auto")
    if answer != "done":
        raise RuntimeError(
            "the standing connect request did not link once the peer returned: "
            f"auto={answer!r}"
        )
    require_fact(settled["projection"], "auto", "link", "connected")
    require_fact(settled["projection"], "auto", "linkEnd", "none")
    require_fact(settled["projection"], "auto", "failure", "none")
    observed.append("auto:connected")
    observed.append(fact(settled["projection"], "closed", "state", "closed", "closed"))
    return observed


def connect_failure(reads: SceneReadings) -> list[str]:
    """A connect the peer could not answer, reported as a failure rather than a link.

    Three facts no plan step can express as a value: the App's own record has exactly one
    failed action and it is the connect's wait, the projection carries the same failure
    identity that record does, and neither a link nor an end is invented. The quiet
    window then holds all of it — a late `connected` or a rewritten failure breaks one.
    """
    opened = reads.phases["open"]
    attempted = reads.phases["attempt"]
    observed = _withdrawn_peer(reads, opened)
    refused = attempted["projection"]
    entries = ledger.require_complete(attempted)
    _require_connect_failure_ledger(entries)
    details = [
        detail
        for _, action, outcome, detail in entries
        if action == "connect-wait" and outcome == "failed"
    ]
    identity = _recorded_failure_identity(details[0])
    if identity is None:
        raise RuntimeError(
            f"the App's failed connect names no failure identity: {details[0]!r}"
        )
    if (
        is_not_supported(identity)
        or "bleng.cancelled" in identity
        or "invalid_argument" in identity
    ):
        raise RuntimeError(
            "connect-failure must report a connect timeout or transport failure, "
            f"not {identity!r}"
        )
    require_fact(refused, "refused", "failure", identity)
    observed.append("connect:refused")

    # Nothing began, so nothing ended: `linkEnd` must stay `none`, not be attributed to a
    # peer or an operator. A scene that only checked `link` would accept a failure that
    # also invented an end.
    require_fact(refused, "refused", "link", "none")
    require_fact(refused, "refused", "linkEnd", "none")
    observed.append("link:absent")

    silent = attempted["projection"]
    require_fact(silent, "silent", "link", "none")
    require_fact(silent, "silent", "linkEnd", "none")
    if status_value(silent, "silent", "failure") != identity:
        raise RuntimeError(
            "the App changed its own account of the failure during the quiet window: "
            f"{identity!r} -> {status_value(silent, 'silent', 'failure')!r}"
        )
    _require_quiet_step(attempted)
    observed.append("link:silent")

    _require_withdrawn_controls(attempted)
    observed.append("controls:withdrawn")

    observed.append(fact(silent, "closed", "state", "closed", "closed"))
    return observed


def _require_connect_failure_ledger(entries: ledger.Entries) -> None:
    """The App's own record: one accepted connect submission and one failed wait.

    This is the one managed scene whose record must contain a failure, so it cannot use
    the all-succeeded template. Everything else stays strict: the failed action is the
    connect's wait and nothing else, its submission was accepted (a refused submission
    would never have been put on the wire), the record holds no other action at all, and
    it ends with the close.
    """
    names = ledger.action_names(entries)
    if names != list(CONNECT_FAILURE_LEDGER):
        raise RuntimeError(
            "the App's recorded actions do not describe this scene: "
            f"{names} != {list(CONNECT_FAILURE_LEDGER)}"
        )
    failures = [
        (action, detail)
        for _, action, outcome, detail in entries
        if outcome != "succeeded"
    ]
    if [action for action, _ in failures] != ["connect-wait"]:
        raise RuntimeError(
            "the App's only failed action must be the connect's wait: "
            f"{[action for action, _ in failures]}"
        )
    if not failures[0][1]:
        raise RuntimeError("the App's failed connect wait carries no detail")
    if entries[-1][1] != "close":
        raise RuntimeError("the App's record does not end with the close")


def cancel_connect(reads: SceneReadings) -> list[str]:
    """Cancel an in-flight connect against an absent peer, then prove no ghost link."""
    opened = reads.phases["open"]
    cancelled_phase = reads.phases["cancel"]
    settled = reads.phases["settle"]
    observed = _withdrawn_peer(reads, opened)
    entries = ledger.require_complete(settled)
    _require_cancel_connect_ledger(entries)
    details = [
        detail
        for _, action, outcome, detail in entries
        if action == "auto-connect-wait" and outcome == "failed"
    ]
    identity = _recorded_failure_identity(details[0])
    if identity is None or "bleng.cancelled" not in details[0]:
        raise RuntimeError(
            f"the cancelled connect wait must record bleng.cancelled: {details[0]!r}"
        )
    cancelled_proj = cancelled_phase["projection"]
    require_fact(cancelled_proj, "cancelled", "failure", identity)
    observed.append("connect:cancelled")

    require_fact(cancelled_proj, "cancelled", "link", "none")
    require_fact(cancelled_proj, "cancelled", "linkEnd", "none")
    observed.append("link:absent")

    silent = settled["projection"]
    require_fact(silent, "silent", "link", "none")
    require_fact(silent, "silent", "linkEnd", "none")
    if status_value(silent, "silent", "failure") != identity:
        raise RuntimeError(
            "the App changed its own account after resuming the peer: "
            f"{identity!r} -> {status_value(silent, 'silent', 'failure')!r}"
        )
    _require_quiet_step(settled)
    observed.append("link:silent")

    _require_withdrawn_controls(settled)
    observed.append("controls:withdrawn")

    observed.append(fact(silent, "closed", "state", "closed", "closed"))
    return observed


def _require_cancel_connect_ledger(entries: ledger.Entries) -> None:
    """One accepted connect submission, one cancelled wait, one succeeded cancel."""
    names = tuple(ledger.action_names(entries))
    if names not in CANCEL_CONNECT_LEDGERS:
        raise RuntimeError(
            f"the App's recorded actions do not describe cancel-connect: {list(names)}"
        )
    failures = [
        (action, detail)
        for _, action, outcome, detail in entries
        if outcome != "succeeded"
    ]
    if [action for action, _ in failures] != ["auto-connect-wait"]:
        raise RuntimeError(
            "the App's only failed action must be the cancelled auto-connect-wait: "
            f"{[action for action, _ in failures]}"
        )
    if "bleng.cancelled" not in failures[0][1]:
        raise RuntimeError(
            f"the cancelled auto-connect-wait detail is not bleng.cancelled: {failures[0][1]!r}"
        )
    if entries[-1][1] != "close":
        raise RuntimeError("the App's record does not end with the close")


def disconnect(reads: SceneReadings, gatt: Target, subscription: Target) -> list[str]:
    """An end this App submitted, and the lane it took with it.

    The scene has to prove the link and its subscription were real before the end can mean
    anything, so a read and an emitted value come first. What it then asserts cannot be
    read off any single screen: the end names the operator, the subscription is retired
    rather than left claiming `subscribed` on a dead link, no further value is counted
    across the end, and all four facts still hold after the quiet window. The App's own
    ledger is the second witness and is what distinguishes this scene from a peer's end.
    """
    opened = reads.phases["open"]
    value = reads.phases["value"]
    severed = reads.phases["sever"]

    characteristic = gatt["uuid"]
    observed, _ = reads.readable_facts(opened, gatt)
    reads.value_read(opened, "disconnect-initial", characteristic)
    observed.append("read:initial")
    require_fact(opened["projection"], "subscribed", "notify", "subscribed")
    require_fact(opened["projection"], "subscribed", "notifyMode", subscription["mode"])
    observed.append("notify:subscribed")

    require_fact(value["projection"], "notified", "notifyMode", subscription["mode"])
    delivered = count(value["projection"], "notified", "notifyTotal")
    if delivered < 1:
        raise RuntimeError("the App reported no notification value")
    reads.require_notify_value(value, "notify-value", subscription["value"])
    observed.append("notify:value-matched")

    projection = severed["projection"]
    require_fact(projection, "severed", "link", "disconnected")
    require_fact(projection, "severed", "linkEnd", "requested")
    require_fact(projection, "severed", "failure", "none")
    observed.append("link:end-requested")
    # A subscription cannot outlive the link that carries it. A phase still claiming
    # `subscribed` here is the App promising delivery over a link it just reported dead.
    observed.append(fact(projection, "severed", "notify", "ended", "notify:ended"))
    after = count(projection, "severed", "notifyTotal")
    if after != delivered:
        raise RuntimeError(
            f"the App counted a value across its own end: {delivered} -> {after}"
        )

    silent = severed["projection"]
    require_fact(silent, "silent", "link", "disconnected")
    require_fact(silent, "silent", "linkEnd", "requested")
    require_fact(silent, "silent", "notify", "ended")
    require_fact(silent, "silent", "failure", "none")
    if count(silent, "silent", "notifyTotal") != delivered:
        raise RuntimeError("the App counted a value during the quiet window")
    _require_quiet_step(severed)
    observed.append("link:silent")

    _require_withdrawn_controls(severed)
    observed.append("controls:withdrawn")

    ledger.require_success(severed, DISCONNECT_LEDGER)
    observed.append(fact(silent, "closed", "state", "closed", "closed"))
    return observed


def recovery(reads: SceneReadings, gatt: Target, cycles: int | None) -> list[str]:
    """N peer-initiated ends on one owner: every cycle repeats the whole preamble.

    Only the first cycle opens the session; each later one re-enters the same App, so a
    stale session, a resurrected capability or an owner that quietly needed replacing
    shows up as a cycle that cannot reach its own read. The read is attributed by the
    settled count, because the previous cycle's rendering is still on screen.
    """
    if type(cycles) is not int:
        raise ValueError("a repeating scene must declare its cycle count")
    first = reads.first
    characteristic = gatt["uuid"]
    # The scene's vocabulary is per cycle, so only the session's own two facts are
    # generic here; each cycle's preamble is checked in the cycle that produced it.
    projection = first["projection"]
    observed = session_start(projection)
    first_cycle_value: str | None = None
    for index in range(cycles):
        scan = reads.phases[f"scan:{index}"]
        frame = scan["projection"]
        require_fact(frame, "scanning", "scan", "running")
        require_fact(frame, "scanning", "failure", "none")
        require_fact(frame, "stopped", "scan", "stopped")
        # The advertisement this cycle matched has to name the declared peer: the pull
        # loop accepts any rendering, and a neighbour would make the cycle meaningless.
        reads.advertisement(scan)
        observed.append(f"cycle:{index}:scan")

        require_fact(frame, "linked", "link", "connected")
        require_fact(frame, "topology", "gatt", "ready")
        require_fact(frame, "topology", "gattMatch", "one")
        properties = status_value(frame, "topology", "gattProps").split(",")
        if "read" not in properties:
            raise RuntimeError(
                f"the declared {characteristic} is not readable: {properties}"
            )
        # This cycle's own read: a scan is a run in the App, so its read lane starts at
        # zero and the value on screen is this cycle's first settled read.
        served = scan["projection"]
        require_fact(served, f"cycle-{index}-served", "gattReadTotal", "1")
        require_fact(served, f"cycle-{index}-served", "gattRead", "done")
        cycle_initial = reads.value_read(scan, f"cycle-{index}-value", characteristic)
        if first_cycle_value is None:
            first_cycle_value = cycle_initial
        elif cycle_initial != first_cycle_value:
            raise RuntimeError(
                f"cycle {index} read {cycle_initial!r} != cycle 0 value {first_cycle_value!r}"
            )
        observed.append(f"cycle:{index}:link")

        # The host's own action: the driver record states it, and the App was told
        # nothing.
        observed.append(f"cycle:{index}:dropped")
        announce_phase = reads.phases[f"announce:{index}"]
        announced = announce_phase["projection"]
        require_fact(announced, f"cycle-{index}-announced", "link", "disconnected")
        require_fact(announced, f"cycle-{index}-announced", "linkEnd", "unrequested")
        settled = status_value(announced, f"cycle-{index}-announced", "failure")
        if settled == "unknown":
            raise RuntimeError(
                f"cycle {index} announced end carries an unreadable failure identity"
            )
        observed.append(f"cycle:{index}:announced")
        if index == 0:
            after = reading(announce_phase, "cycle-0-after")
            if (
                reads.value_read(announce_phase, "cycle-0-after", characteristic)
                != cycle_initial
            ):
                raise RuntimeError(
                    f"a value appeared after the link ended: {cycle_initial!r} -> {after!r}"
                )
            require_fact(announced, "cycle-0-silent", "link", "disconnected")
            require_fact(announced, "cycle-0-silent", "linkEnd", "unrequested")
            if status_value(announced, "cycle-0-silent", "failure") != settled:
                raise RuntimeError(
                    "the App changed its own account during the quiet window: "
                    f"{settled!r} -> {status_value(announced, 'cycle-0-silent', 'failure')!r}"
                )
            _require_quiet_step(announce_phase)
            observed.append("cycle:0:silent")
            _require_withdrawn_controls(announce_phase)
            observed.append("cycle:0:controls-withdrawn")
        else:
            _require_withdrawn_controls(announce_phase)

        # Validate this cycle's own ledger snapshot so no earlier cycle in `recovery` or
        # `recovery-ten` can be silently evicted from the 32-entry window without checking.
        _require_cycle_ledger(announce_phase, index, cycles)

    observed.append(
        fact(
            reads.phases[f"announce:{cycles - 1}"]["projection"],
            "closed",
            "state",
            "closed",
            "closed",
        )
    )
    return observed


def _require_cycle_ledger(result: PhaseResult, index: int, cycles: int) -> None:
    cycle_entries = ledger.visible_entries(result)
    cycle_failed = [
        action for _, action, outcome, _ in cycle_entries if outcome != "succeeded"
    ]
    if cycle_failed:
        raise RuntimeError(
            f"the App recorded a failed action during recovery cycle {index}: {cycle_failed}"
        )
    if any(action == "disconnect" for _, action, _, _ in cycle_entries):
        raise RuntimeError(
            f"recovery cycle {index} must not record an operator disconnect command"
        )
    cycle_names = ledger.action_names(cycle_entries)
    cycle_starts = [pos for pos, name in enumerate(cycle_names) if name == "begin-scan"]
    if not cycle_starts:
        raise RuntimeError(
            f"recovery cycle {index} record carries no scan in its visible window"
        )
    expected_tail = (
        _RECOVERY_LAST_CYCLE_LEDGER if index == cycles - 1 else _RECOVERY_CYCLE_LEDGER
    )
    cycle_tail = tuple(cycle_names[cycle_starts[-1] :])
    if cycle_tail != expected_tail:
        raise RuntimeError(
            f"recovery cycle {index} record is not a complete cycle: "
            f"{cycle_tail} != {list(expected_tail)}"
        )


def _require_quiet_step(result: PhaseResult) -> None:
    """The quiet window is a temporal claim: verify ok, declared window, and held duration."""
    for step in (result.get("receipt") or {}).get("steps") or []:
        planned = step.get("step") or {}
        if planned.get("op") == "still" and planned.get("id") == STATUS_ID:
            if step.get("ok") is False:
                raise RuntimeError("the quiet window step did not pass")
            declared = planned.get("for")
            if type(declared) not in (int, float) or declared < PASSIVE_SILENCE_SECONDS:
                raise RuntimeError(
                    f"the quiet window {declared!r}s is shorter than {PASSIVE_SILENCE_SECONDS}s"
                )
            observed = str((step.get("observed") or {}).get("still", ""))
            if not observed:
                raise RuntimeError("the quiet window was not sampled")
            match = re.search(r"(\d+(?:\.\d+)?)s", observed)
            if match is None or float(match.group(1)) + 0.1 < declared:
                raise RuntimeError(
                    f"the quiet window held {observed!r}, shorter than declared {declared}s"
                )
            return
    raise RuntimeError("the plan carried no quiet window for the link's end")


def _require_withdrawn_controls(result: PhaseResult) -> None:
    """Every control that needs a link must have been observed as withdrawn."""
    required = set(CONTROLS_REQUIRING_LINK)
    withdrawn = {
        str((step.get("step") or {}).get("id"))
        for step in (result.get("receipt") or {}).get("steps") or []
        if (step.get("step") or {}).get("op") == "wait"
        and (step.get("step") or {}).get("enabled") is False
        and step.get("ok") is not False
    }
    missing = sorted(required - withdrawn)
    if missing:
        raise RuntimeError(
            f"the App still offers controls that need a live link: {missing}"
        )
