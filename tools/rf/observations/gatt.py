"""Characteristic and descriptor I/O, including held and refused operations."""

from __future__ import annotations

import re

from tools.rf.ledgers import (
    CANCELLATION_LEDGER_PREFIX,
    CANCELLATION_LEDGER_TAILS,
    CANCELLATION_READ_ACTIONS,
    DESCRIPTOR_IO_LEDGER,
    IO_LEDGER,
    WRITE_REJECT_LEDGER,
    is_not_supported,
)
from tools.rf.observations import ledger
from tools.rf.observations.facts import (
    PhaseResult,
    SceneReadings,
    Target,
    att_status_token,
    count,
    fact,
    reading,
    render_gatt_value,
    require_fact,
    status_value,
)
from tools.rf.plans import CCC_BITS
from tools.rf.spec import REJECT_ATT_RESULT


def io(reads: SceneReadings, gatt: Target) -> list[str]:
    """Read, write (with response + without response), read back both, and RSSI."""
    result = reads.first
    characteristic = gatt["uuid"]
    write_text = gatt["write"]
    write_nr_text = gatt["write_no_response"]
    # The peer's own declared capabilities decide what the scene may attempt.
    observed, properties = reads.readable_facts(result, gatt)
    if "write" not in properties or "writeNoResponse" not in properties:
        raise RuntimeError(
            f"the declared {characteristic} must support both write and writeNoResponse: "
            f"{properties}"
        )
    initial = reads.value_read(result, "io-initial", characteristic)
    observed.append("io:read-initial")
    receipt = f"{characteristic}: wrote {len(write_text)} bytes (withResponse)"
    written = reading(result, "io-written")
    if written.casefold() != receipt.casefold():
        raise RuntimeError(
            f"the write receipt names something else: {written!r} != {receipt!r}"
        )
    observed.append("io:written")
    readback = reads.value_read(result, "io-readback", characteristic)
    expected_readback = render_gatt_value(write_text.encode("ascii"))
    if readback == initial:
        raise RuntimeError(
            "the peer still reports its pre-write value after a write; "
            f"a write receipt is not a stored value ({readback!r})"
        )
    if readback != expected_readback:
        raise RuntimeError(
            f"the peer reports {readback!r} after withResponse write of "
            f"{expected_readback!r}"
        )
    observed.append("io:readback")
    nr_receipt = f"{characteristic}: wrote {len(write_nr_text)} bytes (withoutResponse)"
    written_nr = reading(result, "io-written-nr")
    if written_nr.casefold() != nr_receipt.casefold():
        raise RuntimeError(
            "the write-without-response receipt names something else: "
            f"{written_nr!r} != {nr_receipt!r}"
        )
    observed.append("io:written-no-response")
    readback_nr = reads.value_read(result, "io-readback-nr", characteristic)
    expected_nr = render_gatt_value(write_nr_text.encode("ascii"))
    if readback_nr == readback:
        raise RuntimeError(
            "the peer still reports the previous value after writeWithoutResponse; "
            f"the command did not mutate peer storage ({readback_nr!r})"
        )
    if readback_nr != expected_nr:
        raise RuntimeError(
            f"the peer reports {readback_nr!r} after withoutResponse write of "
            f"{expected_nr!r}"
        )
    observed.append("io:readback-no-response")
    rssi = reading(result, "io-rssi")
    match = re.fullmatch(r"(-?[0-9]{1,4}) dBm", rssi)
    if match is None:
        raise RuntimeError(f"the RSSI outcome is not a reading: {rssi!r}")
    rssi_dbm = int(match.group(1))
    if not (-127 <= rssi_dbm < 0):
        raise RuntimeError(f"a connected RSSI must be within -127..-1 dBm: {rssi!r}")
    observed.append("rssi:observed")
    ledger.require_success(result, IO_LEDGER)
    observed.append(fact(result["projection"], "closed", "state", "closed", "closed"))
    return observed


