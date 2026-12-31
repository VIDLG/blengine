"""Platform-specific link capabilities and inventory/adoption receipts."""

from __future__ import annotations

import re

from tools.rf.ledgers import INVENTORY_ADOPT_LEDGER, LINK_FACTS_LEDGER, is_not_supported
from tools.rf.observations import ledger
from tools.rf.observations.facts import (
    PhaseResult,
    SceneReadings,
    Target,
    fact,
    reading,
    render_gatt_value,
    require_fact,
    status_value,
)

_MTU_LIMITS = re.compile(r"(?:[0-9]+|none)/(?:[0-9]+|none)")
_PHY_PAIR = re.compile(r"(?:le1m|le2m|leCoded)/(?:le1m|le2m|leCoded)")


def inventory_adopt(reads: SceneReadings, platform: str | None) -> list[str]:
    """Connected inventory + key adopt + platform-identity adopt + no-scan reconnect."""
    opened = reads.phases["open"]
    reconnected = reads.phases["reconnect"]
    projection = opened["projection"]
    observed = reads.connected_facts(opened)
    require_fact(projection, "linked", "failure", "none")
    listed = status_value(projection, "devices", "devices")
    if listed != "done":
        raise RuntimeError(f"the connected inventory did not settle: {listed!r}")
    require_fact(projection, "devices", "failure", "none")
    count = status_value(projection, "devices", "devicesCount")
    if not count.isdigit() or int(count) < 1:
        raise RuntimeError(
            f"the connected inventory returned no usable entries: {count!r}"
        )
    observed.append("devices:listed")
    peer = status_value(projection, "devices", "devicesPeer")
    if peer != "yes":
        raise RuntimeError(
            "the connected inventory does not contain the peer this run is linked to: "
            f"{peer!r}"
        )
    observed.append("devices:peer-connected")

    adopt_answer = status_value(projection, "adopt", "adopt")
    if adopt_answer != "done":
        raise RuntimeError(f"the adopt submission did not succeed: {adopt_answer!r}")
    require_fact(projection, "adopt", "failure", "none")
    require_fact(projection, "adopt", "link", "connected")
    observed.append("adopt:answered")

    platform_answer = status_value(projection, "platformAdopt", "platformAdopt")
    if platform_answer != "done":
        raise RuntimeError(
            f"the platform adopt did not settle cleanly: {platform_answer!r}"
        )
    require_fact(projection, "platformAdopt", "failure", "none")
    matches = status_value(projection, "platformAdopt", "platformAdoptMatches")
    if matches != "yes":
        raise RuntimeError(
            "the platform identity resolved a capability that does not name the live "
            f"link's peer: {matches!r}"
        )
    require_fact(projection, "platformAdopt", "link", "connected")
    observed.append("adopt:platform-answered")

    for kind in ("bonded", "companion"):
        if status_value(projection, kind, "devicesKind") != kind:
            raise RuntimeError(
                f"the {kind} reading answers a different inventory: "
                f"{status_value(projection, kind, 'devicesKind')!r}"
            )
        answer = status_value(projection, kind, "devices")
        if platform == "android" and answer != "done":
            raise RuntimeError(
                f"Android must support {kind} inventory query, got {answer!r}"
            )
        if platform == "ios" and answer != "unsupported":
            raise RuntimeError(
                f"iOS must refuse {kind} inventory query as unsupported, got {answer!r}"
            )
        if answer == "done":
            require_fact(projection, kind, "failure", "none")
            count = status_value(projection, kind, "devicesCount")
            if not count.isdigit():
                raise RuntimeError(
                    f"the {kind} inventory reported no usable count: {count!r}"
                )
        elif answer == "unsupported":
            failure = status_value(projection, kind, "failure")
            if not is_not_supported(failure):
                raise RuntimeError(
                    f"the {kind} inventory says unsupported but its failure is "
                    f"{failure!r}; only the platform's own refusal may end it that way"
                )
        else:
            raise RuntimeError(
                f"the {kind} inventory was never answered: {answer!r} "
                "(a timeout is not an answer)"
            )
        observed.append(f"devices:{kind}-answered")

    require_fact(projection, "disconnected", "link", "disconnected")
    require_fact(projection, "disconnected", "linkEnd", "requested")
    observed.append("link:disconnected")

    reconnected_proj = reconnected["projection"]
    require_fact(reconnected_proj, "reconnected", "link", "connected")
    require_fact(reconnected_proj, "reconnected", "linkEnd", "none")
    require_fact(reconnected_proj, "reconnected", "failure", "none")
    observed.append("link:reconnected-no-scan")

    _require_inventory_adopt_ledger(reconnected)
    observed.append(fact(reconnected_proj, "closed", "state", "closed", "closed"))
    return observed


