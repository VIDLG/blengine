"""Notification delivery, background survival and rejected CCC transitions."""

from __future__ import annotations

import re

from tools.rf.ledgers import BACKGROUND_LEDGER, SUBSCRIPTION_LEDGER
from tools.rf.observations import ledger
from tools.rf.observations.facts import (
    PhaseResult,
    SceneReadings,
    Target,
    att_status_token,
    count,
    fact,
    require_fact,
    status_value,
)
from tools.rf.spec import REJECT_ATT_RESULT


def _subscription_facts(
    reads: SceneReadings, opened: PhaseResult, mode: str, *, require_clean_scan: bool
) -> list[str]:
    observed, properties = reads.live_facts(
        opened, require_clean_scan=require_clean_scan
    )
    capability = "indicate" if mode == "indication" else "notify"
    if capability not in properties:
        raise RuntimeError(
            f"the declared characteristic reports {properties}; this scene requires "
            f"{capability!r}"
        )
    return observed


def _require_pending(result: PhaseResult, operation: str) -> None:
    action = f"notify-{operation}"
    tail = [
        (name, outcome) for _, name, outcome, _ in ledger.visible_entries(result)[-2:]
    ]
    if tail != [(action, "succeeded"), (f"{action}-wait", "pending")]:
        raise RuntimeError(
            f"the App did not record an accepted {operation} whose wait is outstanding: {tail}"
        )


def subscription(reads: SceneReadings, subscription: Target) -> list[str]:
    subscribe = reads.phases["subscribe"]
    collect = reads.phases["collect"]
    first = subscribe["projection"]
    last = collect["projection"]
    mode = subscription["mode"]
    observed = _subscription_facts(reads, subscribe, mode, require_clean_scan=True)
    observed.append(
        fact(first, "subscribed", "notify", "subscribed", "notify:subscribed")
    )
    require_fact(first, "subscribed", "notifyMode", mode)
    require_fact(last, "notified", "notifyMode", mode)
    if count(last, "notified", "notifyTotal") < 1:
        raise RuntimeError("the App reported no notification value")
    reads.require_notify_value(collect, "notify-value", subscription["value"])
    observed.append("notify:value-matched")
    # A final pull may consume the terminal event immediately before close.
    ledger.require_success(collect, SUBSCRIPTION_LEDGER, terminal_pull=True)
    observed.append("notify:disabled")
    observed.append(fact(last, "ended", "notify", "ended", "notify:ended"))
    observed.append(fact(last, "closed", "state", "closed", "closed"))
    return observed


def background(reads: SceneReadings, subscription: Target) -> list[str]:
    """The link and its subscription outlive a background/foreground cycle.

    The host emits while the App is away, so the second value can only arrive after the
    App returns — a value that arrived without it would describe a link that never left.
    Every assertion is the App's own report; the fixture's publish is what makes a silent
    loss visible instead of indistinguishable from a scene that never asked.
    """
    opened = reads.phases["open"]
    value = reads.phases["value"]
    away = reads.phases["away"]
    back = reads.phases["back"]
    mode = subscription["mode"]
    observed = _subscription_facts(reads, opened, mode, require_clean_scan=True)
    subscribed = reads.phases["subscribe"]["projection"]
    observed.append(
        fact(subscribed, "subscribed", "notify", "subscribed", "notify:subscribed")
    )
    require_fact(subscribed, "subscribed", "notifyMode", mode)
    require_fact(value["projection"], "notified", "notifyMode", mode)
    if count(value["projection"], "notified", "notifyTotal") < 1:
        raise RuntimeError("the App reported no notification value before the cycle")
    reads.require_notify_value(value, "notify-value", subscription["value"])
    observed.append("notify:value-matched")
    # The `away` phase exists to put the App in the background and to fail if it is not
    # there, so a passing phase is exactly the fact this observation states — but only if
    # the receipt shows the window was actually held. A driver that quietly stopped
    # holding it would otherwise pass this scene on the strength of its status alone.
    _require_dwell(away)
    observed.append("notify:backgrounded")
    resumed = back["projection"]
    observed.append(fact(resumed, "resumed", "link", "connected", "notify:resumed"))
    require_fact(resumed, "resumed", "notify", "subscribed")
    require_fact(resumed, "resumed", "notifyMode", mode)
    require_fact(resumed, "resumed", "failure", "none")
    # Two values total: the one before the cycle and the one the host emitted while the
    # App was away. Fewer means the background window lost it.
    if count(resumed, "drained", "notifyTotal") < 2:
        raise RuntimeError(
            "the value emitted while the App was away never arrived; the subscription "
            "did not outlive the background window"
        )
    require_fact(resumed, "drained", "notifyMode", mode)
    require_fact(resumed, "drained", "failure", "none")
    reads.require_notify_value(back, "drained-value", subscription["value"])
    entries = ledger.require_success(back, BACKGROUND_LEDGER)
    pull_count = sum(
        1
        for _, action, outcome, _ in entries
        if action == "notify-pull" and outcome == "succeeded"
    )
    if pull_count != 2:
        raise RuntimeError(
            f"the background scene must record exactly 2 succeeded notify-pull actions: {pull_count}"
        )
    observed.append("notify:value-after-resume")
    observed.append(fact(resumed, "closed", "state", "closed", "closed"))
    return observed