def cancellation(reads: SceneReadings, gatt: Target) -> list[str]:
    """A queued read cancelled behind a peer-held one, then the lane recovering.

    The peer is what makes this deterministic: the host proves the firmware is holding
    the first read before the second is submitted, so the second is genuinely *queued*.
    Every claim below is the App's own publication — a cancel request is not a cancel
    result, and the hold itself proves nothing about the App.
    """
    opened = reads.phases["open"]
    hold = reads.phases["hold"]
    queue = reads.phases["queue"]
    settle = reads.phases["settle"]
    characteristic = gatt["uuid"]
    observed, _ = reads.readable_facts(opened, gatt)
    held = hold["projection"]
    require_fact(held, "held", "gattRead", "waiting")
    require_fact(held, "held", "gattReads", "1")
    observed.append("read:held")

    queued = queue["projection"]
    require_fact(queued, "queued", "gattReads", "2")
    observed.append("read:queued")
    require_fact(queued, "cancelled", "gattRead", "cancelled")
    # The held read is still outstanding: the cancel retired the queued one only.
    require_fact(queued, "cancelled", "gattReads", "1")
    cancel_text = reading(queue, "cancel").strip()
    if "bleng.cancelled" not in cancel_text:
        raise RuntimeError(
            f"the cancelled read did not report bleng.cancelled: {cancel_text!r}"
        )
    observed.append("cancel:queued-accepted")

    last = settle["projection"]
    require_fact(last, "completed", "gattRead", "done")
    require_fact(last, "completed", "gattReads", "0")
    completed_val = reads.value_read(settle, "completed-value", characteristic)
    observed.append("read:active-completed")
    # The recovery read is its own settled read: the count is what says so, because the
    # App still shows the completed read's rendering until the new one overwrites it.
    require_fact(last, "recovered", "gattReadTotal", "3")
    require_fact(last, "recovered", "gattRead", "done")
    recovered_val = reads.value_read(settle, "recovered-value", characteristic)
    if recovered_val != completed_val:
        raise RuntimeError(
            "recovery read after cancellation returned different bytes: "
            f"{completed_val!r} -> {recovered_val!r}"
        )
    observed.append("read:recovered")

    # The ledger is cumulative for the whole run, so it is checked once, at the end;
    # it is also the only record that names the cancelled wait as the failure it was.
    _require_cancellation_ledger(settle)
    observed.append(fact(last, "closed", "state", "closed", "closed"))
    return observed


def _require_cancellation_ledger(result: PhaseResult) -> None:
    """The App's own record: three reads, the 2nd (queued) wait cancelled, one close."""
    entries = ledger.require_complete(result)
    # Repeats are collapsed exactly like every other scene: how many pulls a scan needs
    # is a property of the RF environment, not of the scene.
    names = ledger.action_names(entries)
    head = len(CANCELLATION_LEDGER_PREFIX)
    if tuple(names[:head]) != CANCELLATION_LEDGER_PREFIX:
        raise RuntimeError(
            "the App's recorded actions do not describe this scene: "
            f"{names} does not start with {list(CANCELLATION_LEDGER_PREFIX)}"
        )
    # A cancel request and the wait it retires settle independently, so both orders are
    # this scene's own record; nothing else about the rest is negotiable.
    if tuple(names[head:]) not in CANCELLATION_LEDGER_TAILS:
        raise RuntimeError(
            f"the App's recorded reads are not this scene: {names[head:]}"
        )
    reads = [
        (action, outcome, detail)
        for _, action, outcome, detail in entries
        if action in CANCELLATION_READ_ACTIONS
    ]
    submissions = [outcome for action, outcome, _ in reads if action == "gatt-read"]
    if submissions != ["succeeded", "succeeded", "succeeded"]:
        raise RuntimeError(
            f"the App did not record three accepted read submissions: {submissions}"
        )
    waits = [
        (outcome, detail)
        for action, outcome, detail in reads
        if action == "gatt-read-wait"
    ]
    if (
        len(waits) != 3
        or waits[0][0] != "succeeded"
        or waits[1][0] != "failed"
        or "bleng.cancelled" not in waits[1][1]
        or waits[2][0] != "succeeded"
    ):
        raise RuntimeError(
            "the App's read waits must be [succeeded, failed(bleng.cancelled), succeeded], "
            f"observed {waits}"
        )
    cancels = [outcome for action, outcome, _ in reads if action == "gatt-read-cancel"]
    if cancels != ["succeeded"]:
        raise RuntimeError(
            f"the App did not record exactly one accepted cancellation: {cancels}"
        )
    unexpected = [
        action
        for _, action, outcome, _ in entries
        if outcome != "succeeded" and action != "gatt-read-wait"
    ]
    if unexpected:
        raise RuntimeError(f"the App recorded an unexpected failure: {unexpected}")
    if entries[-1][1] != "close":
        raise RuntimeError("the App's record does not end with the close")