def _require_inventory_adopt_ledger(result: PhaseResult) -> None:
    """Connected inventory + adopt + platform adopt + bonded/companion + disconnect + reconnect."""
    entries = ledger.require_complete(result)
    names = ledger.action_names(entries)
    prefix = list(
        INVENTORY_ADOPT_LEDGER[
            : INVENTORY_ADOPT_LEDGER.index("adopt-platform-wait") + 1
        ]
    )
    suffix = list(INVENTORY_ADOPT_LEDGER[INVENTORY_ADOPT_LEDGER.index("disconnect") :])
    if (
        len(names) < len(prefix) + len(suffix)
        or names[: len(prefix)] != prefix
        or names[-len(suffix) :] != suffix
    ):
        raise RuntimeError(
            f"the App's recorded actions do not describe inventory-adopt: {names}"
        )
    # Validate the middle `bonded` + `companion` device-query entries (each may be refused
    # with `not_supported` at submission or wait; everything outside them must succeed).
    middle_start = 0
    seen_platform_wait = False
    for idx, (_, action, _, _) in enumerate(entries):
        if action == "adopt-platform-wait":
            middle_start = idx + 1
            seen_platform_wait = True
            break
    middle_end = next(
        (
            idx
            for idx in range(middle_start, len(entries))
            if entries[idx][1] == "disconnect"
        ),
        len(entries),
    )
    if not seen_platform_wait or middle_end <= middle_start:
        raise RuntimeError(
            f"inventory-adopt is missing bonded/companion queries: {names}"
        )
    for idx, (_, action, outcome, detail) in enumerate(entries):
        if middle_start <= idx < middle_end:
            if action not in {"devices-query", "devices-query-wait"}:
                raise RuntimeError(
                    f"unexpected action inside inventory queries: {action!r}"
                )
            if outcome != "succeeded" and not is_not_supported(detail):
                raise RuntimeError(
                    "bonded/companion query failed for a reason other than not_supported: "
                    f"{(action, detail)!r}"
                )
        elif outcome != "succeeded":
            raise RuntimeError(
                f"inventory-adopt action failed unexpectedly: {(action, outcome, detail)!r}"
            )
    middle = entries[middle_start:middle_end]
    submissions = [entry for entry in middle if entry[1] == "devices-query"]
    if len(submissions) != 2:
        raise RuntimeError(
            "inventory-adopt must submit bonded and companion queries twice: "
            f"{[(a, o) for _, a, o, _ in middle]}"
        )
    expected_middle: list[str] = []
    for _, _, outcome, _ in submissions:
        expected_middle.append("devices-query")
        if outcome == "succeeded":
            expected_middle.append("devices-query-wait")
    if [a for _, a, _, _ in middle] != expected_middle:
        raise RuntimeError(
            "bonded/companion ledger shape does not match submissions: "
            f"{[a for _, a, _, _ in middle]} != {expected_middle}"
        )