def _require_dwell(result: PhaseResult) -> None:
    """The background window is a temporal claim, so the receipt must have sampled it.

    Same rule as the quiet window in `passive-disconnect`: the plan states the window and
    the driver publishes how long the App was actually away, so the host re-checks the
    evidence instead of trusting a step's status. A short sample is a refusal, not a
    rounding difference: only the last decimal place of the driver's own report is
    forgiven.
    """
    if result.get("status") != "passed":
        raise RuntimeError("the background phase did not pass")
    for step in (result.get("receipt") or {}).get("steps") or []:
        planned = step.get("step") or {}
        if planned.get("op") != "background":
            continue
        observed = str((step.get("observed") or {}).get("background", ""))
        match = re.fullmatch(r"not-foreground for=(\d+(?:\.\d+)?)s.*", observed)
        window = planned.get("for")
        if match is None:
            raise RuntimeError(f"the background window was not sampled: {observed!r}")
        if type(window) not in (int, float) or float(match.group(1)) + 0.05 < window:
            raise RuntimeError(
                "the App was away "
                f"{match.group(1)}s of the declared {window}s background window"
            )
        return
    raise RuntimeError("the plan carried no background window")


def ccc_enable(reads: SceneReadings, subscription: Target) -> list[str]:
    """A refused subscription enable, then a retry that establishes and delivers.

    The refusal is the peer's answer to the CCC write, so the App must end that attempt as
    a *failed* subscription — never `subscribed`. An established subscription alone is not
    proof the lane works, so the host emits a value afterwards and the App's own pull has
    to return it.
    """
    opened = reads.phases["open"]
    enable = reads.phases["enable"]
    settle = reads.phases["settle"]
    collect = reads.phases["collect"]
    mode = subscription["mode"]
    observed = _subscription_facts(reads, opened, mode, require_clean_scan=False)
    # The App accepted the submission and its wait is outstanding: that is the ledger's
    # fact, below. The status must merely show that a notify state exists — requiring the
    # transient `enabling` here turned the scene into a race against the device's own
    # automation channel (2026-11-26: a 120.6 s press settled the read past that state,
    # and the scene failed while its real fact was intact).
    held = enable["projection"]
    if status_value(held, "held", "notify") == "none":
        raise RuntimeError(
            "the App published no notify state after the enable, so its handler did not run"
        )
    _require_pending(enable, "enable")
    observed.append("notify:held")

    rejected = settle["projection"]
    require_fact(rejected, "rejected", "notify", "failed")
    identity = status_value(rejected, "rejected", "failure")
    if att_status_token(identity) != str(REJECT_ATT_RESULT):
        raise RuntimeError(
            "the refused subscription did not report the peer's ATT status "
            f"{REJECT_ATT_RESULT}: {identity!r}"
        )
    observed.append("notify:rejected")
    require_fact(rejected, "recovered", "notify", "subscribed")
    require_fact(rejected, "recovered", "notifyMode", mode)
    require_fact(rejected, "recovered", "failure", "none")
    observed.append("notify:recovered")

    notified = collect["projection"]
    require_fact(notified, "notified", "notifyMode", mode)
    if count(notified, "notified", "notifyTotal") < 1:
        raise RuntimeError("the App reported no notification value")
    reads.require_notify_value(collect, "notify-value", subscription["value"])
    observed.append("notify:value-matched")
    _require_ccc_enable_ledger(collect)
    observed.append("notify:disabled")
    observed.append(
        fact(collect["projection"], "ended", "notify", "ended", "notify:ended")
    )
    observed.append(fact(collect["projection"], "closed", "state", "closed", "closed"))
    return observed