def write_reject(reads: SceneReadings, gatt: Target) -> list[str]:
    """A write the peer refuses inside the firmware, then the same write succeeding.

    A refusal proves nothing by itself, so the stored value is read again and must
    equal what the peer reported before the write; only then is the same request
    repeated without a hold, and its read-back must be exactly what was written. The
    refusal is the *peer's* answer: the App's failed wait has to name the ATT status
    the firmware contract declares, not a local timeout.
    """
    opened = reads.phases["open"]
    dispatch = reads.phases["dispatch"]
    settle = reads.phases["settle"]
    characteristic = gatt["uuid"]
    payload = gatt["write"].encode("ascii")
    observed, properties = reads.readable_facts(opened, gatt)
    if "write" not in properties:
        raise RuntimeError(
            f"the declared {characteristic} does not support write-with-response: {properties}"
        )
    initial = reads.value_read(opened, "initial-value", characteristic)
    # The payload is the host's, derived from the profile; a payload the peer already
    # holds would make "the value did not change" prove nothing.
    if initial == render_gatt_value(payload):
        raise RuntimeError(
            "the declared write payload is already the value the peer holds; "
            "a read-back could not tell a commit from a no-op"
        )
    observed.append("read:initial")

    # Nothing is published while a write waits, so the App's own record is the fact
    # that the submission was accepted and its wait is outstanding.
    dispatched = ledger.require_complete(dispatch)
    accepted = [(action, outcome) for _, action, outcome, _ in dispatched[-2:]]
    if accepted != [("gatt-write", "succeeded"), ("gatt-write-wait", "pending")]:
        raise RuntimeError(
            "the App did not record an accepted write whose wait is outstanding: "
            f"{accepted}"
        )
    observed.append("write:held")

    rejection = reading(settle, "rejection")
    if att_status_token(rejection) != str(REJECT_ATT_RESULT):
        raise RuntimeError(
            "the refusal does not name the peer's ATT status "
            f"{REJECT_ATT_RESULT}: {rejection!r}"
        )
    identity = status_value(settle["projection"], "rejected", "failure")
    if att_status_token(identity) != str(REJECT_ATT_RESULT):
        raise RuntimeError(
            f"the projection's failure identity is not the peer's refusal: {identity!r}"
        )
    observed.append("write:rejected")

    unchanged = reads.value_read(settle, "unchanged", characteristic)
    if unchanged != initial:
        raise RuntimeError(
            "the peer changed its value after refusing the write: "
            f"{initial!r} -> {unchanged!r}"
        )
    observed.append("value:unchanged")

    receipt = f"{characteristic}: wrote {len(payload)} bytes (withResponse)"
    recovered = reading(settle, "recovered")
    if recovered.casefold() != receipt.casefold():
        raise RuntimeError(
            f"the recovered write's receipt is not this scene's: {recovered!r} "
            f"!= {receipt!r}"
        )
    observed.append("write:recovered")

    stored = reads.value_read(settle, "stored", characteristic)
    if stored != render_gatt_value(payload):
        raise RuntimeError(
            f"the peer reports {stored!r} after a successful write of "
            f"{render_gatt_value(payload)!r}"
        )
    observed.append("value:stored")

    _require_write_reject_ledger(settle, dispatched)
    observed.append(fact(settle["projection"], "closed", "state", "closed", "closed"))
    return observed


def _require_write_reject_ledger(
    result: PhaseResult, dispatched: ledger.Entries
) -> None:
    """The parked wait must become the sole refusal before a successful retry."""
    entries = ledger.require_complete(result)
    # Only the scan can legitimately repeat. Collapsing all adjacent names would
    # hide a duplicate write submission or wait.
    names = [
        action
        for index, (_, action, _, _) in enumerate(entries)
        if action != "scan-pull" or not index or entries[index - 1][1] != action
    ]
    if names != list(WRITE_REJECT_LEDGER):
        raise RuntimeError(f"unexpected write-reject action order: {names}")
    first = next(i for i, row in enumerate(entries) if row[1] == "gatt-write-wait")
    if entries[:first] != dispatched[:-1] or entries[first][0] != dispatched[-1][0]:
        raise RuntimeError("the first write wait differs from the parked dispatch")
    for index, (_, _, outcome, _) in enumerate(entries):
        if outcome != ("failed" if index == first else "succeeded"):
            raise RuntimeError("the parked write wait must be the App's only failure")
    detail = entries[first][3]
    if att_status_token(detail) != str(REJECT_ATT_RESULT):
        raise RuntimeError(
            "the App's failed write wait does not name the peer's ATT status "
            f"{REJECT_ATT_RESULT}: {detail!r}"
        )