def link_facts(reads: SceneReadings, gatt: Target, platform: str | None) -> list[str]:
    """Link facts whose answer may legitimately be "this platform cannot do that".

    The trace records that each question *was answered*, never that all four succeeded:
    CoreBluetooth has no MTU request, no connection priority and no attribute-cache
    invalidation, so a scene that required `done` would fail on one of the two phones for
    a platform fact. What it does require is that a refusal is a refusal — the platform's
    own `not_supported` code — and never a timeout, a hang or a bare failure.
    """
    result = reads.first
    projection = result["projection"]
    observed = reads.connected_facts(result)
    # A query is what every supported platform can answer; only the *limits* are portable
    # (CoreBluetooth reports no negotiated MTU at all), so they are what this asserts.
    observed.append(fact(projection, "mtu", "mtu", "done", "mtu:observed"))
    require_fact(projection, "mtu", "mtuQueryTotal", "1")
    before = _require_mtu_limits(status_value(projection, "mtu", "mtuWrites"))
    observed.append(_require_answered(result, "mtuRequest", "mtu:request-answered"))
    # Re-querying after `mtu-request` must settle a fresh query (`mtuQueryTotal == 2`)
    # rather than returning stale `before` limits.
    require_fact(projection, "mtuAfter", "mtu", "done")
    require_fact(projection, "mtuAfter", "mtuQueryTotal", "2")
    after = _require_mtu_limits(status_value(projection, "mtuAfter", "mtuWrites"))
    requested = status_value(projection, "mtuRequest", "mtuRequest")
    if platform == "android" and requested != "done":
        raise RuntimeError(
            f"Android must execute MTU request, got mtuRequest={requested!r}"
        )
    if platform == "ios" and requested != "unsupported":
        raise RuntimeError(
            f"iOS must refuse MTU request as unsupported, got mtuRequest={requested!r}"
        )
    if requested == "done":
        if any(later < earlier for earlier, later in zip(before, after)):
            raise RuntimeError(
                "the MTU request settled but the platform reports smaller limits: "
                f"{before} -> {after}"
            )
        if (
            platform == "android"
            and before == [20, 20]
            and not any(later > earlier for earlier, later in zip(before, after))
        ):
            raise RuntimeError(
                "Android MTU request succeeded from default 20/20 yet limits did not increase: "
                f"{before} -> {after}"
            )
    elif after != before:
        raise RuntimeError(
            "the platform refused the MTU request yet the limits changed: "
            f"{before} -> {after}"
        )
    observed.append("mtu:re-queried")
    observed.append(_require_answered(result, "phy", "phy:observed"))
    require_fact(projection, "phy", "phyQueryTotal", "1")
    phy_ans = status_value(projection, "phy", "phy")
    phy_before = status_value(projection, "phy", "phyValue")
    observed.append(_require_answered(result, "phyRequest", "phy:request-answered"))
    phy_req_ans = status_value(projection, "phyRequest", "phyRequest")
    observed.append(
        _require_answered(result, "phyAfter", "phy:re-queried", field="phy")
    )
    require_fact(projection, "phyAfter", "phyQueryTotal", "2")
    phy_after_ans = status_value(projection, "phyAfter", "phy")
    phy_after = status_value(projection, "phyAfter", "phyValue")
    if platform == "android":
        if phy_ans != "done" or phy_req_ans != "done" or phy_after_ans != "done":
            raise RuntimeError(
                "Android must execute PHY query and LE 2M request, got "
                f"phy={phy_ans!r}, phyRequest={phy_req_ans!r}, phyAfter={phy_after_ans!r}"
            )
        if _PHY_PAIR.fullmatch(phy_before) is None:
            raise RuntimeError(
                f"Android PHY query reported unusable <tx>/<rx>: {phy_before!r}"
            )
        if phy_after != "le2m/le2m":
            raise RuntimeError(
                "Android LE 2M PHY request against nRF52840 must settle to le2m/le2m, "
                f"got phyValue={phy_after!r} (before={phy_before!r})"
            )
    elif platform == "ios":
        if (
            phy_ans != "unsupported"
            or phy_req_ans != "unsupported"
            or phy_after_ans != "unsupported"
        ):
            raise RuntimeError(
                "iOS must refuse PHY query and request as unsupported, got "
                f"phy={phy_ans!r}, phyRequest={phy_req_ans!r}, phyAfter={phy_after_ans!r}"
            )
        if phy_before != "none" or phy_after != "none":
            raise RuntimeError(
                f"iOS refused PHY yet reported phyValue: {phy_before!r} -> {phy_after!r}"
            )
    else:
        if phy_ans == "done" and _PHY_PAIR.fullmatch(phy_before) is None:
            raise RuntimeError(f"PHY query reported unusable <tx>/<rx>: {phy_before!r}")
        if phy_after_ans == "done" and _PHY_PAIR.fullmatch(phy_after) is None:
            raise RuntimeError(
                f"re-queried PHY reported unusable <tx>/<rx>: {phy_after!r}"
            )
        if phy_req_ans == "unsupported" and phy_after != phy_before:
            raise RuntimeError(
                "the platform refused the PHY request yet the reported PHY changed: "
                f"{phy_before!r} -> {phy_after!r}"
            )
    observed.append(_require_answered(result, "priority", "priority:answered"))
    priority_ans = status_value(projection, "priority", "priority")
    if platform == "android" and priority_ans != "done":
        raise RuntimeError(
            f"Android must execute connection priority, got priority={priority_ans!r}"
        )
    if platform == "ios" and priority_ans != "unsupported":
        raise RuntimeError(
            f"iOS must refuse connection priority as unsupported, got priority={priority_ans!r}"
        )
    observed.append(_require_answered(result, "refresh", "cache:refresh-answered"))
    refresh_ans = status_value(projection, "refresh", "refresh")
    if platform == "android" and refresh_ans != "done":
        raise RuntimeError(
            f"Android must execute GATT cache refresh, got refresh={refresh_ans!r}"
        )
    if platform == "ios" and refresh_ans != "unsupported":
        raise RuntimeError(
            f"iOS must refuse GATT cache refresh as unsupported, got refresh={refresh_ans!r}"
        )
    characteristic = gatt["uuid"]
    write_payload = gatt["write"].encode("utf-8")
    if len(write_payload) <= 20:
        raise RuntimeError(
            f"link-facts large MTU payload must exceed 20 bytes, got {len(write_payload)}"
        )
    expected_value = render_gatt_value(write_payload)
    require_fact(projection, "recovered", "gatt", "ready")
    require_fact(projection, "recovered", "gattRead", "done")
    recovered_failure = status_value(projection, "recovered", "failure")
    if refresh_ans == "done":
        if recovered_failure != "none":
            raise RuntimeError(
                f"post-refresh recovery reported an unexpected failure: {recovered_failure!r}"
            )
    elif recovered_failure != "none" and not is_not_supported(recovered_failure):
        raise RuntimeError(
            f"post-refresh recovery reported an unexpected failure: {recovered_failure!r}"
        )
    post_write = reading(result, "post-refresh-write")
    expected_write = (
        f"{characteristic}: wrote {len(write_payload)} bytes (withResponse)"
    )
    if post_write.casefold() != expected_write.casefold():
        raise RuntimeError(
            "post-refresh large-MTU GATT write returned unexpected receipt: "
            f"{post_write!r} != {expected_write!r}"
        )
    post_read = reads.value_read(result, "post-refresh-read", characteristic)
    if post_read != expected_value:
        raise RuntimeError(
            "post-refresh large-MTU GATT read returned unexpected bytes: "
            f"{post_read!r} != {expected_value!r}"
        )
    observed.append("gatt:recovered")
    observed.append("gatt:large-mtu-io")
    entries = ledger.require_complete(result)
    _require_link_facts_ledger(entries)
    observed.append(fact(projection, "closed", "state", "closed", "closed"))
    return observed