def _require_ccc_enable_ledger(result: PhaseResult) -> None:
    """One refused enable, one accepted retry, one value pulled, one disable."""
    entries = ledger.require_complete(result)
    failed = [
        (action, detail)
        for _, action, outcome, detail in entries
        if outcome != "succeeded"
    ]
    refused = [detail for action, detail in failed if action == "notify-enable-wait"]
    if len(failed) != 1 or len(refused) != 1:
        raise RuntimeError(
            f"the refused enable is not the App's only failure: {failed}"
        )
    if att_status_token(refused[0]) != str(REJECT_ATT_RESULT):
        raise RuntimeError(
            "the App's failed enable wait does not name the peer's ATT status "
            f"{REJECT_ATT_RESULT}: {refused[0]!r}"
        )
    by_action = {
        action: [outcome for _, entry, outcome, _ in entries if entry == action]
        for action in (
            "notify-enable",
            "notify-enable-wait",
            "notify-pull",
            "notify-disable",
            "notify-disable-wait",
        )
    }
    if by_action["notify-enable"] != ["succeeded", "succeeded"]:
        raise RuntimeError(
            f"the App did not record two accepted enables: {by_action['notify-enable']}"
        )
    if by_action["notify-enable-wait"] != ["failed", "succeeded"]:
        raise RuntimeError(
            "the App's enable waits must be [failed, succeeded] in order: "
            f"{by_action['notify-enable-wait']}"
        )
    if by_action["notify-pull"] != ["succeeded"]:
        raise RuntimeError(
            f"the App did not record one succeeded notify-pull: {by_action['notify-pull']}"
        )
    if by_action["notify-disable"] != ["succeeded"]:
        raise RuntimeError(
            f"the App did not record one accepted disable: {by_action['notify-disable']}"
        )
    if by_action["notify-disable-wait"] != ["succeeded"]:
        raise RuntimeError(
            f"the App did not record one settled disable wait: {by_action['notify-disable-wait']}"
        )
    if entries[-1][1] != "close":
        raise RuntimeError("the App's record does not end with the close")


def ccc_disable(reads: SceneReadings, subscription: Target) -> list[str]:
    """A refused *disable*: the stream must still be alive, then a real disable ends it."""
    opened = reads.phases["open"]
    subscribe = reads.phases["subscribe"]
    value = reads.phases["value"]
    hold = reads.phases["hold"]
    rejected_phase = reads.phases["reject"]
    probe = reads.phases["probe"]
    mode = subscription["mode"]
    observed = _subscription_facts(reads, opened, mode, require_clean_scan=False)
    subscribed = subscribe["projection"]
    require_fact(subscribed, "subscribed", "notify", "subscribed")
    require_fact(subscribed, "subscribed", "notifyMode", mode)
    observed.append("notify:subscribed")

    notified = value["projection"]
    require_fact(notified, "notified", "notifyMode", mode)
    if count(notified, "notified", "notifyTotal") < 1:
        raise RuntimeError("the App reported no notification value")
    reads.require_notify_value(value, "notify-value", subscription["value"])
    observed.append("notify:value-matched")

    _require_pending(hold, "disable")
    observed.append("notify:held")

    rejected = rejected_phase["projection"]
    require_fact(rejected, "rejected", "notify", "unverified")
    identity = status_value(rejected, "rejected", "failure")
    if att_status_token(identity) != str(REJECT_ATT_RESULT):
        raise RuntimeError(
            "the refused disable did not report the peer's ATT status "
            f"{REJECT_ATT_RESULT}: {identity!r}"
        )
    observed.append("notify:rejected")

    branch = _wait_any_branch(probe)
    probed = probe["projection"]
    if branch == 0:
        # The platform kept delivering: require notify=subscribed, notifyTotal >= 2, and exact bytes.
        require_fact(probed, "probed", "notify", "subscribed")
        require_fact(probed, "probed", "notifyMode", mode)
        if count(probed, "probed", "notifyTotal") < 2:
            raise RuntimeError(
                "the probe claimed branch 0 (delivered) without incrementing notifyTotal to 2"
            )
        reads.require_notify_value(probe, "probe-value", subscription["value"])
    elif branch == 1:
        # The platform stopped delivering locally: the App may only say it does not know.
        require_fact(probed, "probed", "notify", "unverified")
    else:
        raise RuntimeError(f"the probe reported an unknown branch {branch}")
    _require_ccc_disable_ledger(probe, lost=branch == 1)
    observed.append("notify:probed")
    observed.append("notify:recovered")

    require_fact(probed, "ended", "notify", "ended")
    observed.append("notify:ended")
    observed.append(fact(probed, "closed", "state", "closed", "closed"))
    return observed