def descriptor_io(
    reads: SceneReadings, gatt: Target, subscription: Target
) -> list[str]:
    """The peer's own CCCD, correlated with the App's subscription in both directions.

    A subscription claim has two witnesses: the App's `notify` phase and the CCCD the peer
    stores. This scene makes them agree at every turn — disabled before, enabled after the
    enable, unchanged by a same-value write, and cleared by the disable — so an App that
    claims a subscription the peer never enabled cannot pass, and neither can a peer that
    keeps delivering after a disable the App reported.
    """
    result = reads.first

    observed, _ = reads.readable_facts(result, gatt)
    mode = subscription["mode"]
    if mode not in CCC_BITS:
        raise ValueError(f"unsupported notification mode {mode!r}")
    enabled = CCC_BITS[mode].hex()
    projection = result["projection"]
    require_fact(projection, "topology", "gattTarget", gatt["uuid"])
    observed.append(_descriptor_fact(result, "cccd-initial", "0000", "cccd:initial"))
    observed.append(
        fact(projection, "subscribed", "notify", "subscribed", "notify:subscribed")
    )
    require_fact(projection, "subscribed", "notifyMode", mode)
    observed.append(_descriptor_fact(result, "cccd-enabled", enabled, "cccd:enabled"))
    # The peer first, then the direct write: a disabled CCCD read *before* the write means
    # the write cannot explain a stale value.
    observed.append(fact(projection, "ended", "notify", "ended", "notify:disabled"))
    observed.append(_descriptor_fact(result, "cccd-cleared", "0000", "cccd:cleared"))
    # Both Apple and Android backends forbid direct CCCD writes (`not_supported`),
    # requiring the dedicated subscription API so local/peer CCCD state cannot desync.
    answered = status_value(projection, "cccd-written", "descriptorWrite")
    if answered != "unsupported":
        raise RuntimeError(
            f"direct CCCD write must be refused as unsupported, got {answered!r}"
        )
    failure = status_value(projection, "cccd-written", "failure")
    if not is_not_supported(failure):
        raise RuntimeError(
            "the descriptor write says unsupported but its failure is "
            f"{failure!r}; only the platform's own refusal may end it that way"
        )
    observed.append("cccd:write-answered")
    observed.append(
        _descriptor_fact(result, "cccd-unchanged", "0000", "cccd:unchanged")
    )
    observed.append(
        _descriptor_fact(result, "cud-initial", gatt["cud_initial_hex"], "cud:initial")
    )
    cud_write = status_value(projection, "cud-written", "descriptorWrite")
    if cud_write != "done":
        raise RuntimeError(
            f"writable CUD (0x2901) descriptor write must settle done, got {cud_write!r}"
        )
    cud_failure = status_value(projection, "cud-written", "failure")
    if cud_failure != "none":
        raise RuntimeError(
            f"writable CUD (0x2901) descriptor write reported unexpected failure: {cud_failure!r}"
        )
    observed.append("cud:written")
    written_hex = gatt["cud_write"].encode("utf-8").hex()
    observed.append(
        _descriptor_fact(result, "cud-readback", written_hex, "cud:readback")
    )
    read_counts = [
        count(projection, name, "descriptorReadTotal")
        for name in (
            "cccd-initial",
            "cccd-enabled",
            "cccd-cleared",
            "cccd-unchanged",
            "cud-initial",
            "cud-readback",
        )
    ]
    if not all(
        read_counts[index] < read_counts[index + 1]
        for index in range(len(read_counts) - 1)
    ):
        raise RuntimeError(
            "descriptorReadTotal did not strictly increase across the six descriptor reads: "
            f"{read_counts}"
        )
    _require_descriptor_io_ledger(result)
    observed.append(fact(projection, "closed", "state", "closed", "closed"))
    return observed


def _descriptor_fact(
    result: PhaseResult, read: str, expected: str, observation: str
) -> str:
    """One descriptor reading that must be the peer's own bytes.

    A missing terminal is refused separately from a wrong value: "the read never settled"
    and "the peer said something else" are different failures, and a scene that merged
    them would report the wrong cause.
    """
    projection = result["projection"]
    terminal = status_value(projection, read, "descriptor")
    if terminal != "done":
        raise RuntimeError(
            f"the {read} reading has no descriptor value; its terminal is {terminal!r}"
        )
    require_fact(projection, read, "descriptorValue", expected)
    return observation


def _require_descriptor_io_ledger(result: PhaseResult) -> None:
    """The descriptor scene's record, requiring the CCCD-write `not_supported` refusal."""
    entries = ledger.require_complete(result)
    refusal_entries = [
        (seq, action)
        for seq, action, outcome, detail in entries
        if outcome != "succeeded"
        and action in ("descriptor-write", "descriptor-write-wait")
        and is_not_supported(detail)
    ]
    refusal_seqs = {seq for seq, _ in refusal_entries}
    refusals = [action for _, action in refusal_entries]
    failed = [
        action
        for seq, action, outcome, _ in entries
        if outcome != "succeeded" and seq not in refusal_seqs
    ]
    if failed:
        raise RuntimeError(f"the App recorded a failed action: {failed}")
    if len(refusals) != 1:
        raise RuntimeError(
            f"direct CCCD write must record exactly one not_supported refusal: {refusals}"
        )
    expected = DESCRIPTOR_IO_LEDGER
    if refusals == ["descriptor-write"]:
        # Only the first (CCCD) write was refused before queuing; the second (CUD 0x2901)
        # write succeeds and keeps its `descriptor-write-wait` row.
        first_wait = expected.index("descriptor-write-wait")
        expected = expected[:first_wait] + expected[first_wait + 1 :]
    ledger.require_order(entries, expected)