def _require_mtu_limits(writes: str) -> list[int]:
    """Both write limits, each numeric and at least the ATT default payload (20 bytes)."""
    if _MTU_LIMITS.fullmatch(writes) is None:
        raise RuntimeError(
            "the MTU query reported no usable <withResponse>/<withoutResponse>: "
            f"{writes!r}"
        )
    parts = writes.split("/")
    if len(parts) != 2 or not all(part.isdigit() for part in parts):
        raise RuntimeError(
            f"the MTU query must report numeric limits for both write modes: {writes!r}"
        )
    limits = [int(part) for part in parts]
    if min(limits) < 20:
        raise RuntimeError(
            f"the MTU query reported an unusable payload limit: {writes!r}"
        )
    return limits


def _require_answered(
    result: PhaseResult,
    key: str,
    observation: str,
    *,
    field: str | None = None,
) -> str:
    """One link fact settled, or was refused as a capability this platform lacks."""
    projection = result["projection"]
    status_key = field or key
    value = status_value(projection, key, status_key)
    failure = status_value(projection, key, "failure")
    if value == "done":
        if failure != "none":
            raise RuntimeError(
                f"the {key} lane settled but the run reports a failure: {failure!r}"
            )
        return observation
    if value == "unsupported":
        if not is_not_supported(failure):
            raise RuntimeError(
                f"the {key} lane says unsupported but its failure is {failure!r}; "
                "only the platform's own refusal may end it as unsupported"
            )
        return observation
    raise RuntimeError(
        f"the {key} lane answered {value!r}; it must settle or be refused as unsupported"
    )


def _require_link_facts_ledger(entries: ledger.Entries) -> None:
    """The App's own record: one submission and one wait per fact, nothing else.

    A refused capability legitimately records a *failed* wait, so this cannot use the
    all-succeeded template. The failures are still constrained: each one names the
    platform's `not_supported` code, and no other action may fail.
    """
    names = ledger.action_names(entries)
    if names != list(LINK_FACTS_LEDGER):
        raise RuntimeError(
            "the App's recorded actions do not describe this scene: "
            f"{names} != {list(LINK_FACTS_LEDGER)}"
        )
    failures = [
        (action, detail)
        for _, action, outcome, detail in entries
        if outcome != "succeeded"
    ]
    optional_facts = {
        "mtu-request",
        "mtu-request-wait",
        "phy-query",
        "phy-query-wait",
        "phy-request",
        "phy-request-wait",
        "priority",
        "priority-wait",
        "refresh",
        "refresh-wait",
    }
    unexplained = [
        action
        for action, detail in failures
        if action not in optional_facts or not is_not_supported(detail)
    ]
    if unexplained:
        raise RuntimeError(
            "a link fact failed for a reason other than an unsupported capability: "
            f"{unexplained}"
        )
    if entries[-1][1] != "close":
        raise RuntimeError("the App's record does not end with the close")