def _wait_any_branch(result: PhaseResult) -> int:
    """Which condition of the scene's one disjunction held, as the driver reported it."""
    for step in (result.get("receipt") or {}).get("steps") or []:
        if (step.get("step") or {}).get("op") != "waitAny":
            continue
        reported = str((step.get("observed") or {}).get("waitAny", ""))
        if not reported.isdigit():
            raise RuntimeError("the scene receipt has no disjunction result")
        return int(reported)
    raise RuntimeError("the scene receipt has no disjunction step")


def _require_ccc_disable_ledger(result: PhaseResult, *, lost: bool) -> None:
    """One refused disable, one value, the probe, then a disable that settles."""
    entries = ledger.require_complete(result)
    failed = [
        (action, detail)
        for _, action, outcome, detail in entries
        if outcome != "succeeded"
    ]
    refused = [detail for action, detail in failed if action == "notify-disable-wait"]
    expected_failures = ["notify-disable-wait"] + (["notify-pull"] if lost else [])
    if [action for action, _ in failed] != expected_failures:
        raise RuntimeError(
            f"the App recorded failures this scene did not cause: {failed}"
        )
    if att_status_token(refused[0]) != str(REJECT_ATT_RESULT):
        raise RuntimeError(
            "the App's failed disable wait does not name the peer's ATT status "
            f"{REJECT_ATT_RESULT}: {refused[0]!r}"
        )
    if lost:
        probe_detail = failed[1][1]
        if not probe_detail.startswith("observation/"):
            raise RuntimeError(
                f"the probe's failure is not an observation failure: {probe_detail!r}"
            )
    outcomes = {
        action: [outcome for _, entry, outcome, _ in entries if entry == action]
        for action in (
            "notify-enable",
            "notify-enable-wait",
            "notify-disable",
            "notify-disable-wait",
            "notify-pull",
        )
    }
    if outcomes["notify-enable"] != ["succeeded"] or outcomes["notify-enable-wait"] != [
        "succeeded"
    ]:
        raise RuntimeError(f"the App did not record one settled enable: {outcomes}")
    if outcomes["notify-disable"] != ["succeeded", "succeeded"]:
        raise RuntimeError(
            "the App did not record two accepted disables: "
            f"{outcomes['notify-disable']}"
        )
    if outcomes["notify-disable-wait"] != ["failed", "succeeded"]:
        raise RuntimeError(
            "the App's disable waits must be [failed, succeeded] in order: "
            f"{outcomes['notify-disable-wait']}"
        )
    expected_pulls = ["succeeded", "failed"] if lost else ["succeeded", "succeeded"]
    if outcomes["notify-pull"] != expected_pulls:
        raise RuntimeError(
            f"the App's notify-pull outcomes {outcomes['notify-pull']} != {expected_pulls}"
        )
    if entries[-1][1] != "close":
        raise RuntimeError("the App's record does not end with the close")
