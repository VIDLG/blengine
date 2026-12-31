"""Action-window checks shared by scene derivations. The App codec stays in action_ledger."""

from __future__ import annotations

from itertools import groupby
from operator import itemgetter

from tools.rf import action_ledger
from tools.rf.observations.facts import PhaseResult

Entries = list[tuple[int, str, str, str]]


def _frame(result: PhaseResult) -> tuple[int, Entries]:
    text = (result.get("receipt") or {}).get("observations", {}).get("ledger")
    if type(text) is not str:
        raise RuntimeError("the scene receipt has no action ledger")
    try:
        return action_ledger.parse(text)
    except action_ledger.ActionLedgerError as error:
        raise RuntimeError(
            f"the action ledger is not this contract: {error}"
        ) from error


def visible_entries(result: PhaseResult) -> Entries:
    """Only for a suffix claim, e.g. the last cycle in a bounded recovery window."""
    return _frame(result)[1]


def require_complete(result: PhaseResult) -> Entries:
    omitted, entries = _frame(result)
    if omitted:
        raise RuntimeError(
            f"the App's bounded action window dropped {omitted} action(s), so this scene's "
            "record is incomplete"
        )
    return entries


def action_names(entries: Entries) -> list[str]:
    """Fold consecutive repeats only; callers still check outcomes on the original rows."""
    return [name for name, _ in groupby(entries, key=itemgetter(1))]


def _collapse_retries(names: list[str]) -> list[str]:
    """A tapUntil may repeat a command and its own wait before the UI settles.

    Only fold adjacent X, X-wait pairs. This is not appropriate for scenes proving
    the number of submissions, such as a parked write followed by a retry.
    """
    folded: list[str] = []
    for name in names:
        folded.append(name)
        if (
            len(folded) >= 4
            and name == f"{folded[-2]}-wait"
            and folded[-4:-2] == folded[-2:]
        ):
            del folded[-2:]
    return folded


def require_order(
    entries: Entries, template: tuple[str, ...], *, terminal_pull: bool = False
) -> None:
    collapsed = _collapse_retries(action_names(entries))
    if (
        terminal_pull
        and len(collapsed) == len(template) + 1
        and collapsed[-2:] == ["notify-pull", "close"]
    ):
        collapsed = collapsed[:-2] + ["close"]
    if collapsed != list(template):
        raise RuntimeError(
            "the App's recorded actions do not describe this scene: "
            f"{collapsed} != {list(template)}"
        )


def require_success(
    result: PhaseResult, template: tuple[str, ...], *, terminal_pull: bool = False
) -> Entries:
    entries = require_complete(result)
    failed = [action for _, action, outcome, _ in entries if outcome != "succeeded"]
    if failed:
        raise RuntimeError(f"the App recorded a failed action: {failed}")
    require_order(entries, template, terminal_pull=terminal_pull)
    return entries
